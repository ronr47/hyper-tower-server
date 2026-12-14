#define _GNU_SOURCE
#include <arpa/inet.h>
#include <fcntl.h>
#include <inttypes.h>
#include <netinet/in.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#define MAX_CORES 256

typedef struct {
    uint64_t user, nice, sys, idle, iowait, irq, softirq, steal;
} CpuTick;

static int read_file_buf(const char *path, char *buf, size_t cap) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) return -1;
    ssize_t n = read(fd, buf, cap - 1);
    close(fd);
    if (n <= 0) return -1;
    buf[n] = '\0';
    return (int)n;
}

static int parse_cpu_ticks(CpuTick *ticks, int max_cores) {
    char buf[32768];
    if (read_file_buf("/proc/stat", buf, sizeof(buf)) < 0) return 0;

    int count = 0;
    char *line = strtok(buf, "\n");
    while (line && count < max_cores) {
        if (strncmp(line, "cpu", 3) == 0 && line[3] >= '0' && line[3] <= '9') {
            sscanf(line + 3, "%*d %lu %lu %lu %lu %lu %lu %lu %lu",
                   &ticks[count].user, &ticks[count].nice, &ticks[count].sys,
                   &ticks[count].idle, &ticks[count].iowait, &ticks[count].irq,
                   &ticks[count].softirq, &ticks[count].steal);
            count++;
        }
        line = strtok(NULL, "\n");
    }
    return count;
}

static void read_mem_gb(double *used_gb, double *total_gb) {
    char buf[8192];
    *used_gb = 0;
    *total_gb = 0;
    if (read_file_buf("/proc/meminfo", buf, sizeof(buf)) < 0) return;

    uint64_t total_kb = 0, avail_kb = 0;
    char *line = strtok(buf, "\n");
    while (line) {
        if (strncmp(line, "MemTotal:", 9) == 0) sscanf(line + 9, "%lu", &total_kb);
        else if (strncmp(line, "MemAvailable:", 13) == 0) sscanf(line + 13, "%lu", &avail_kb);
        line = strtok(NULL, "\n");
    }
    *total_gb = (double)total_kb / (1024.0 * 1024.0);
    *used_gb = (double)(total_kb - avail_kb) / (1024.0 * 1024.0);
}

/* ---- Topology panel -------------------------------------------------------
 * Shows what telemetry_server reports about a det-topo-evo run. Only ever sends GET.
 * Its own thread does the fetching, so a slow server cannot delay the display. */

#define TELEMETRY_PORT_DEFAULT 9100
#define FETCH_INTERVAL_US 250000
#define STALE_AFTER_MS 2500

typedef struct {
    uint64_t seq, generation, edges, max_edges;
    int64_t score, max_score;
    char state[16], hash[24];
    int64_t last_alive_ms; /* when the emitter last showed life, on our clock */
    bool known;            /* there has been a snapshot */
    bool reachable;        /* the last request worked */
} Topology;

static pthread_mutex_t topology_lock = PTHREAD_MUTEX_INITIALIZER;
static Topology topology;

static int64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* Returns the body of a 200 response inside buf, or NULL. Takes about a second at most. */
static char *http_get(uint16_t port, const char *path, char *buf, size_t cap) {
    int fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return NULL;
    struct timeval limit = {.tv_sec = 0, .tv_usec = 250000};
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof(limit));
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &limit, sizeof(limit));
    struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons(port)};
    to.sin_addr.s_addr = htonl(INADDR_LOOPBACK);

    char request[128];
    int len = snprintf(request, sizeof(request), "GET %s HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n", path);
    size_t used = 0;
    bool complete = false;
    if (connect(fd, (struct sockaddr *)&to, sizeof(to)) == 0 &&
        send(fd, request, (size_t)len, MSG_NOSIGNAL) == len) {
        int64_t deadline = now_ms() + 750;
        while (used < cap - 1 && now_ms() < deadline) {
            ssize_t n = recv(fd, buf + used, cap - 1 - used, 0);
            if (n <= 0) {
                complete = (n == 0); /* the server closes after its answer */
                break;
            }
            used += (size_t)n;
        }
    }
    close(fd);
    buf[used] = '\0';
    if (!complete || strncmp(buf, "HTTP/1.1 200 ", 13) != 0) return NULL;
    char *body = strstr(buf, "\r\n\r\n");
    return body ? body + 4 : NULL;
}

/* The value after "key": in the server's flat JSON, or NULL. */
static const char *json_value(const char *json, const char *key) {
    char quoted[40];
    snprintf(quoted, sizeof(quoted), "\"%s\":", key);
    const char *at = strstr(json, quoted);
    return at ? at + strlen(quoted) : NULL;
}

static bool json_number(const char *json, const char *key, int64_t *out) {
    const char *at = json_value(json, key);
    return at && sscanf(at, "%" SCNd64, out) == 1;
}

static bool json_count(const char *json, const char *key, uint64_t *out) {
    const char *at = json_value(json, key);
    return at && *at != '-' && sscanf(at, "%" SCNu64, out) == 1;
}

/* Copies only characters that are safe to print in a terminal. */
static bool json_word(const char *json, const char *key, char *out, size_t cap) {
    const char *at = json_value(json, key);
    if (!at || *at++ != '"') return false;
    size_t n = strspn(at, "abcdefghijklmnopqrstuvwxyz0123456789");
    if (n == 0 || n >= cap || at[n] != '"') return false;
    memcpy(out, at, n);
    out[n] = '\0';
    return true;
}

static void *follow_topology(void *port) {
    char buf[4096];
    for (;;) {
        char *json = http_get(*(uint16_t *)port, "/api/topology/snapshot", buf, sizeof(buf));
        Topology next = {0};
        int64_t age = 0;
        /* All or nothing: a partial answer must not leave invented zeros on the screen. */
        bool parsed = json && json_count(json, "seq", &next.seq) && json_number(json, "age_ms", &age) &&
                      json_count(json, "generation", &next.generation) &&
                      json_number(json, "score", &next.score) &&
                      json_number(json, "max_score", &next.max_score) &&
                      json_count(json, "edges", &next.edges) &&
                      json_count(json, "max_edges", &next.max_edges) &&
                      json_word(json, "state", next.state, sizeof(next.state)) &&
                      json_word(json, "graph_hash", next.hash, sizeof(next.hash));
        pthread_mutex_lock(&topology_lock);
        if (parsed) {
            topology = next;
            topology.last_alive_ms = now_ms() - age;
            topology.known = true;
        }
        topology.reachable = (json != NULL);
        pthread_mutex_unlock(&topology_lock);
        usleep(FETCH_INTERVAL_US);
    }
    return NULL;
}

/* \033[K clears what a longer line left behind. */
static void print_topology(void) {
    pthread_mutex_lock(&topology_lock);
    Topology t = topology;
    pthread_mutex_unlock(&topology_lock);

    if (!t.known) {
        printf("TOPOLOGY : [NO SNAPSHOT] %s\033[K\n",
               t.reachable ? "waiting for det-topo-evo --publish" : "telemetry_server not reachable");
        printf("\033[K\n\033[K\n");
        return;
    }
    int64_t age = now_ms() - t.last_alive_ms;
    if (age > STALE_AFTER_MS)
        printf("TOPOLOGY : [STALE %" PRId64 "s]", age / 1000);
    else
        printf("TOPOLOGY : [LIVE]");
    printf("  STATE: %-9s  SEQ: %08" PRIu64 "%s\033[K\n", t.state, t.seq,
           t.reachable ? "" : "  (telemetry_server not reachable)");
    printf("           GEN: %-10" PRIu64 "  SCORE: %" PRId64 " / %" PRId64 "  EDGES: %" PRIu64 " / %" PRIu64 "\033[K\n",
           t.generation, t.score, t.max_score, t.edges, t.max_edges);
    printf("           HASH: %s\033[K\n", t.hash);
}

int main(int argc, char **argv) {
    int iterations = (argc >= 2) ? atoi(argv[1]) : 5;
    const char *bars[] = {" ", "▂", "▃", "▄", "▅", "▆", "▇", "█"};

    CpuTick prev[MAX_CORES] = {0}, curr[MAX_CORES] = {0};
    int ncores = parse_cpu_ticks(prev, MAX_CORES);
    if (ncores <= 0) return 1;

    static uint16_t port = TELEMETRY_PORT_DEFAULT;
    const char *wanted = getenv("HTS_TELEMETRY_PORT");
    if (wanted) {
        char *end;
        long value = strtol(wanted, &end, 10);
        if (*wanted == '\0' || *end != '\0' || value < 1 || value > 65535) {
            fprintf(stderr, "HTS_TELEMETRY_PORT must be a port number, not \"%s\"\n", wanted);
            return 2;
        }
        port = (uint16_t)value;
    }
    pthread_t follower;
    if (pthread_create(&follower, NULL, follow_topology, &port) != 0) {
        fprintf(stderr, "cannot start the topology thread\n");
        return 1;
    }

    printf("\033[2J\033[H");
    for (int iter = 0; iter < iterations; iter++) {
        usleep(250000); // 250ms hardware sample window
        parse_cpu_ticks(curr, MAX_CORES);

        double used_gb, total_gb;
        read_mem_gb(&used_gb, &total_gb);

        printf("\033[H");
        printf("LINUM SOVEREIGN HUD // CORES: %d | RAM: %.1f / %.1f GB (%.0f%%)\033[K\n",
               ncores, used_gb, total_gb, (used_gb / total_gb) * 100.0);
        printf("────────────────────────────────────────────────────────────────\n");
        printf("CORE MAP : ");

        double total_util = 0.0;
        for (int i = 0; i < ncores; i++) {
            uint64_t prev_idle = prev[i].idle + prev[i].iowait;
            uint64_t curr_idle = curr[i].idle + curr[i].iowait;
            uint64_t prev_tot = prev_idle + prev[i].user + prev[i].nice + prev[i].sys + prev[i].irq + prev[i].softirq + prev[i].steal;
            uint64_t curr_tot = curr_idle + curr[i].user + curr[i].nice + curr[i].sys + curr[i].irq + curr[i].softirq + curr[i].steal;

            uint64_t dt = curr_tot - prev_tot;
            uint64_t didle = curr_idle - prev_idle;
            double util = (dt > 0) ? (double)(dt - didle) * 100.0 / (double)dt : 0.0;
            total_util += util;

            int idx = (int)(util / 12.6);
            if (idx < 0) idx = 0;
            if (idx > 7) idx = 7;
            printf("%s", bars[idx]);
            if ((i + 1) % 32 == 0 && i + 1 < ncores) printf("\n           ");
        }
        printf("\nAGGREGATE: %.1f%% Compute Load | Status: %s\033[K\n",
               total_util / ncores, (used_gb / total_gb > 0.92) ? "PRESSURE" : "OPTIMAL [0x42]");
        print_topology();
        fflush(stdout);
        memcpy(prev, curr, sizeof(CpuTick) * (size_t)ncores);
    }
    return 0;
}
