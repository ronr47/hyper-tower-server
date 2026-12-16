//! Cryptographic Build Receipts (`ht-receipt`)
//!
//! Binds compiled artifacts and release outputs to their SHA-256 digest, git commit/branch/dirty
//! status, `rustc` toolchain string, and an HMAC-SHA256 signature over the canonical receipt
//! payload—using only Rust `std`.

use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const SHA256_INIT: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
    0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut state = SHA256_INIT;

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;

        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut out = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha256_bytes(key);
        k_block[..32].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }

    let mut o_pad = [0x5cu8; 64];
    let mut i_pad = [0x36u8; 64];
    for i in 0..64 {
        o_pad[i] ^= k_block[i];
        i_pad[i] ^= k_block[i];
    }

    let mut inner_input = Vec::with_capacity(64 + message.len());
    inner_input.extend_from_slice(&i_pad);
    inner_input.extend_from_slice(message);
    let inner_hash = sha256_bytes(&inner_input);

    let mut outer_input = Vec::with_capacity(64 + 32);
    outer_input.extend_from_slice(&o_pad);
    outer_input.extend_from_slice(&inner_hash);
    sha256_bytes(&outer_input)
}

pub fn to_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildReceipt {
    pub artifact_path: String,
    pub artifact_sha256: String,
    pub artifact_bytes: u64,
    pub git_commit: String,
    pub git_branch: String,
    pub git_dirty: bool,
    pub rustc_version: String,
    pub built_at_epoch: u64,
    pub hmac_sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyStatus {
    Verified,
    SignatureMismatch,
    ArtifactHashMismatch,
    ArtifactMissing,
    DirtyTree,
}

impl BuildReceipt {
    pub fn canonical_payload(&self) -> String {
        format!(
            "artifact_path={}\nartifact_sha256={}\nartifact_bytes={}\ngit_commit={}\ngit_branch={}\ngit_dirty={}\nrustc_version={}\nbuilt_at_epoch={}",
            self.artifact_path,
            self.artifact_sha256,
            self.artifact_bytes,
            self.git_commit,
            self.git_branch,
            self.git_dirty,
            self.rustc_version,
            self.built_at_epoch
        )
    }

    pub fn to_kv_string(&self) -> String {
        format!(
            "{}\nhmac_sha256={}\n",
            self.canonical_payload(),
            self.hmac_sha256
        )
    }

    pub fn from_kv_str(text: &str) -> Result<Self, String> {
        let mut artifact_path = None;
        let mut artifact_sha256 = None;
        let mut artifact_bytes = None;
        let mut git_commit = None;
        let mut git_branch = None;
        let mut git_dirty = None;
        let mut rustc_version = None;
        let mut built_at_epoch = None;
        let mut hmac_sha256_hex = None;

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                return Err(format!("malformed receipt line: '{line}'"));
            };
            match k {
                "artifact_path" => artifact_path = Some(v.to_string()),
                "artifact_sha256" => artifact_sha256 = Some(v.to_string()),
                "artifact_bytes" => {
                    artifact_bytes = Some(
                        v.parse::<u64>()
                            .map_err(|_| format!("invalid artifact_bytes: '{v}'"))?,
                    )
                }
                "git_commit" => git_commit = Some(v.to_string()),
                "git_branch" => git_branch = Some(v.to_string()),
                "git_dirty" => {
                    git_dirty = Some(match v {
                        "true" => true,
                        "false" => false,
                        _ => return Err(format!("invalid git_dirty value: '{v}'")),
                    })
                }
                "rustc_version" => rustc_version = Some(v.to_string()),
                "built_at_epoch" => {
                    built_at_epoch = Some(
                        v.parse::<u64>()
                            .map_err(|_| format!("invalid built_at_epoch: '{v}'"))?,
                    )
                }
                "hmac_sha256" => hmac_sha256_hex = Some(v.to_string()),
                other => return Err(format!("unknown receipt field: '{other}'")),
            }
        }

        Ok(Self {
            artifact_path: artifact_path.ok_or("missing artifact_path")?,
            artifact_sha256: artifact_sha256.ok_or("missing artifact_sha256")?,
            artifact_bytes: artifact_bytes.ok_or("missing artifact_bytes")?,
            git_commit: git_commit.ok_or("missing git_commit")?,
            git_branch: git_branch.ok_or("missing git_branch")?,
            git_dirty: git_dirty.ok_or("missing git_dirty")?,
            rustc_version: rustc_version.ok_or("missing rustc_version")?,
            built_at_epoch: built_at_epoch.ok_or("missing built_at_epoch")?,
            hmac_sha256: hmac_sha256_hex.ok_or("missing hmac_sha256")?,
        })
    }

    pub fn verify(&self, signing_key: &[u8], allow_dirty: bool) -> VerifyStatus {
        let expected_mac = to_hex_lower(&hmac_sha256(signing_key, self.canonical_payload().as_bytes()));
        if !constant_time_eq(expected_mac.as_bytes(), self.hmac_sha256.as_bytes()) {
            return VerifyStatus::SignatureMismatch;
        }
        if self.git_dirty && !allow_dirty {
            return VerifyStatus::DirtyTree;
        }
        let Ok(bytes) = fs::read(&self.artifact_path) else {
            return VerifyStatus::ArtifactMissing;
        };
        let actual_hash = to_hex_lower(&sha256_bytes(&bytes));
        if !constant_time_eq(actual_hash.as_bytes(), self.artifact_sha256.as_bytes()) {
            return VerifyStatus::ArtifactHashMismatch;
        }
        VerifyStatus::Verified
    }
}

fn run_cmd_trimmed(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

fn is_git_dirty() -> bool {
    Command::new("git")
        .args(["status", "--porcelain"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| !o.stdout.is_empty())
        .unwrap_or(true)
}

pub fn generate_receipt<P: AsRef<Path>>(
    artifact_path: P,
    signing_key: &[u8],
) -> io::Result<BuildReceipt> {
    let p = artifact_path.as_ref();
    let bytes = fs::read(p)?;
    let digest_hex = to_hex_lower(&sha256_bytes(&bytes));
    let git_commit = run_cmd_trimmed("git", &["rev-parse", "HEAD"]);
    let git_branch = run_cmd_trimmed("git", &["rev-parse", "--abbrev-ref", "HEAD"]);
    let git_dirty = is_git_dirty();
    let rustc_version = run_cmd_trimmed("rustc", &["--version"]);
    let built_at_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let mut receipt = BuildReceipt {
        artifact_path: p.to_string_lossy().into_owned(),
        artifact_sha256: digest_hex,
        artifact_bytes: bytes.len() as u64,
        git_commit,
        git_branch,
        git_dirty,
        rustc_version,
        built_at_epoch,
        hmac_sha256: String::new(),
    };

    let mac = hmac_sha256(signing_key, receipt.canonical_payload().as_bytes());
    receipt.hmac_sha256 = to_hex_lower(&mac);
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_test_vector_abc() {
        let digest = to_hex_lower(&sha256_bytes(b"abc"));
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn signs_and_verifies_artifact_receipt() {
        let tmp_bin = std::env::temp_dir().join(format!(
            "ht_receipt_bin_{}_{}",
            std::process::id(),
            run_cmd_trimmed("git", &["rev-parse", "--short", "HEAD"])
        ));
        fs::write(&tmp_bin, b"ELF-BINARY-PAYLOAD-V2").expect("write test artifact");

        let key = b"super-secret-signing-key";
        let mut receipt = generate_receipt(&tmp_bin, key).expect("generate receipt");
        receipt.git_dirty = false;
        receipt.hmac_sha256 =
            to_hex_lower(&hmac_sha256(key, receipt.canonical_payload().as_bytes()));

        let serialized = receipt.to_kv_string();
        let parsed = BuildReceipt::from_kv_str(&serialized).expect("parse receipt");
        assert_eq!(parsed.verify(key, false), VerifyStatus::Verified);
        assert_eq!(parsed.verify(b"wrong-key", false), VerifyStatus::SignatureMismatch);

        fs::write(&tmp_bin, b"TAMPERED-BINARY").expect("tamper artifact");
        assert_eq!(parsed.verify(key, false), VerifyStatus::ArtifactHashMismatch);

        let _ = fs::remove_file(&tmp_bin);
    }
}
