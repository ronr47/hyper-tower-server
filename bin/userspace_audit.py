#!/usr/bin/env python3
"""Zero-dependency user-space audit for Dellamarie."""
import os
import stat
import subprocess
import sys
from pathlib import Path

HOME = Path.home()


def run(cmd: list[str]) -> str:
    try:
        return subprocess.check_output(cmd, text=True, stderr=subprocess.DEVNULL).strip()
    except Exception:
        return ""


def check_failed_units() -> None:
    out = run(["systemctl", "--user", "--failed", "--no-legend", "--plain"])
    print("=== 1. FAILED USER SYSTEMD UNITS ===")
    if not out:
        print("  [OK]   0 failed user units")
    else:
        for line in out.splitlines():
            print(f"  [FAIL] {line}")


def check_sockets() -> None:
    print("\n=== 2. LISTENING TCP SOCKETS (NON-LOOPBACK CHECK) ===")
    out = run(["ss", "-tlnH"])
    exposed = []
    for line in out.splitlines():
        parts = line.split()
        if len(parts) < 4:
            continue
        local = parts[3]
        if not (local.startswith("127.0.0.1:") or local.startswith("[::1]:")):
            exposed.append(local)
    if not exposed:
        print("  [OK]   All listening TCP sockets are loopback-only")
    else:
        for addr in sorted(set(exposed)):
            print(f"  [WARN] Non-loopback listener: {addr}")


def check_permissions() -> None:
    print("\n=== 3. SENSITIVE PATH PERMISSIONS ===")
    targets = [
        (HOME / ".ssh", 0o700),
        (HOME / ".ssh" / "id_ed25519", 0o600),
        (HOME / ".ssh" / "id_rsa", 0o600),
        (Path("/dev/shm/aletheia_ring"), 0o600),
    ]
    for path, max_mode in targets:
        if not path.exists():
            continue
        mode = stat.S_IMODE(path.stat().st_mode)
        ok = (mode & ~max_mode) == 0
        tag = "OK  " if ok else "WARN"
        print(f"  [{tag}] {path} mode={oct(mode)} (expected <= {oct(max_mode)})")


def check_broken_symlinks() -> None:
    print("\n=== 4. BROKEN SYMLINKS (~/.local/bin & ~/.config/systemd/user) ===")
    broken = []
    for base in [HOME / ".local" / "bin", HOME / ".config" / "systemd" / "user"]:
        if not base.exists():
            continue
        for p in base.rglob("*"):
            if p.is_symlink() and not p.exists():
                broken.append(str(p))
    if not broken:
        print("  [OK]   0 broken symlinks")
    else:
        for b in broken:
            print(f"  [WARN] broken symlink: {b}")


def check_disk_bloat() -> None:
    print("\n=== 5. TOP USER-SPACE DIRECTORIES ===")
    out = run(["du", "-sh", str(HOME / ".cache"), str(HOME / ".local" / "share"), str(HOME / "src")])
    for line in out.splitlines():
        print(f"  [INFO] {line}")


def main() -> int:
    print("=== SOVEREIGN USER-SPACE AUDIT // Dellamarie ===")
    check_failed_units()
    check_sockets()
    check_permissions()
    check_broken_symlinks()
    check_disk_bloat()
    return 0


if __name__ == "__main__":
    sys.exit(main())
