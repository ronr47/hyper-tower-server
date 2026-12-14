use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const FNV_OFFSET_128: u128 = 0x6c62272e07bb0142_62b821756295c58d;
const FNV_PRIME_128: u128 = 0x0000000001000000_000000000000013b;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Digest(pub u128);

impl Digest {
    pub fn zero() -> Self {
        Self(0)
    }

    pub fn short_hex(self) -> String {
        format!("{:08x}", (self.0 >> 96) as u32)
    }

    pub fn full_hex(self) -> String {
        format!("{:032x}", self.0)
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        u128::from_str_radix(s.trim(), 16).ok().map(Self)
    }
}

pub struct Hasher {
    state: u128,
}

impl Hasher {
    pub fn new() -> Self {
        Self {
            state: FNV_OFFSET_128,
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.state ^= b as u128;
            self.state = self.state.wrapping_mul(FNV_PRIME_128);
        }
    }

    pub fn update_str(&mut self, s: &str) {
        self.update(&(s.len() as u64).to_le_bytes());
        self.update(s.as_bytes());
    }

    pub fn update_path(&mut self, path: &Path) -> io::Result<()> {
        let meta = fs::metadata(path)?;
        if meta.is_file() {
            self.update_str(&path.to_string_lossy());
            let mut file = File::open(path)?;
            let mut buf = [0u8; 65536];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                self.update(&buf[..n]);
            }
            Ok(())
        } else if meta.is_dir() {
            let mut entries: Vec<PathBuf> = fs::read_dir(path)?
                .filter_map(|e| e.ok().map(|entry| entry.path()))
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n != "target" && !n.starts_with('.'))
                        .unwrap_or(true)
                })
                .collect();
            entries.sort();
            for entry in entries {
                self.update_path(&entry)?;
            }
            Ok(())
        } else {
            Ok(())
        }
    }

    pub fn finish(self) -> Digest {
        Digest(self.state)
    }
}

pub fn hash_path(path: &Path) -> io::Result<Digest> {
    let mut h = Hasher::new();
    h.update_path(path)?;
    Ok(h.finish())
}
