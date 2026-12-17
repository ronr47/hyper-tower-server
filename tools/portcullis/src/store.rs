//! On-disk state: key, tool pins, approvals, session marks, audit chain.
use crate::policy::{Action, Pinning, Policy};
use crate::secrets::Scanner;
use crate::util::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Default, Serialize, Deserialize)]
pub struct Pins {
    pub trusted: BTreeMap<String, Pin>,
    pub pending: BTreeMap<String, Pin>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Pin {
    pub sha: String,
    pub definition: Value,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

#[derive(Default)]
pub struct Review {
    pub hidden: Vec<String>,
    pub blocked: Vec<(String, String)>,
}

pub struct Store {
    pub dir: PathBuf,
    key: Vec<u8>,
}

fn ctx<'a>(what: &'a str, path: &'a Path) -> impl Fn(std::io::Error) -> String + 'a {
    move |e| format!("{what} {}: {e}", path.display())
}

fn mkdir(p: &Path) -> Res<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(p).map_err(ctx("create", p))
}

fn sync_dir(p: &Path) -> Res<()> {
    File::open(p).and_then(|d| d.sync_all()).map_err(ctx("sync", p))
}

/// Replace a file atomically and durably.
fn write_atomic(path: &Path, data: &[u8]) -> Res<()> {
    let parent = path.parent().ok_or("state path has no parent")?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(ctx("open", &tmp))?;
    f.write_all(data).and_then(|_| f.sync_all()).map_err(ctx("write", &tmp))?;
    fs::rename(&tmp, path).map_err(ctx("rename", path))?;
    sync_dir(parent)
}

fn read_opt(path: &Path) -> Res<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ctx("read", path)(e)),
    }
}

pub fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

impl Store {
    pub fn open(dir: &Path) -> Res<Store> {
        for d in ["", "pins", "approvals", "sessions"] {
            mkdir(&dir.join(d))?;
        }
        let mode = fs::metadata(dir).map_err(ctx("stat", dir))?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(format!("{} is accessible to other users; run: chmod 700 on it", dir.display()));
        }
        let dir = dir.canonicalize().map_err(ctx("resolve", dir))?;
        let mut store = Store { dir, key: vec![] };
        let _guard = store.lock("key")?;
        let path = store.dir.join("key");
        store.key = match read_opt(&path)? {
            Some(k) if k.len() == 32 => k,
            Some(_) => return Err(format!("{} is corrupt", path.display())),
            None if store.audit_path().exists() => {
                return Err("audit log exists but its key is missing; refusing to start a new chain".into())
            }
            None => {
                let mut k = vec![0u8; 32];
                File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut k)).map_err(|e| e.to_string())?;
                write_atomic(&path, &k)?;
                k
            }
        };
        Ok(store)
    }

    fn lock(&self, name: &str) -> Res<File> {
        let p = self.dir.join(format!("{name}.lock"));
        let f = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&p)
            .map_err(ctx("open", &p))?;
        f.lock().map_err(ctx("lock", &p))?;
        Ok(f)
    }

    pub fn mac(&self, data: &str) -> String {
        hmac_hex(&self.key, data.as_bytes())
    }

    // ---- tool pins -------------------------------------------------------

    fn pins_path(&self, server: &str) -> PathBuf {
        self.dir.join("pins").join(format!("{server}.json"))
    }

    pub fn pins(&self, server: &str) -> Res<Pins> {
        match read_opt(&self.pins_path(server))? {
            Some(b) => serde_json::from_slice(&b).map_err(|e| format!("pins for {server} are corrupt: {e}")),
            None => Ok(Pins::default()),
        }
    }

    fn save_pins(&self, server: &str, pins: &Pins) -> Res<()> {
        let b = serde_json::to_vec_pretty(pins).map_err(|e| e.to_string())?;
        write_atomic(&self.pins_path(server), &b)
    }

    pub fn servers(&self) -> Res<Vec<String>> {
        let d = self.dir.join("pins");
        let mut out: Vec<String> = fs::read_dir(&d)
            .map_err(ctx("read", &d))?
            .filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".json").map(String::from))
            .collect();
        out.sort();
        Ok(out)
    }

    /// Remove every tool the agent must not see. `blocked` is sticky for the process lifetime,
    /// so a server cannot flap between a good and a bad definition.
    pub fn review_tools(
        &self,
        server: &str,
        tools: &mut Vec<Value>,
        policy: &Policy,
        scan: &Scanner,
        blocked: &mut HashSet<String>,
    ) -> Res<Review> {
        let _guard = self.lock("pins")?;
        let mut pins = self.pins(server)?;
        let mut review = Review::default();
        let mut dirty = false;
        for t in tools.iter() {
            let name = t.get("name").and_then(Value::as_str).unwrap_or("");
            if !valid_name(name) {
                review.blocked.push((printable(name), "invalid tool name".into()));
                continue;
            }
            if policy.rule(name).is_none_or(|r| r.action == Action::Deny) {
                review.hidden.push(name.into());
                continue;
            }
            let sha = sha256_hex(canonical(t).as_bytes());
            let reason = match pins.trusted.get(name) {
                Some(p) if p.sha == sha => continue,
                Some(_) => "definition changed since it was trusted".to_string(),
                None => match scan.suspicious(t) {
                    Some(why) => format!("suspicious definition: {why}"),
                    None if policy.pinning == Pinning::Review => "awaiting review".into(),
                    None => {
                        let pin = Pin { sha, definition: t.clone(), reason: String::new() };
                        pins.trusted.insert(name.into(), pin);
                        dirty = true;
                        continue;
                    }
                },
            };
            if pins.pending.get(name).is_none_or(|p| p.sha != sha) {
                pins.pending
                    .insert(name.into(), Pin { sha, definition: t.clone(), reason: reason.clone() });
                dirty = true;
            }
            blocked.insert(name.into());
            review.blocked.push((name.into(), reason));
        }
        if dirty {
            self.save_pins(server, &pins)?;
        }
        tools.retain(|t| {
            let name = t.get("name").and_then(Value::as_str).unwrap_or("");
            valid_name(name) && !blocked.contains(name) && !review.hidden.iter().any(|h| h == name)
        });
        Ok(review)
    }

    /// `sha` must match what the reviewer was shown, so a server cannot swap it meanwhile.
    pub fn trust(&self, server: &str, tool: &str, sha: &str) -> Res<()> {
        let _guard = self.lock("pins")?;
        let mut pins = self.pins(server)?;
        let mut pin = pins.pending.remove(tool).ok_or("no pending definition for that tool")?;
        if sha.len() < 12 || !pin.sha.starts_with(sha) {
            return Err("that fingerprint does not match the pending definition; review it again".into());
        }
        pin.reason.clear();
        pins.trusted.insert(tool.into(), pin);
        self.save_pins(server, &pins)
    }

    // ---- approvals -------------------------------------------------------

    fn approval(&self, id: &str, ext: &str) -> PathBuf {
        self.dir.join("approvals").join(format!("{id}.{ext}"))
    }

    pub fn request_approval(&self, id: &str, info: &Value) -> Res<()> {
        write_atomic(&self.approval(id, "pending"), canonical(info).as_bytes())
    }

    pub fn pending_approvals(&self) -> Res<Vec<(String, Value)>> {
        let d = self.dir.join("approvals");
        let mut out = vec![];
        for e in fs::read_dir(&d).map_err(ctx("read", &d))? {
            let name = e.map_err(ctx("read", &d))?.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".pending")) else { continue };
            if let Some(b) = read_opt(&self.approval(id, "pending"))? {
                let v: Value = serde_json::from_slice(&b).map_err(|e| format!("approval {id}: {e}"))?;
                out.push((id.to_string(), v));
            }
        }
        out.sort_by_key(|(_, v)| v["ts"].as_u64());
        Ok(out)
    }

    pub fn grant(&self, id: &str, ttl_s: u64) -> Res<Value> {
        if !valid_name(id) {
            return Err("invalid approval id".into());
        }
        let p = self.approval(id, "pending");
        let info = read_opt(&p)?.ok_or("no pending approval with that id")?;
        let info = serde_json::from_slice(&info).map_err(|e| e.to_string())?;
        let until = now_ms().saturating_add(ttl_s.saturating_mul(1000));
        write_atomic(&self.approval(id, "granted"), until.to_string().as_bytes())?;
        fs::remove_file(&p).map_err(ctx("remove", &p))?;
        Ok(info)
    }

    /// At most one caller wins: `remove_file` succeeds exactly once per grant.
    pub fn consume_grant(&self, id: &str) -> Res<bool> {
        let p = self.approval(id, "granted");
        let Some(b) = read_opt(&p)? else { return Ok(false) };
        match fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(ctx("consume", &p)(e)),
        }
        sync_dir(&self.dir.join("approvals"))?;
        let until: u64 = String::from_utf8_lossy(&b).parse().map_err(|_| "corrupt approval grant")?;
        Ok(now_ms() <= until)
    }

    // ---- session marks (monotone: only ever set) --------------------------

    pub fn mark(&self, session: &str, what: &str) -> Res<()> {
        let d = self.dir.join("sessions").join(session);
        mkdir(&d)?;
        let p = d.join(what);
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&p)
            .map(drop)
            .map_err(ctx("mark", &p))
    }

    pub fn marked(&self, session: &str, what: &str) -> Res<bool> {
        let p = self.dir.join("sessions").join(session).join(what);
        p.try_exists().map_err(ctx("stat", &p))
    }

    // ---- audit chain -----------------------------------------------------

    pub fn audit_path(&self) -> PathBuf {
        self.dir.join("audit.jsonl")
    }

    /// Returns only after the record is on stable storage.
    pub fn audit(&self, fields: Map<String, Value>) -> Res<()> {
        let _guard = self.lock("audit")?;
        let path = self.audit_path();
        let created = !path.exists();
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(ctx("open", &path))?;
        let (last, torn) = tail(&mut f).map_err(ctx("read", &path))?;
        let (mut seq, mut prev) = match last {
            None => (0, GENESIS.to_string()),
            Some(line) => {
                let (seq, _, mac) = self.open_record(&line)?;
                (seq + 1, mac)
            }
        };
        let mut out = String::new();
        if !torn.is_empty() {
            // A crash mid-append. That record was never acknowledged, so nothing relied on it.
            let keep = f.seek(SeekFrom::End(0)).map_err(ctx("seek", &path))? - torn.len() as u64;
            f.set_len(keep).map_err(ctx("truncate", &path))?;
            let mut r = Map::new();
            r.insert("event".into(), "recovered_torn_record".into());
            r.insert("bytes".into(), torn.len().into());
            r.insert("sha256".into(), sha256_hex(&torn).into());
            let (line, mac) = self.seal(r, seq, &prev);
            out.push_str(&line);
            (seq, prev) = (seq + 1, mac);
        }
        out.push_str(&self.seal(fields, seq, &prev).0);
        f.seek(SeekFrom::End(0))
            .and_then(|_| f.write_all(out.as_bytes()))
            .and_then(|_| f.sync_data())
            .map_err(ctx("append", &path))?;
        if created {
            sync_dir(&self.dir)?;
        }
        Ok(())
    }

    fn seal(&self, mut r: Map<String, Value>, seq: u64, prev: &str) -> (String, String) {
        r.insert("seq".into(), seq.into());
        r.insert("ts".into(), now_ms().into());
        r.insert("prev".into(), prev.into());
        let mac = self.mac(&canonical(&Value::Object(r.clone())));
        r.insert("mac".into(), mac.clone().into());
        (canonical(&Value::Object(r)) + "\n", mac)
    }

    fn open_record(&self, line: &[u8]) -> Res<(u64, Map<String, Value>, String)> {
        let v: Value = serde_json::from_slice(line).map_err(|e| format!("audit record unreadable: {e}"))?;
        if canonical(&v).as_bytes() != line {
            return Err("audit record is not in canonical form".into());
        }
        let Value::Object(mut r) = v else { return Err("audit record is not an object".into()) };
        let mac = r.remove("mac").and_then(|m| m.as_str().map(String::from)).ok_or("audit record has no mac")?;
        if self.mac(&canonical(&Value::Object(r.clone()))) != mac {
            return Err("audit record was altered".into());
        }
        let seq = r.get("seq").and_then(Value::as_u64).ok_or("audit record has no seq")?;
        Ok((seq, r, mac))
    }

    /// Check the whole chain; returns the records and the head fingerprint.
    pub fn verify(&self) -> Res<(Vec<Map<String, Value>>, String)> {
        let _guard = self.lock("audit")?;
        let data = read_opt(&self.audit_path())?.unwrap_or_default();
        let mut prev = GENESIS.to_string();
        let mut out = vec![];
        if !data.is_empty() && !data.ends_with(b"\n") {
            return Err("log ends in a partial record (crash or truncation)".into());
        }
        for (i, line) in data.split_inclusive(|b| *b == b'\n').enumerate() {
            let (seq, r, mac) = self.open_record(&line[..line.len() - 1]).map_err(|e| format!("record {i}: {e}"))?;
            if seq != i as u64 || r.get("prev").and_then(Value::as_str) != Some(prev.as_str()) {
                return Err(format!("record {i}: chain broken (removed, inserted or reordered)"));
            }
            prev = mac;
            out.push(r);
        }
        Ok((out, prev))
    }
}

/// Last complete line, plus any bytes after the final newline.
fn tail(f: &mut File) -> std::io::Result<(Option<Vec<u8>>, Vec<u8>)> {
    let len = f.seek(SeekFrom::End(0))?;
    let mut want = 4096u64;
    loop {
        let take = want.min(len);
        f.seek(SeekFrom::Start(len - take))?;
        let mut buf = vec![0; take as usize];
        f.read_exact(&mut buf)?;
        let mut newlines = buf.iter().enumerate().rev().filter(|(_, b)| **b == b'\n').map(|(i, _)| i);
        let end = newlines.next();
        let start = newlines.next();
        match (end, start) {
            (Some(e), Some(s)) => return Ok((Some(buf[s + 1..e].to_vec()), buf[e + 1..].to_vec())),
            _ if take < len => want *= 4,
            (Some(e), None) => return Ok((Some(buf[..e].to_vec()), buf[e + 1..].to_vec())),
            (None, _) => return Ok((None, buf)),
        }
    }
}

pub fn event(kind: &str, server: &str, session: &str, extra: Value) -> Map<String, Value> {
    let mut m = match extra {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    m.insert("event".into(), kind.into());
    m.insert("server".into(), json!(server));
    m.insert("session".into(), json!(session));
    m
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pc-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn rec(n: u64) -> Map<String, Value> {
        event("t", "s", "x", json!({"n": n}))
    }

    #[test]
    fn chain_detects_every_single_byte_change_and_line_removal() {
        let d = temp("chain");
        let s = Store::open(&d).unwrap();
        for i in 0..4 {
            s.audit(rec(i)).unwrap();
        }
        assert_eq!(s.verify().unwrap().0.len(), 4);
        let good = fs::read(s.audit_path()).unwrap();
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 1;
            fs::write(s.audit_path(), &bad).unwrap();
            assert!(s.verify().is_err(), "flip at byte {i} undetected");
        }
        let lines: Vec<&[u8]> = good.split_inclusive(|b| *b == b'\n').collect();
        for drop in 0..3 {
            let kept: Vec<u8> =
                lines.iter().enumerate().filter(|(i, _)| *i != drop).flat_map(|(_, l)| l.to_vec()).collect();
            fs::write(s.audit_path(), kept).unwrap();
            assert!(s.verify().is_err(), "removal of {drop} undetected");
        }
        fs::remove_dir_all(d).unwrap();
    }

    /// Truncate, write a different history, then splice back a genuine later record.
    #[test]
    fn chain_detects_splicing_between_two_genuine_histories() {
        let d = temp("splice");
        let s = Store::open(&d).unwrap();
        (0..3).for_each(|i| s.audit(rec(i)).unwrap());
        let a = fs::read_to_string(s.audit_path()).unwrap();
        fs::write(s.audit_path(), a.split_inclusive('\n').next().unwrap()).unwrap();
        s.audit(rec(99)).unwrap();
        let forked = fs::read_to_string(s.audit_path()).unwrap();
        fs::write(s.audit_path(), forked + a.split_inclusive('\n').nth(2).unwrap()).unwrap();
        assert!(s.verify().unwrap_err().contains("chain broken"));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn recovers_from_a_crash_at_every_byte_of_an_append() {
        let d = temp("torn");
        let s = Store::open(&d).unwrap();
        s.audit(rec(0)).unwrap();
        let one = fs::read(s.audit_path()).unwrap().len();
        s.audit(rec(1)).unwrap();
        let two = fs::read(s.audit_path()).unwrap();
        for cut in one + 1..two.len() {
            fs::write(s.audit_path(), &two[..cut]).unwrap();
            assert!(s.verify().is_err());
            s.audit(rec(2)).unwrap();
            let (r, _) = s.verify().unwrap();
            assert_eq!(r[1]["event"], "recovered_torn_record");
            assert_eq!(r[2]["n"], 2);
        }
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn long_records_and_concurrent_writers_keep_one_chain() {
        let d = temp("conc");
        Store::open(&d).unwrap();
        let hs: Vec<_> = (0..4)
            .map(|t| {
                let d = d.clone();
                std::thread::spawn(move || {
                    let s = Store::open(&d).unwrap();
                    for i in 0..10 {
                        s.audit(event("t", "s", "x", json!({"pad": "y".repeat(3000 * t), "i": i}))).unwrap();
                    }
                })
            })
            .collect();
        hs.into_iter().for_each(|h| h.join().unwrap());
        assert_eq!(Store::open(&d).unwrap().verify().unwrap().0.len(), 40);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn missing_key_with_existing_log_is_refused() {
        let d = temp("key");
        Store::open(&d).unwrap().audit(rec(0)).unwrap();
        fs::remove_file(d.join("key")).unwrap();
        assert!(Store::open(&d).is_err());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn grants_are_single_use_and_expire() {
        let d = temp("grant");
        let s = Store::open(&d).unwrap();
        assert!(s.grant("abc", 60).is_err());
        s.request_approval("abc", &json!({"ts": 1})).unwrap();
        assert!(!s.consume_grant("abc").unwrap());
        s.grant("abc", 60).unwrap();
        assert!(s.consume_grant("abc").unwrap());
        assert!(!s.consume_grant("abc").unwrap());
        s.request_approval("abc", &json!({"ts": 1})).unwrap();
        s.grant("abc", 0).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(!s.consume_grant("abc").unwrap());
        fs::remove_dir_all(d).unwrap();
    }
}
