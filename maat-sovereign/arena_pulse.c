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
