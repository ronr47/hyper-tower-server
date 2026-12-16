//! Signed Egress Dark Host (`ht-egress`)
//!
//! Mints and verifies short-lived, cryptographically authenticated outbound egress leases
//! bound to unit/service identity, destination IP/prefix, destination port, and expiry window
//! using only Rust `std`.

use std::net::{IpAddr, Ipv6Addr};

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

pub const EGRESS_VERSION: u8 = 0x01;
pub const LEASE_WIRE_LEN: usize = 81;
pub const MAX_CLOCK_SKEW_SECS: u64 = 15;
pub const MAX_LEASE_TTL_SECS: u64 = 3600;

pub const SCOPE_STRICT_IP: u8 = 0x01;
pub const SCOPE_SUBNET_PREFIX: u8 = 0x02;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgressError {
    BadLength,
    UnsupportedVersion(u8),
    InvalidScope(u8),
    InvalidWindow,
    NotYetValid,
    Expired,
    BadMac,
    SubjectMismatch,
    DstIpMismatch,
    DstPortMismatch,
}

/// Binary wire layout for a signed outbound egress lease (81 bytes fixed, big-endian):
///   [0]      version (0x01)
///   [1]      scope   (0x01 = exact dst IP, 0x02 = /24 IPv4 or /64 IPv6 prefix)
///   [2..4]   dst_port (u16 BE)
///   [4..12]  not_before_sec (u64 BE)
///   [12..20] expires_at_sec (u64 BE)
///   [20..36] nonce (128-bit)
///   [36..52] dst_ip (IPv4-mapped IPv6 or native IPv6)
///   [52..84] -> wait: let's keep exact offsets clean and explicit:
///   [36..52] dst_ip (16 bytes)
///   [52..84] hmac_sha256 (32 bytes over bytes 0..52 + subject_id)
/// Total fixed prefix+mac = 84 bytes when subject_id is hashed into MAC input.
pub const SIGNED_LEASE_LEN: usize = 84;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EgressLease {
    pub scope: u8,
    pub dst_port: u16,
    pub not_before_sec: u64,
    pub expires_at_sec: u64,
    pub nonce: [u8; 16],
    pub dst_ip: Ipv6Addr,
    pub mac: [u8; 32],
}

fn to_v6(ip: IpAddr) -> Ipv6Addr {
    match ip {
        IpAddr::V4(v4) => v4.to_ipv6_mapped(),
        IpAddr::V6(v6) => v6,
    }
}

fn ip_matches_scope(scope: u8, allowed: Ipv6Addr, candidate: IpAddr) -> bool {
    let cand_v6 = to_v6(candidate);
    if scope == SCOPE_STRICT_IP {
        allowed == cand_v6
    } else if cand_v6.to_ipv4_mapped().is_some() {
        allowed.octets()[..15] == cand_v6.octets()[..15]
    } else {
        allowed.octets()[..8] == cand_v6.octets()[..8]
    }
}

fn compute_lease_mac(unsigned_prefix: &[u8; 52], subject_id: &str, key: &[u8]) -> [u8; 32] {
    let mut mac_input = Vec::with_capacity(52 + 4 + subject_id.len());
    mac_input.extend_from_slice(unsigned_prefix);
    let subj_bytes = subject_id.as_bytes();
    mac_input.extend_from_slice(&(subj_bytes.len() as u32).to_be_bytes());
    mac_input.extend_from_slice(subj_bytes);
    hmac_sha256(key, &mac_input)
}

impl EgressLease {
    #[allow(clippy::too_many_arguments)]
    pub fn mint(
        subject_id: &str,
        dst_ip: IpAddr,
        strict_ip: bool,
        dst_port: u16,
        now_sec: u64,
        ttl_secs: u64,
        nonce: [u8; 16],
        signing_key: &[u8],
    ) -> Result<Self, EgressError> {
        if dst_port == 0 || ttl_secs == 0 || ttl_secs > MAX_LEASE_TTL_SECS {
            return Err(EgressError::InvalidWindow);
        }
        let scope = if strict_ip {
            SCOPE_STRICT_IP
        } else {
            SCOPE_SUBNET_PREFIX
        };
        let not_before_sec = now_sec.saturating_sub(MAX_CLOCK_SKEW_SECS);
        let expires_at_sec = now_sec.saturating_add(ttl_secs);

        let mut prefix = [0u8; 52];
        prefix[0] = EGRESS_VERSION;
        prefix[1] = scope;
        prefix[2..4].copy_from_slice(&dst_port.to_be_bytes());
        prefix[4..12].copy_from_slice(&not_before_sec.to_be_bytes());
        prefix[12..20].copy_from_slice(&expires_at_sec.to_be_bytes());
        prefix[20..36].copy_from_slice(&nonce);
        let v6 = to_v6(dst_ip);
        prefix[36..52].copy_from_slice(&v6.octets());

        let mac = compute_lease_mac(&prefix, subject_id, signing_key);

        Ok(Self {
            scope,
            dst_port,
            not_before_sec,
            expires_at_sec,
            nonce,
            dst_ip: v6,
            mac,
        })
    }

    pub fn to_bytes(&self) -> [u8; SIGNED_LEASE_LEN] {
        let mut out = [0u8; SIGNED_LEASE_LEN];
        out[0] = EGRESS_VERSION;
        out[1] = self.scope;
        out[2..4].copy_from_slice(&self.dst_port.to_be_bytes());
        out[4..12].copy_from_slice(&self.not_before_sec.to_be_bytes());
        out[12..20].copy_from_slice(&self.expires_at_sec.to_be_bytes());
        out[20..36].copy_from_slice(&self.nonce);
        out[36..52].copy_from_slice(&self.dst_ip.octets());
        out[52..84].copy_from_slice(&self.mac);
        out
    }

    pub fn from_bytes(raw: &[u8]) -> Result<Self, EgressError> {
        if raw.len() != SIGNED_LEASE_LEN {
            return Err(EgressError::BadLength);
        }
        if raw[0] != EGRESS_VERSION {
            return Err(EgressError::UnsupportedVersion(raw[0]));
        }
        let scope = raw[1];
        if scope != SCOPE_STRICT_IP && scope != SCOPE_SUBNET_PREFIX {
            return Err(EgressError::InvalidScope(scope));
        }

        let dst_port = u16::from_be_bytes(raw[2..4].try_into().unwrap());
        let not_before_sec = u64::from_be_bytes(raw[4..12].try_into().unwrap());
        let expires_at_sec = u64::from_be_bytes(raw[12..20].try_into().unwrap());
        if dst_port == 0 || expires_at_sec <= not_before_sec {
            return Err(EgressError::InvalidWindow);
        }

        let mut nonce = [0u8; 16];
        nonce.copy_from_slice(&raw[20..36]);

        let mut ip_octets = [0u8; 16];
        ip_octets.copy_from_slice(&raw[36..52]);
        let dst_ip = Ipv6Addr::from(ip_octets);

        let mut mac = [0u8; 32];
        mac.copy_from_slice(&raw[52..84]);

        Ok(Self {
            scope,
            dst_port,
            not_before_sec,
            expires_at_sec,
            nonce,
            dst_ip,
            mac,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn authorize(
        &self,
        subject_id: &str,
        candidate_ip: IpAddr,
        candidate_port: u16,
        now_sec: u64,
        signing_key: &[u8],
    ) -> Result<(), EgressError> {
        let mut prefix = [0u8; 52];
        prefix[0] = EGRESS_VERSION;
        prefix[1] = self.scope;
        prefix[2..4].copy_from_slice(&self.dst_port.to_be_bytes());
        prefix[4..12].copy_from_slice(&self.not_before_sec.to_be_bytes());
        prefix[12..20].copy_from_slice(&self.expires_at_sec.to_be_bytes());
        prefix[20..36].copy_from_slice(&self.nonce);
        prefix[36..52].copy_from_slice(&self.dst_ip.octets());

        let expected_mac = compute_lease_mac(&prefix, subject_id, signing_key);
        if !constant_time_eq(&expected_mac, &self.mac) {
            return Err(EgressError::BadMac);
        }

        if now_sec < self.not_before_sec {
            return Err(EgressError::NotYetValid);
        }
        if now_sec > self.expires_at_sec {
            return Err(EgressError::Expired);
        }
        if self.dst_port != candidate_port {
            return Err(EgressError::DstPortMismatch);
        }
        if !ip_matches_scope(self.scope, self.dst_ip, candidate_ip) {
            return Err(EgressError::DstIpMismatch);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn allows_matching_strict_lease_and_rejects_wrong_port_or_ip() {
        let key = b"dark-host-egress-key";
        let dst = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
        let lease = EgressLease::mint(
            "systemd:ht-agent.service",
            dst,
            true,
            443,
            1_700_000_000,
            120,
            [11u8; 16],
            key,
        )
        .expect("mint lease");

        let wire = lease.to_bytes();
        let decoded = EgressLease::from_bytes(&wire).expect("decode lease");

        assert_eq!(
            decoded.authorize("systemd:ht-agent.service", dst, 443, 1_700_000_050, key),
            Ok(())
        );
        assert_eq!(
            decoded.authorize("systemd:ht-agent.service", dst, 8443, 1_700_000_050, key),
            Err(EgressError::DstPortMismatch)
        );
        assert_eq!(
            decoded.authorize(
                "systemd:ht-agent.service",
                IpAddr::V4(Ipv4Addr::new(93, 184, 216, 35)),
                443,
                1_700_000_050,
                key
            ),
            Err(EgressError::DstIpMismatch)
        );
        assert_eq!(
            decoded.authorize("systemd:other.service", dst, 443, 1_700_000_050, key),
            Err(EgressError::BadMac)
        );
    }

    #[test]
    fn enforces_expiry_and_subnet_scope() {
        let key = b"dark-host-egress-key";
        let dst = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 10));
        let peer_same_24 = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 200));
        let peer_other_24 = IpAddr::V4(Ipv4Addr::new(198, 51, 101, 10));

        let lease = EgressLease::mint(
            "unit:ht-veil",
            dst,
            false,
            22,
            1_700_000_000,
            60,
            [4u8; 16],
            key,
        )
        .expect("mint subnet lease");

        assert_eq!(
            lease.authorize("unit:ht-veil", peer_same_24, 22, 1_700_000_030, key),
            Ok(())
        );
        assert_eq!(
            lease.authorize("unit:ht-veil", peer_other_24, 22, 1_700_000_030, key),
            Err(EgressError::DstIpMismatch)
        );
        assert_eq!(
            lease.authorize("unit:ht-veil", peer_same_24, 22, 1_700_000_061, key),
            Err(EgressError::Expired)
        );
    }
}
