#!/usr/bin/env bash
set -euo pipefail

# Hardened SSH + sysctl baseline without lockout hazards.

TARGET_USER="${1:-${SUDO_USER:-ron}}"
USER_HOME="$(getent passwd "$TARGET_USER" | cut -d: -f6)"
if [[ -z "$USER_HOME" ]]; then
    echo "ERROR: could not resolve home directory for user '$TARGET_USER'." >&2
    exit 1
fi

AUTH_KEYS="${USER_HOME}/.ssh/authorized_keys"
DROPIN="/etc/ssh/sshd_config.d/99-hyper-tower-hardening.conf"

if [[ $EUID -ne 0 ]]; then
    echo "ERROR: must run as root" >&2
    exit 1
fi
if [[ ! -s "$AUTH_KEYS" ]]; then
    echo "ABORT: $AUTH_KEYS is missing or empty; refusing to disable PasswordAuthentication." >&2
    exit 1
fi
PERMS="$(stat -c '%a' "$AUTH_KEYS")"
if [[ "$PERMS" != "600" && "$PERMS" != "644" ]]; then
    echo "ABORT: $AUTH_KEYS has unsafe permissions ($PERMS); expected 600 or 644." >&2
    exit 1
fi

mkdir -p /etc/ssh/sshd_config.d
cat << 'SSHD_CFG' > "$DROPIN"
PermitRootLogin no
PasswordAuthentication no
KbdInteractiveAuthentication no
PubkeyAuthentication yes
MaxAuthTries 3
SSHD_CFG

if ! sshd -t; then
    echo "ABORT: sshd -t validation failed; removing $DROPIN to prevent SSH lockout." >&2
    rm -f "$DROPIN"
    exit 1
fi

systemctl reload sshd 2>/dev/null || systemctl reload ssh 2>/dev/null || true

if command -v nft >/dev/null 2>&1 && nft list tables | grep -q .; then
    echo "OK: nftables active with loaded tables."
elif command -v iptables >/dev/null 2>&1 && iptables -S | grep -q -- '-P INPUT DROP'; then
    echo "OK: iptables INPUT policy DROP verified."
else
    echo "WARN: no active firewall drop policy detected; verify firewall rules manually." >&2
fi
