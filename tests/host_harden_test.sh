#!/usr/bin/env bash
# Regression tests for host_harden.sh. They never touch the real system: sudo, sshd, systemctl
# and ufw are shell functions below, HOME and the sshd drop-in folder are temporary folders.
#
#   bash tests/host_harden_test.sh
set -uo pipefail

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/host_harden.sh"
PASSED=0
FAILED=0

# ---- stand-ins for the system ------------------------------------------------------------------

sudo() { echo "$*" >>"$CALLS"; "$@"; }
sshd() { [ "$SSHD_ACCEPTS" = 1 ] || { echo "line 1: Bad configuration option: X" >&2; return 255; }; }
systemctl() { [ "$RELOAD_WORKS" = 1 ]; }
ufw() { [ "${1:-}" = status ] && echo "Status: active"; return 0; }
tee() { if [[ "$1" == /etc/* ]]; then cat >/dev/null; else command tee "$@"; fi; }
sysctl() { return 0; }

# ---- harness -----------------------------------------------------------------------------------

fresh() {
    WORK=$(mktemp -d)
    export HOME="$WORK/home"
    export SSHD_DROPIN_DIR="$WORK/sshd_config.d"
    CALLS="$WORK/calls"
    SSHD_ACCEPTS=1
    RELOAD_WORKS=1
    mkdir -p "$HOME/.ssh" "$SSHD_DROPIN_DIR"
    chmod 700 "$HOME/.ssh"
    : >"$CALLS"
    # shellcheck source=../host_harden.sh
    source "$SCRIPT"
    set +e
}

with_key() {
    echo "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFakeKeyForTestsOnly test@host" >"$HOME/.ssh/authorized_keys"
    chmod "${1:-600}" "$HOME/.ssh/authorized_keys"
}

check() {
    local name=$1
    shift
    if "$@"; then
        PASSED=$((PASSED + 1))
        echo "ok   $name"
    else
        FAILED=$((FAILED + 1))
        echo "FAIL $name"
    fi
    rm -rf "$WORK"
}

# ---- cases -------------------------------------------------------------------------------------

refuses_without_authorized_keys() {
    ! require_login_keys 2>/dev/null
}

refuses_comment_only_authorized_keys() {
    printf '# old key removed\n\n   \n' >"$HOME/.ssh/authorized_keys"
    chmod 600 "$HOME/.ssh/authorized_keys"
    ! require_login_keys 2>/dev/null
}

refuses_group_writable_authorized_keys() {
    with_key 664
    ! require_login_keys 2>/dev/null
}

refuses_ssh_folder_others_can_write() {
    with_key 600
    chmod 775 "$HOME/.ssh"
    ! require_login_keys 2>/dev/null
}

accepts_0600_and_0644_keys() {
    with_key 600
    require_login_keys >/dev/null || return 1
    chmod 644 "$HOME/.ssh/authorized_keys"
    require_login_keys >/dev/null
}

rejected_dropin_is_removed_and_fails() {
    SSHD_ACCEPTS=0
    # Also a drop-in from an earlier run: what sshd refuses must not stay behind.
    echo "PermitRootLogin no" >"$SSHD_DROPIN"
    local err
    err=$(harden_sshd 2>&1) && return 1
    [ ! -e "$SSHD_DROPIN" ] && [[ "$err" == *"Bad configuration option"* ]]
}

accepted_dropin_is_kept_and_reloaded() {
    harden_sshd >/dev/null 2>&1 || return 1
    grep -qx 'PasswordAuthentication no' "$SSHD_DROPIN" && grep -q '^systemctl reload' "$CALLS"
}

failed_reload_is_reported() {
    RELOAD_WORKS=0
    local err
    err=$(harden_sshd 2>&1) && return 1
    [ -e "$SSHD_DROPIN" ] && [[ "$err" == *"could not be reloaded"* ]]
}

main_changes_nothing_without_keys() {
    (main >/dev/null 2>&1) && return 1
    # Not one command ran as root, and no drop-in was written.
    [ ! -s "$CALLS" ] && [ ! -e "$SSHD_DROPIN" ]
}

main_hardens_with_a_valid_key() {
    with_key 600
    local out
    out=$(main 2>&1) || return 1
    [ -e "$SSHD_DROPIN" ] && [[ "$out" == *"ufw is active"* ]] && [[ "$out" != *"verified active"* ]]
}

# ---- run ---------------------------------------------------------------------------------------

for case in refuses_without_authorized_keys refuses_comment_only_authorized_keys \
    refuses_group_writable_authorized_keys refuses_ssh_folder_others_can_write \
    accepts_0600_and_0644_keys rejected_dropin_is_removed_and_fails \
    accepted_dropin_is_kept_and_reloaded failed_reload_is_reported; do
    fresh
    check "$case" "$case"
done
# main refuses to run as root, so these two only mean something for an ordinary user.
if [ "$(id -u)" -ne 0 ]; then
    for case in main_changes_nothing_without_keys main_hardens_with_a_valid_key; do
        fresh
        check "$case" "$case"
    done
else
    echo "skip main_* (running as root)"
fi

echo "host_harden: $PASSED passed, $FAILED failed"
[ "$FAILED" -eq 0 ]
