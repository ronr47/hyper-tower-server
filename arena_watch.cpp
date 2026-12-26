#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <pthread.h>
#include <sys/mman.h>
#include <time.h>
#include <vector>

struct WorkerArg {
    uint8_t* slice_base;
    size_t slice_cap;
    size_t stride;
    size_t iterations;
    uint64_t max_ns;
    uint64_t p99_ns;
    uint64_t touches;
};

static inline uint64_t now_ns() {
    timespec ts{};
    clock_gettime(CLOCK_MONOTONIC_RAW, &ts);
    return static_cast<uint64_t>(ts.tv_sec) * 1000000000ULL + static_cast<uint64_t>(ts.tv_nsec);
}

static void* worker_main(void* raw) {
    auto* arg = static_cast<WorkerArg*>(raw);
    std::vector<uint64_t> samples;
    samples.reserve(arg->iterations);

    size_t off = 0;
    uint64_t max_dt = 0;
    for (size_t i = 0; i < arg->iterations; ++i) {
        if (off + sizeof(uint64_t) >= arg->slice_cap) off = 0;
        uint64_t t0 = now_ns();
        auto* p = reinterpret_cast<volatile uint64_t*>(arg->slice_base + off);
        uint64_t v = *p;
        *p = v + 1;
        uint64_t dt = now_ns() - t0;

        samples.push_back(dt);
        if (dt > max_dt) max_dt = dt;
        off += arg->stride;
    }

    size_t p99_idx = samples.empty() ? 0 : (samples.size() * 99) / 100;
    if (p99_idx >= samples.size()) p99_idx = samples.size() - 1;
    std::nth_element(samples.begin(), samples.begin() + p99_idx, samples.end());

    arg->max_ns = max_dt;
    arg->p99_ns = samples.empty() ? 0 : samples[p99_idx];
    arg->touches = samples.size();
    return nullptr;
}

int main(int argc, char** argv) {
    size_t mb = (argc > 1) ? static_cast<size_t>(std::strtoull(argv[1], nullptr, 10)) : 128;
    int threads = (argc > 2) ? std::atoi(argv[2]) : 4;
    size_t iters = (argc > 3) ? static_cast<size_t>(std::strtoull(argv[3], nullptr, 10)) : 100000;
    threads = std::clamp(threads, 1, 256);

    size_t cap = mb * 1024ULL * 1024ULL;
    void* mem = mmap(nullptr, cap, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (mem == MAP_FAILED) { std::perror("mmap"); return 1; }
    madvise(mem, cap, MADV_WILLNEED);

    size_t slice_cap = cap / static_cast<size_t>(threads);
    pthread_t tids[256];
    WorkerArg args[256];

    uint64_t t_start = now_ns();
    for (int i = 0; i < threads; ++i) {
        args[i] = WorkerArg{
            static_cast<uint8_t*>(mem) + static_cast<size_t>(i) * slice_cap,
            slice_cap, 4096ULL, iters, 0, 0, 0
        };
        if (pthread_create(&tids[i], nullptr, worker_main, &args[i]) != 0) {
            std::perror("pthread_create"); munmap(mem, cap); return 1;
        }
    }
    uint64_t total_touches = 0, max_ns = 0, p99_ns = 0;
    for (int i = 0; i < threads; ++i) {
        pthread_join(tids[i], nullptr);
        total_touches += args[i].touches;
        if (args[i].max_ns > max_ns) max_ns = args[i].max_ns;
        if (args[i].p99_ns > p99_ns) p99_ns = args[i].p99_ns;
    }
    double sec = static_cast<double>(now_ns() - t_start) / 1e9;
    double mops = (sec > 0.0) ? (static_cast<double>(total_touches) / sec) / 1e6 : 0.0;

    std::printf("ARENA_WATCH cap_mb=%zu threads=%d touches=%llu elapsed_s=%.4f mops=%.2f p99_touch_ns=%llu max_touch_ns=%llu\n",
                mb, threads, (unsigned long long)total_touches, sec, mops,
                (unsigned long long)p99_ns, (unsigned long long)max_ns);
    munmap(mem, cap);
    return 0;
}
