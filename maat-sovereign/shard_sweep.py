#!/usr/bin/env python3
import argparse
import errno
import hashlib
import os
import stat
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor, wait, FIRST_COMPLETED
from pathlib import Path
def identity(s):
    return s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns
def digest(path):
    fd = os.open(
        path,
        os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC,
    )
    with os.fdopen(fd, "rb") as f:
        before = os.fstat(f.fileno())
        if not stat.S_ISREG(before.st_mode):
            raise OSError(errno.EINVAL, "not a regular file", path)
        h = hashlib.blake2b(digest_size=32)
        count = 0
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
            count += len(chunk)
        if (
            identity(before) != identity(os.fstat(f.fileno()))
            or count != before.st_size
        ):
            raise OSError(errno.ESTALE, "changed during hash", path)
        return count, h.hexdigest(), (before.st_dev, before.st_ino)
def paths(roots, errors):
    def onerror(error):
        errors.append(str(error))
    for root in roots:
        if os.path.islink(root):
            errors.append(f"symlink root rejected: {root!r}")
        elif os.path.isfile(root):
            yield root
        elif os.path.isdir(root):
            for directory, _, names in os.walk(
                root, followlinks=False, onerror=onerror
            ):
                for name in names:
                    p = os.path.join(directory, name)
                    try:
                        if stat.S_ISREG(os.lstat(p).st_mode):
                            yield p
                    except OSError as exc:
                        onerror(exc)
        else:
            errors.append(f"unreadable root: {root!r}")
def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("paths", nargs="+")
    parser.add_argument(
        "-w", type=int,
        default=min(16, len(os.sched_getaffinity(0))),
    )
    parser.add_argument("--arena")
    args = parser.parse_args()
    if not 1 <= args.w <= 128:
        parser.error("workers must be 1..128")
    errors, hashes, seen = [], {}, set()
    total, files, matches = 0, 0, 0
    def finish(future, path):
        nonlocal total, files, matches
        try:
            size, h, inode = future.result()
        except OSError as e:
            errors.append(f"{path!r}: {e}")
            return
        if inode in seen:
            return
        seen.add(inode)
        total += size
        files += 1
        key = (size, h)
        if key in hashes:
            matches += 1
            print(f"MATCH_CANDIDATE {h} {path!r} == {hashes[key]!r}")
        else:
            hashes[key] = path
    with ThreadPoolExecutor(max_workers=args.w) as pool:
        pending = {}
        for path in paths(args.paths, errors):
            pending[pool.submit(digest, path)] = path
            if len(pending) >= 2 * args.w:
                done, _ = wait(
                    pending, return_when=FIRST_COMPLETED
                )
                for f in done:
                    finish(f, pending.pop(f))
        for f, path in pending.items():
            finish(f, path)
    for e in errors:
        print(f"ERROR {e!r}", file=sys.stderr)
    print(
        f"FILES={files} BYTES={total} "
        f"CANDIDATES={matches} ERRORS={len(errors)}"
    )
    if args.arena:
        try:
            subprocess.run(
                [
                    str(Path(__file__).with_name("arena_pulse").resolve()),
                    "emit", args.arena,
                    str(total), str(len(errors)), "10",
                ],
                check=True,
            )
        except (OSError, subprocess.CalledProcessError) as e:
            print(f"ARENA_ERROR {e}", file=sys.stderr)
            return 2
    return int(bool(errors))
if __name__ == "__main__":
    raise SystemExit(main())
