use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proto {
    Tcp4,
    Tcp6,
    Udp4,
    Udp6,
}

impl Proto {
    pub fn label(self) -> &'static str {
        match self {
            Self::Tcp4 => "TCP4",
            Self::Tcp6 => "TCP6",
            Self::Udp4 => "UDP4",
            Self::Udp6 => "UDP6",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetSocket {
    pub proto: Proto,
    pub local: SocketAddr,
    pub remote: SocketAddr,
    pub state_code: u8,
    pub uid: u32,
    pub inode: u64,
    /// Its local port is one that this machine listens on, so it probably came in from outside.
    pub incoming: bool,
}

impl NetSocket {
    pub fn state_name(&self) -> &'static str {
        match self.state_code {
            0x01 => "ESTABLISHED",
            0x02 => "SYN_SENT",
            0x03 => "SYN_RECV",
            0x04 => "FIN_WAIT1",
            0x05 => "FIN_WAIT2",
            0x06 => "TIME_WAIT",
            0x07 => "CLOSE",
            0x08 => "CLOSE_WAIT",
            0x09 => "LAST_ACK",
            0x0A => "LISTEN",
            0x0B => "CLOSING",
            _ => "UNKNOWN",
        }
    }

    /// True if this is a listening socket that could have accepted `other`.
    fn accepts(&self, other: &NetSocket) -> bool {
        let (here, there) = (
            self.local.ip().to_canonical(),
            other.local.ip().to_canonical(),
        );
        self.state_code == 0x0A
            && matches!(other.proto, Proto::Tcp4 | Proto::Tcp6)
            && self.local.port() == other.local.port()
            && (here.is_unspecified() || here == there)
    }

    /// True if this socket has a peer on another address than loopback.
    pub fn has_external_peer(&self) -> bool {
        if self.state_code == 0x0A || self.remote.port() == 0 || self.remote.ip().is_unspecified() {
            return false;
        }
        // An IPv6 socket shows IPv4 peers as ::ffff:127.0.0.1.
        if self.remote.ip().to_canonical().is_loopback() {
            return false;
        }
        true
    }
}

fn parse_ipv4_hex(hex: &str) -> Option<Ipv4Addr> {
    let raw = u32::from_str_radix(hex, 16).ok()?;
    Some(Ipv4Addr::from(raw.to_ne_bytes()))
}

fn parse_ipv6_hex(hex: &str) -> Option<Ipv6Addr> {
    if hex.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for i in 0..4 {
        let word = u32::from_str_radix(&hex[i * 8..(i + 1) * 8], 16).ok()?;
        bytes[i * 4..(i + 1) * 4].copy_from_slice(&word.to_ne_bytes());
    }
    Some(Ipv6Addr::from(bytes))
}

fn parse_endpoint(token: &str, is_v6: bool) -> Option<SocketAddr> {
    let (ip_hex, port_hex) = token.split_once(':')?;
    let port = u16::from_str_radix(port_hex, 16).ok()?;
    let ip = if is_v6 {
        IpAddr::V6(parse_ipv6_hex(ip_hex)?)
    } else {
        IpAddr::V4(parse_ipv4_hex(ip_hex)?)
    };
    Some(SocketAddr::new(ip, port))
}

pub fn parse_proc_net_table(content: &str, proto: Proto) -> Vec<NetSocket> {
    let is_v6 = matches!(proto, Proto::Tcp6 | Proto::Udp6);
    let mut out = Vec::new();

    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        let Some(local) = parse_endpoint(cols[1], is_v6) else {
            continue;
        };
        let Some(remote) = parse_endpoint(cols[2], is_v6) else {
            continue;
        };
        let Ok(state_code) = u8::from_str_radix(cols[3], 16) else {
            continue;
        };
        let Ok(uid) = cols[7].parse::<u32>() else {
            continue;
        };
        let Ok(inode) = cols[9].parse::<u64>() else {
            continue;
        };
        if inode == 0 {
            continue;
        }
        out.push(NetSocket {
            proto,
            local,
            remote,
            state_code,
            uid,
            inode,
            incoming: false,
        });
    }
    out
}

/// The connections with other machines. The kernel does not say who opened one, and a program can
/// listen on the very port it connects from, so none is left out: incoming ones are only marked.
pub fn external_connections(sockets: &[NetSocket]) -> Vec<NetSocket> {
    let listening: Vec<_> = sockets.iter().filter(|s| s.state_code == 0x0A).collect();
    let came_in = |s: &NetSocket| listening.iter().any(|l| l.accepts(s));
    sockets
        .iter()
        .filter(|s| s.has_external_peer())
        .map(|s| NetSocket {
            // SYN_SENT: we are the ones calling.
            incoming: s.state_code != 0x02 && came_in(s),
            ..s.clone()
        })
        .collect()
}

pub fn scan_all_sockets() -> Result<Vec<NetSocket>, String> {
    let sources = [
        ("/proc/net/tcp", Proto::Tcp4),
        ("/proc/net/tcp6", Proto::Tcp6),
        ("/proc/net/udp", Proto::Udp4),
        ("/proc/net/udp6", Proto::Udp6),
    ];
    let mut all = Vec::new();
    for (path, proto) in sources {
        match fs::read_to_string(path) {
            Ok(text) => all.extend(parse_proc_net_table(&text, proto)),
            // There is no table for IPv6 if it is switched off.
            Err(e) if e.kind() == io::ErrorKind::NotFound && path.ends_with('6') => {}
            Err(e) => return Err(format!("cannot read {}: {}", path, e)),
        }
    }
    Ok(all)
}
