#!/usr/bin/env bash
set -euo pipefail
umask 077
mkdir maat-sovereign
cd maat-sovereign
cat <<'EOF' > maat_audit.sh
#!/usr/bin/env bash
set -euo pipefail
umask 077
report="${1:-$(mktemp -d ./audit.XXXXXX)}"
mkdir -p -- "$report"
{
    printf 'MAAT host=%s kernel=%s utc=%s\n' \
        "$(hostname)" "$(uname -r)" "$(date -u +%FT%TZ)"
    grep -E '^(Cpus_allowed_list|Mems_allowed_list):' /proc/self/status
    grep -E '^(MemTotal|MemAvailable|SwapTotal|SwapFree):' /proc/meminfo
    printf '\n=== PRESSURE ===\n'
    for f in /proc/pressure/{cpu,memory,io}; do
        if [[ -r "$f" ]]; then
            printf '%s ' "${f##*/}"
            head -n1 "$f"
        else
            printf '%s UNAVAILABLE\n' "$f"
        fi
    done
    printf '\n=== CPU GOVERNORS ===\n'
    for f in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do
        [[ ! -r "$f" ]] || cat "$f"
    done | sort | uniq -c
    printf '\n=== BLOCK DEVICES ===\n'
    if command -v lsblk >/dev/null; then
        lsblk -o NAME,TYPE,SIZE,ROTA,MOUNTPOINTS ||
            printf 'lsblk unavailable\n'
    else
        printf 'lsblk unavailable\n'
    fi
    printf '\n=== TOP RESIDENT PROCESSES ===\n'
    ps -eo pid,rss,comm --sort=-rss | sed -n '1,16p'
    printf '\n=== CGROUP LIMITS (root view) ===\n'
    for f in /sys/fs/cgroup/{cpu.max,memory.max,memory.current}; do
        [[ ! -r "$f" ]] ||
            printf '%s=%s\n' "${f##*/}" "$(cat "$f")"
    done
    if [[ -r /proc/sys/vm/swappiness ]]; then
        printf 'vm.swappiness=%s (observed, not tuned)\n' \
            "$(cat /proc/sys/vm/swappiness)"
    fi
    if command -v systemctl >/dev/null &&
       [[ -d /run/systemd/system ]]; then
        printf '\n=== RUNNING SERVICES (review only) ===\n'
        systemctl --no-pager --plain --no-legend list-units \
            --type=service --state=running ||
            printf 'service inventory unavailable\n'
    fi
} > "$report/snapshot.txt"
printf 'AUDIT %s/snapshot.txt | no persistent changes\n' "$report"
EOF
cat <<'EOF' > arena_pulse.c
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdalign.h>
#include <stddef.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
enum { CAP = 4096 };
#define MAGIC UINT64_C(0x4d41415450554c32)
typedef struct {
    alignas(64) _Atomic uint64_t seq;
    uint64_t ns;
    int64_t a, b;
    uint32_t tag;
} Slot;
typedef struct {
    uint64_t magic, capacity;
    alignas(64) _Atomic uint64_t committed;
    Slot slots[CAP];
} Arena;
_Static_assert(sizeof(Slot) == 64, "slot ABI");
_Static_assert(offsetof(Arena, slots) == 128, "header ABI");
static void die(const char *s) {
    perror(s);
    exit(1);
}
static void invalid(const char *s) {
    fprintf(stderr, "%s\n", s);
    exit(2);
}
static uint64_t u64(const char *s, uint64_t max) {
    char *end;
    errno = 0;
    if (!*s || *s == '-')
        invalid("invalid unsigned integer");
    uintmax_t n = strtoumax(s, &end, 10);
    if (errno || *end || n > max)
        invalid("invalid unsigned integer");
    return (uint64_t)n;
}
static int64_t i64(const char *s) {
    char *end;
    errno = 0;
    intmax_t n = strtoimax(s, &end, 10);
    if (errno || !*s || *end || n < INT64_MIN || n > INT64_MAX)
        invalid("invalid integer");
    return (int64_t)n;
}
static uint64_t ns(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t))
        die("clock_gettime");
    return (uint64_t)t.tv_sec * UINT64_C(1000000000)
        + (uint64_t)t.tv_nsec;
}
int main(int argc, char **argv) {
    if (argc < 3)
        invalid("usage: arena_pulse init PATH | emit PATH A B TAG | tail PATH [COUNT]");
    int init = !strcmp(argv[1], "init");
    int emit = !strcmp(argv[1], "emit");
    int tail = !strcmp(argv[1], "tail");
    if ((init && argc != 3) ||
        (emit && argc != 6) ||
        (tail && argc != 3 && argc != 4) ||
        (!init && !emit && !tail))
        invalid("invalid arena command");
    int64_t a = emit ? i64(argv[3]) : 0;
    int64_t b = emit ? i64(argv[4]) : 0;
    uint32_t tag = emit ? (uint32_t)u64(argv[5], UINT32_MAX) : 0;
    uint64_t count = tail && argc == 4 ? u64(argv[3], CAP) : 16;
    int fd = open(
        argv[2],
        O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK |
        (tail ? O_RDONLY : O_RDWR) |
        (init ? (O_CREAT | O_EXCL) : 0),
        0600
    );
    if (fd < 0)
        die("open arena");
    if (flock(fd, tail ? LOCK_SH : LOCK_EX))
        die("flock");
    struct stat st;
    if (fstat(fd, &st))
        die("fstat");
    if (!S_ISREG(st.st_mode) ||
        st.st_uid != geteuid() ||
        (st.st_mode & 077))
        invalid("arena must be a private owned regular file");
    if (init && ftruncate(fd, sizeof(Arena)))
        die("ftruncate");
    if (!init && st.st_size != (off_t)sizeof(Arena))
        invalid("arena size mismatch");
    Arena *r = mmap(
        NULL, sizeof *r,
        PROT_READ | (tail ? 0 : PROT_WRITE),
        MAP_SHARED, fd, 0
    );
    if (r == MAP_FAILED)
        die("mmap");
    if (!atomic_is_lock_free(&r->committed) ||
        !atomic_is_lock_free(&r->slots[0].seq))
        invalid("64-bit atomics not lock-free on this target");
    if (init) {
        r->magic = 0;
        r->capacity = CAP;
        atomic_init(&r->committed, 0);
        for (size_t i = 0; i < CAP; ++i)
            atomic_init(&r->slots[i].seq, 0);
        r->magic = MAGIC;
    } else if (r->magic != MAGIC || r->capacity != CAP) {
        invalid("arena ABI mismatch");
    }
    int rc = 0;
    if (emit) {
        uint64_t n = atomic_load_explicit(
            &r->committed, memory_order_acquire
        );
        if (n == UINT64_MAX)
            invalid("sequence exhausted");
        Slot *s = &r->slots[n % CAP];
        atomic_store_explicit(&s->seq, 0, memory_order_seq_cst);
        s->ns = ns();
        s->a = a;
        s->b = b;
        s->tag = tag;
        atomic_store_explicit(
            &s->seq, n + 1, memory_order_release
        );
        atomic_store_explicit(
            &r->committed, n + 1, memory_order_release
        );
    }
    if (tail) {
        uint64_t end = atomic_load_explicit(
            &r->committed, memory_order_acquire
        );
        uint64_t n = end < count ? end : count;
        for (uint64_t offset = 0; offset < n; ++offset) {
            uint64_t i = end - n + offset;
            Slot *s = &r->slots[i % CAP];
            if (atomic_load_explicit(
                    &s->seq, memory_order_acquire
                ) != i + 1) {
                fprintf(stderr, "GAP seq=%" PRIu64 "\n", i + 1);
                rc = 1;
                continue;
            }
            printf(
                "seq=%" PRIu64 " ns=%" PRIu64
                " tag=%" PRIu32 " a=%" PRId64
                " b=%" PRId64 "\n",
                i + 1, s->ns, s->tag, s->a, s->b
            );
        }
    }
    if (munmap(r, sizeof *r))
        die("munmap");
    if (close(fd))
        die("close");
    return rc;
}
EOF
cat <<'EOF' > shard_sweep.py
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
EOF
cat <<'EOF' > truth_hud.py
#!/usr/bin/env python3
import argparse
import math
import subprocess
import sys
import time
from pathlib import Path
def psi(resource):
    lines = Path("/proc/pressure", resource).read_text().splitlines()
    some = next(line for line in lines if line.startswith("some "))
    value = float(
        dict(item.split("=") for item in some.split()[1:])["avg10"]
    )
    if not math.isfinite(value) or not 0 <= value <= 100:
        raise ValueError("invalid pressure counter")
    return value
def main():
    p = argparse.ArgumentParser()
    p.add_argument("--interval", type=float, default=1)
    p.add_argument("--cpu-warn", type=float, default=50)
    p.add_argument("--mem-warn", type=float, default=10)
    p.add_argument("--io-warn", type=float, default=20)
    p.add_argument("--arena")
    p.add_argument("--once", action="store_true")
    a = p.parse_args()
    limits = (a.cpu_warn, a.mem_warn, a.io_warn)
    if (
        not math.isfinite(a.interval)
        or a.interval < 0.1
        or any(not math.isfinite(v) or not 0 <= v <= 100 for v in limits)
    ):
        p.error("invalid interval or threshold")
    previous = ()
    while True:
        try:
            values = tuple(psi(r) for r in ("cpu", "memory", "io"))
        except (OSError, ValueError, KeyError, StopIteration) as e:
            print(f"UNKNOWN pressure: {e}", file=sys.stderr)
            return 2
        mask = tuple(
            i for i, (v, t) in enumerate(zip(values, limits))
            if v > t
        )
        if mask and mask != previous:
            print(
                "VIOLATION " + " ".join(
                    f"{r}={v:.2f}%"
                    for i, (r, v) in enumerate(
                        zip(("cpu", "mem", "io"), values)
                    )
                    if i in mask
                ),
                flush=True,
            )
            if a.arena:
                try:
                    subprocess.run(
                        [
                            str(Path(__file__).with_name("arena_pulse").resolve()),
                            "emit", a.arena,
                            str(sum(1 << i for i in mask)),
                            str(round(max(values[i] for i in mask) * 100)),
                            "20",
                        ],
                        check=True,
                    )
                except (OSError, subprocess.CalledProcessError) as e:
                    print(f"ARENA_ERROR {e}", file=sys.stderr)
                    return 2
        previous = mask
        if a.once:
            return int(bool(mask))
        time.sleep(a.interval)
if __name__ == "__main__":
    raise SystemExit(main())
EOF
cat <<'EOF' > ignite.sh
#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
cc -std=c11 -O2 -Wall -Wextra -Werror arena_pulse.c -o arena_pulse
run="$(mktemp -d ./run.XXXXXX)"
./maat_audit.sh "$run/audit"
./arena_pulse init "$run/pulse"
./arena_pulse emit "$run/pulse" 100 200 7
mkdir "$run/fixture"
printf 'matched bytes\n' > "$run/fixture/a"
cp -- "$run/fixture/a" "$run/fixture/b"
./shard_sweep.py --arena "$run/pulse" "$run/fixture"
rc=0
./truth_hud.py --once --arena "$run/pulse" || rc=$?
case "$rc" in
    0) printf 'HUD NOMINAL\n';;
    1) printf 'HUD VIOLATION\n';;
    *) printf 'HUD UNKNOWN OR ERROR (%s)\n' "$rc" >&2;;
esac
./arena_pulse tail "$run/pulse" 16
printf 'RUN %s\n' "$run"
exit "$rc"
EOF
chmod +x maat_audit.sh shard_sweep.py truth_hud.py ignite.sh
./ignite.sh
