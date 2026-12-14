use std::io::Write;
use std::net::IpAddr;
use std::process::{Command, Stdio};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FwBackend {
    Nftables,
    Iptables,
    DryRun,
}

impl FwBackend {
    pub fn detect() -> Self {
        if has_cmd("nft") {
            Self::Nftables
        } else if has_cmd("iptables") {
            Self::Iptables
        } else {
            Self::DryRun
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Nftables => "nftables",
            Self::Iptables => "iptables",
            Self::DryRun => "dry-run",
        }
    }

    pub fn init_cloak(self, target_port: u16, udp_port: u16) -> Result<(), String> {
        match self {
            Self::Nftables => {
                let script = format!(
                    "add table inet ht_veil\n\
                     flush table inet ht_veil\n\
                     add chain inet ht_veil input {{ type filter hook input priority -10; policy accept; }}\n\
                     add rule inet ht_veil input iif \"lo\" accept\n\
                     add rule inet ht_veil input ct state established,related accept\n\
                     add rule inet ht_veil input udp dport {} accept\n\
                     add rule inet ht_veil input tcp dport {} drop\n",
                    udp_port, target_port
                );
                run_nft(&script)
            }
            Self::Iptables => {
                self.uncloak()?;
                let (udp, tcp) = (udp_port.to_string(), target_port.to_string());
                // Knocks arrive over IPv4 only, but the port has to be closed for IPv6 too.
                for bin in ["iptables", "ip6tables"] {
                    for rule in [
                        "-N HT_VEIL",
                        "-A HT_VEIL -i lo -j ACCEPT",
                        "-A HT_VEIL -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT",
                        &format!("-A HT_VEIL -p udp --dport {udp} -j ACCEPT"),
                        &format!("-A HT_VEIL -p tcp --dport {tcp} -j DROP"),
                        "-I INPUT 1 -j HT_VEIL",
                    ] {
                        run_cmd(bin, &rule.split(' ').collect::<Vec<_>>())?;
                    }
                }
                Ok(())
            }
            Self::DryRun => Ok(()),
        }
    }

    /// Removes every rule of ours, also those that a killed guard left behind.
    pub fn uncloak(self) -> Result<(), String> {
        match self {
            // Adding it first makes this work whether or not it is there.
            Self::Nftables => run_nft("add table inet ht_veil\ndelete table inet ht_veil\n"),
            Self::Iptables => {
                for bin in ["iptables", "ip6tables"] {
                    if run_cmd(bin, &["-n", "-L", "HT_VEIL"]).is_ok() {
                        while run_cmd(bin, &["-D", "INPUT", "-j", "HT_VEIL"]).is_ok() {}
                        run_cmd(bin, &["-F", "HT_VEIL"])?;
                        run_cmd(bin, &["-X", "HT_VEIL"])?;
                    }
                }
                Ok(())
            }
            Self::DryRun => Ok(()),
        }
    }

    pub fn open_pinhole(self, ip: IpAddr, target_port: u16) -> Result<(), String> {
        match (self, ip) {
            (Self::Nftables, IpAddr::V4(v4)) => {
                let script = format!(
                    "insert rule inet ht_veil input ip saddr {} tcp dport {} accept\n",
                    v4, target_port
                );
                run_nft(&script)
            }
            (Self::Nftables, IpAddr::V6(v6)) => {
                let script = format!(
                    "insert rule inet ht_veil input ip6 saddr {} tcp dport {} accept\n",
                    v6, target_port
                );
                run_nft(&script)
            }
            (Self::Iptables, IpAddr::V4(v4)) => run_cmd(
                "iptables",
                &[
                    "-I",
                    "HT_VEIL",
                    "1",
                    "-s",
                    &v4.to_string(),
                    "-p",
                    "tcp",
                    "--dport",
                    &target_port.to_string(),
                    "-j",
                    "ACCEPT",
                ],
            ),
            _ => Ok(()),
        }
    }

    pub fn close_pinhole(self, ip: IpAddr, target_port: u16) -> Result<(), String> {
        if let (Self::Iptables, IpAddr::V4(v4)) = (self, ip) {
            let rule = format!("-D HT_VEIL -s {v4} -p tcp --dport {target_port} -j ACCEPT");
            run_cmd("iptables", &rule.split(' ').collect::<Vec<_>>())?;
        }
        Ok(())
    }

    pub fn sync_active_pinholes(
        self,
        active_ips: &[IpAddr],
        target_port: u16,
        udp_port: u16,
    ) -> Result<(), String> {
        if self == Self::Nftables {
            let mut script = format!(
                "flush table inet ht_veil\n\
                 add chain inet ht_veil input {{ type filter hook input priority -10; policy accept; }}\n\
                 add rule inet ht_veil input iif \"lo\" accept\n\
                 add rule inet ht_veil input ct state established,related accept\n\
                 add rule inet ht_veil input udp dport {} accept\n",
                udp_port
            );
            for ip in active_ips {
                match ip {
                    IpAddr::V4(v4) => script.push_str(&format!(
                        "add rule inet ht_veil input ip saddr {} tcp dport {} accept\n",
                        v4, target_port
                    )),
                    IpAddr::V6(v6) => script.push_str(&format!(
                        "add rule inet ht_veil input ip6 saddr {} tcp dport {} accept\n",
                        v6, target_port
                    )),
                }
            }
            script.push_str(&format!(
                "add rule inet ht_veil input tcp dport {} drop\n",
                target_port
            ));
            run_nft(&script)?;
        }
        Ok(())
    }
}

fn has_cmd(bin: &str) -> bool {
    Command::new("which")
        .arg(bin)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn run_cmd(bin: &str, args: &[&str]) -> Result<(), String> {
    // Wait for the lock if something else, such as Docker, is changing rules.
    let out = Command::new(bin)
        .arg("-w")
        .args(args)
        .output()
        .map_err(|e| format!("exec {}: {}", bin, e))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn run_nft(script: &str) -> Result<(), String> {
    let mut child = Command::new("nft")
        .arg("-f")
        .arg("-")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn nft: {}", e))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .map_err(|e| format!("write to nft: {}", e))?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}
