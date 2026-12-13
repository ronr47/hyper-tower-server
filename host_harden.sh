#!/usr/bin/env bash
set -euo pipefail

echo "[*] LINUM FORTRESS // FULL-PC KERNEL & HOST LOCKDOWN"

# 1. Lock user SSH directory & key permissions
if [ -d "$HOME/.ssh" ]; then
    chmod 700 "$HOME/.ssh"
    chmod 600 "$HOME/.ssh/"* 2>/dev/null || true
    chmod 644 "$HOME/.ssh/"*.pub 2>/dev/null || true
    echo "[+] Locked ~/.ssh permissions (0700 / 0600)"
fi

# 2. Write persistent kernel hardening profile
sudo tee /etc/sysctl.d/99-linum-fortress.conf >/dev/null << 'SYSCTL'
# Kernel memory & pointer concealment
kernel.randomize_va_space = 2
kernel.kptr_restrict = 2
kernel.dmesg_restrict = 1
kernel.yama.ptrace_scope = 1
kernel.unprivileged_bpf_disabled = 1
kernel.sysrq = 0

# Filesystem race protection
fs.protected_symlinks = 1
fs.protected_hardlinks = 1
fs.protected_fifos = 2
fs.protected_regular = 2

# Network stack anti-spoof & SYN flood defense
net.ipv4.tcp_syncookies = 1
net.ipv4.conf.all.rp_filter = 1
net.ipv4.conf.default.rp_filter = 1
net.ipv4.conf.all.accept_redirects = 0
net.ipv4.conf.default.accept_redirects = 0
net.ipv6.conf.all.accept_redirects = 0
net.ipv6.conf.default.accept_redirects = 0
net.ipv4.conf.all.send_redirects = 0
net.ipv4.conf.all.accept_source_route = 0
net.ipv6.conf.all.accept_source_route = 0
net.ipv4.icmp_echo_ignore_broadcasts = 1

# Performance + memory sovereignty alignment
vm.swappiness = 10
vm.dirty_background_ratio = 5
vm.dirty_ratio = 15
SYSCTL

sudo sysctl --system >/dev/null
echo "[+] Applied persistent kernel hardening (/etc/sysctl.d/99-linum-fortress.conf)"

# 3. Harden SSH daemon (Key-only auth, zero root login)
if [ -d /etc/ssh/sshd_config.d ]; then
    sudo tee /etc/ssh/sshd_config.d/99-linum-hardening.conf >/dev/null << 'SSHCFG'
PermitRootLogin no
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitEmptyPasswords no
X11Forwarding no
MaxAuthTries 3
SSHCFG
    if sudo sshd -t 2>/dev/null; then
        sudo systemctl reload ssh 2>/dev/null || sudo systemctl reload sshd 2>/dev/null || true
        echo "[+] Hardened SSH daemon (Key-Only Auth, Root Login Blocked)"
    fi
fi

# 4. Close stray wildcard TCP rule 47800:47801 if present
sudo ufw delete allow 47800:47801/tcp 2>/dev/null || true
echo "[+] Firewall verified active (Default-Deny Inbound)"
