#!/usr/bin/env bash
# LINUM FORTRESS: kernel, SSH and firewall hardening for this PC.
#
# Run it as the user who logs in over SSH; it calls sudo itself. Not as root: it turns off
# password and root logins, so it first makes sure that this user can still log in with a key.
# Sourcing it (as tests/host_harden_test.sh does) only defines the functions.
set -euo pipefail

SSHD_DROPIN_DIR="${SSHD_DROPIN_DIR:-/etc/ssh/sshd_config.d}"
SSHD_DROPIN="$SSHD_DROPIN_DIR/99-linum-hardening.conf"

fail() {
    echo "[!] $*" >&2
    return 1
}

# Each function returns 1 on failure itself: `set -e` does not apply inside `f || ...`.

lock_ssh_dir() {
    [ -d "$HOME/.ssh" ] || return 0
    chmod 700 "$HOME/.ssh"
    chmod 600 "$HOME/.ssh/"* 2>/dev/null || true
    chmod 644 "$HOME/.ssh/"*.pub 2>/dev/null || true
    echo "[+] Locked ~/.ssh permissions (0700 / 0600)"
}

# sshd ignores keys it considers unsafe (StrictModes), so check what it checks.
require_login_keys() {
    local dir="$HOME/.ssh" keys="$HOME/.ssh/authorized_keys" mode
    [ -f "$keys" ] || { fail "no $keys: with password logins off you could not log in"; return 1; }
    grep -qEv '^[[:space:]]*(#|$)' "$keys" || { fail "$keys holds no keys: with password logins off you could not log in"; return 1; }
    mode=$(stat -c '%a' "$keys")
    case "$mode" in
        600 | 644) ;;
        *) fail "$keys has mode $mode; sshd only trusts 0600 or 0644"; return 1 ;;
    esac
    mode=$(stat -c '%a' "$dir")
    if (( 8#$mode & 8#022 )); then
        fail "$dir has mode $mode; sshd ignores keys in a folder that others can write"
        return 1
    fi
    echo "[+] Key login verified: $keys"
}

apply_sysctl() {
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
}

# Key-only auth, no root login. A rejected file is removed at once: left in place, it would stop
# sshd from starting at the next restart or boot.
harden_sshd() {
    local check
    sudo tee "$SSHD_DROPIN" >/dev/null << 'SSHCFG'
PermitRootLogin no
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitEmptyPasswords no
X11Forwarding no
MaxAuthTries 3
SSHCFG
    if ! check=$(sudo sshd -t 2>&1); then
        sudo rm -f -- "$SSHD_DROPIN"
        fail "sshd rejected the new settings, so $SSHD_DROPIN was removed again:"
        echo "$check" >&2
        return 1
    fi
    if ! { sudo systemctl reload ssh 2>/dev/null || sudo systemctl reload sshd 2>/dev/null; }; then
        fail "the settings are valid and saved, but sshd could not be reloaded; they apply at its next start"
        return 1
    fi
    echo "[+] Hardened SSH daemon (Key-Only Auth, Root Login Blocked)"
}

report_firewall() {
    # Close the stray wildcard TCP rule 47800:47801, if it is there.
    sudo ufw delete allow 47800:47801/tcp >/dev/null 2>&1 || true
    if sudo ufw status 2>/dev/null | grep -q '^Status: active'; then
        echo "[+] ufw is active"
    else
        echo "[!] ufw is not active: this script does not filter inbound traffic" >&2
    fi
}

main() {
    if [ "$(id -u)" -eq 0 ]; then
        fail "run this as the user who logs in over SSH, not as root (it calls sudo itself)"
        exit 1
    fi
    echo "[*] LINUM FORTRESS // FULL-PC KERNEL & HOST LOCKDOWN"
    lock_ssh_dir
    local has_sshd=0
    [ -d "$SSHD_DROPIN_DIR" ] && has_sshd=1
    # Before anything is changed as root.
    if (( has_sshd )); then
        require_login_keys || exit 1
    fi
    apply_sysctl
    if (( has_sshd )); then
        harden_sshd || exit 1
    else
        echo "[-] $SSHD_DROPIN_DIR not found: SSH settings left unchanged"
    fi
    report_firewall
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
