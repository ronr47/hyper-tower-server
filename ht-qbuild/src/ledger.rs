use crate::hash::Digest;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LedgerEntry {
    pub causal_hash: Digest,
    pub output_hash: Digest,
}

pub struct Ledger {
    entries: HashMap<String, LedgerEntry>,
}

impl Ledger {
    pub fn load(path: &Path) -> Self {
        let mut entries = HashMap::new();
        if let Ok(content) = fs::read_to_string(path) {
            for line in content.lines() {
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() == 3 {
                    if let (Some(c), Some(o)) =
                        (Digest::from_hex(parts[1]), Digest::from_hex(parts[2]))
                    {
                        entries.insert(
                            parts[0].to_string(),
                            LedgerEntry {
                                causal_hash: c,
                                output_hash: o,
                            },
                        );
                    }
                }
            }
        }
        Self { entries }
    }

    pub fn get(&self, node_name: &str) -> Option<LedgerEntry> {
        self.entries.get(node_name).copied()
    }

    pub fn insert(&mut self, node_name: String, entry: LedgerEntry) {
        self.entries.insert(node_name, entry);
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut keys: Vec<&String> = self.entries.keys().collect();
        keys.sort();
        let mut out = String::new();
        for k in keys {
            let e = self.entries[k];
            out.push_str(&format!(
                "{}\t{}\t{}\n",
                k,
                e.causal_hash.full_hex(),
                e.output_hash.full_hex()
            ));
        }
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, out)?;
        fs::rename(tmp, path)?;
        Ok(())
    }
}
