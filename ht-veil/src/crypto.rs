use crate::sha256::hmac_sha256;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// 256-bit secret key used for Single-Packet Authorization (SPA).
#[derive(Clone)]
pub struct SecretKey(pub [u8; 32]);

impl SecretKey {
    pub fn generate() -> Result<Self, String> {
        let mut key = [0u8; 32];
        let mut f = File::open("/dev/urandom").map_err(|e| format!("urandom: {}", e))?;
        f.read_exact(&mut key)
            .map_err(|e| format!("read urandom: {}", e))?;
        Ok(Self(key))
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{:02x}", b)).collect()
    }

    pub fn from_hex(s: &str) -> Result<Self, String> {
        let clean = s.trim();
        if clean.len() != 64 || !clean.is_ascii() {
            return Err("veil.key must be 64 hex characters (256 bits)".into());
        }
        let mut out = [0u8; 32];
        for i in 0..32 {
            out[i] = u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16)
                .map_err(|_| "invalid hex in veil.key")?;
        }
        Ok(Self(out))
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let s = fs::read_to_string(path)
            .map_err(|e| format!("cannot read key {}: {}", path.display(), e))?;
        Self::from_hex(&s)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // Private from the start. An old key is never replaced: clients may depend on it.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| match e.kind() {
                io::ErrorKind::AlreadyExists => {
                    format!(
                        "{} exists already; delete it first to make a new key",
                        path.display()
                    )
                }
                _ => format!("create {}: {}", path.display(), e),
            })?;
        file.write_all(format!("{}\n", self.to_hex()).as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("write {}: {}", path.display(), e))
    }
}

/// The first 128 bits of HMAC-SHA256, which RFC 2104 allows.
pub fn compute_mac(key: &SecretKey, msg: &[u8]) -> [u8; 16] {
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&hmac_sha256(&key.0, msg)[..16]);
    tag
}

/// Constant-time 16-byte comparison preventing timing side-channels.
#[inline(never)]
pub fn ct_eq_16(a: &[u8; 16], b: &[u8; 16]) -> bool {
    let mut diff: u8 = 0;
    for i in 0..16 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

pub fn random_nonce() -> Result<[u8; 16], String> {
    let mut nonce = [0u8; 16];
    let mut f = File::open("/dev/urandom").map_err(|e| e.to_string())?;
    f.read_exact(&mut nonce).map_err(|e| e.to_string())?;
    Ok(nonce)
}
