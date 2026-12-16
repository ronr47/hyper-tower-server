//! ht-veil v2 Wire Protocol (76 bytes fixed, network byte order)
//!
//! Layout:
//!   [0]      version (0x02)
//!   [1]      flags   (0x01 = strict IP, 0x02 = /24 IPv4 or /64 IPv6 prefix)
//!   [2..4]   target_port (u16 BE)
//!   [4..12]  timestamp_sec (u64 BE)
//!   [12..28] nonce (128-bit)
//!   [28..44] allowed_ip (IPv4-mapped IPv6 ::ffff:a.b.c.d or native IPv6)
//!   [44..76] hmac_sha256_tag (full 256-bit MAC over bytes 0..44)

use std::net::{IpAddr, Ipv6Addr};

pub const MAGIC_VERSION: u8 = 0x02;
pub const PACKET_LEN: usize = 76;
pub const MAX_CLOCK_SKEW_SECS: u64 = 15;

pub const FLAG_STRICT_IP: u8 = 0x01;
pub const FLAG_SUBNET_PREFIX: u8 = 0x02;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    BadLength,
    UnsupportedVersion(u8),
    InvalidFlags(u8),
    ClockSkew,
    BadMac,
    IpMismatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnockPacketV2 {
    pub flags: u8,
    pub target_port: u16,
    pub timestamp_sec: u64,
    pub nonce: [u8; 16],
    pub allowed_ip: Ipv6Addr,
}

impl KnockPacketV2 {
    pub fn new(
        ip: IpAddr,
        strict: bool,
        target_port: u16,
        timestamp_sec: u64,
        nonce: [u8; 16],
    ) -> Self {
        let allowed_ip = match ip {
            IpAddr::V4(v4) => v4.to_ipv6_mapped(),
            IpAddr::V6(v6) => v6,
        };
        Self {
            flags: if strict {
                FLAG_STRICT_IP
            } else {
                FLAG_SUBNET_PREFIX
            },
            target_port,
            timestamp_sec,
            nonce,
            allowed_ip,
        }
    }

    pub fn encode_signed<F>(&self, hmac_fn: F) -> [u8; PACKET_LEN]
    where
        F: FnOnce(&[u8]) -> [u8; 32],
    {
        let mut out = [0u8; PACKET_LEN];
        out[0] = MAGIC_VERSION;
        out[1] = self.flags;
        out[2..4].copy_from_slice(&self.target_port.to_be_bytes());
        out[4..12].copy_from_slice(&self.timestamp_sec.to_be_bytes());
        out[12..28].copy_from_slice(&self.nonce);
        out[28..44].copy_from_slice(&self.allowed_ip.octets());

        let tag = hmac_fn(&out[..44]);
        out[44..76].copy_from_slice(&tag);
        out
    }

    pub fn decode_and_verify<F>(
        raw: &[u8],
        peer_ip: IpAddr,
        now_sec: u64,
        hmac_fn: F,
    ) -> Result<Self, WireError>
    where
        F: FnOnce(&[u8]) -> [u8; 32],
    {
        if raw.len() != PACKET_LEN {
            return Err(WireError::BadLength);
        }
        if raw[0] != MAGIC_VERSION {
            return Err(WireError::UnsupportedVersion(raw[0]));
        }
        let flags = raw[1];
        if flags != FLAG_STRICT_IP && flags != FLAG_SUBNET_PREFIX {
            return Err(WireError::InvalidFlags(flags));
        }

        // 1. Constant-time MAC verification before trusting any field
        let expected_tag = hmac_fn(&raw[..44]);
        let mut diff = 0u8;
        for (a, b) in expected_tag.iter().zip(&raw[44..76]) {
            diff |= a ^ b;
        }
        if diff != 0 {
            return Err(WireError::BadMac);
        }

        // 2. Timestamp window check
        let timestamp_sec = u64::from_be_bytes(raw[4..12].try_into().unwrap());
        if now_sec.abs_diff(timestamp_sec) > MAX_CLOCK_SKEW_SECS {
            return Err(WireError::ClockSkew);
        }

        // 3. Peer IP binding check
        let mut ip_octets = [0u8; 16];
        ip_octets.copy_from_slice(&raw[28..44]);
        let allowed_ip = Ipv6Addr::from(ip_octets);
        let actual_v6 = match peer_ip {
            IpAddr::V4(v4) => v4.to_ipv6_mapped(),
            IpAddr::V6(v6) => v6,
        };

        let ip_ok = if flags == FLAG_STRICT_IP {
            allowed_ip == actual_v6
        } else if actual_v6.to_ipv4_mapped().is_some() {
            allowed_ip.octets()[..15] == actual_v6.octets()[..15]
        } else {
            allowed_ip.octets()[..8] == actual_v6.octets()[..8]
        };

        if !ip_ok {
            return Err(WireError::IpMismatch);
        }

        let mut nonce = [0u8; 16];
        nonce.copy_from_slice(&raw[12..28]);

        Ok(Self {
            flags,
            target_port: u16::from_be_bytes(raw[2..4].try_into().unwrap()),
            timestamp_sec,
            nonce,
            allowed_ip,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn mock_hmac(data: &[u8]) -> [u8; 32] {
        let mut out = [0x5Au8; 32];
        for (i, b) in data.iter().enumerate() {
            out[i % 32] ^= b.wrapping_add(i as u8);
        }
        out
    }

    #[test]
    fn strict_ip_accepts_owner_and_rejects_on_path_thief() {
        let owner = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42));
        let thief = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 99));
        let pkt = KnockPacketV2::new(owner, true, 22, 1_700_000_000, [7u8; 16]);
        let raw = pkt.encode_signed(mock_hmac);

        assert_eq!(
            KnockPacketV2::decode_and_verify(&raw, owner, 1_700_000_005, mock_hmac),
            Ok(pkt)
        );
        assert_eq!(
            KnockPacketV2::decode_and_verify(&raw, thief, 1_700_000_005, mock_hmac),
            Err(WireError::IpMismatch)
        );
    }

    #[test]
    fn subnet_24_allows_nat_pool_and_blocks_outside_subnet() {
        let client_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
        let same_nat = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 250));
        let other_net = IpAddr::V4(Ipv4Addr::new(203, 0, 114, 10));

        let pkt = KnockPacketV2::new(client_ip, false, 22, 1_700_000_000, [9u8; 16]);
        let raw = pkt.encode_signed(mock_hmac);

        assert!(KnockPacketV2::decode_and_verify(&raw, same_nat, 1_700_000_001, mock_hmac).is_ok());
        assert_eq!(
            KnockPacketV2::decode_and_verify(&raw, other_net, 1_700_000_001, mock_hmac),
            Err(WireError::IpMismatch)
        );
    }

    #[test]
    fn rejects_expired_or_tampered_packets() {
        let owner = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42));
        let pkt = KnockPacketV2::new(owner, true, 22, 1_700_000_000, [3u8; 16]);
        let mut raw = pkt.encode_signed(mock_hmac);

        assert_eq!(
            KnockPacketV2::decode_and_verify(&raw, owner, 1_700_000_020, mock_hmac),
            Err(WireError::ClockSkew)
        );

        raw[2] ^= 0xFF; // tamper target_port
        assert_eq!(
            KnockPacketV2::decode_and_verify(&raw, owner, 1_700_000_001, mock_hmac),
            Err(WireError::BadMac)
        );
    }
}
