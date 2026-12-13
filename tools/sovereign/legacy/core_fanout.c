#define _POSIX_C_SOURCE 200809L
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

typedef struct {
    char **items;
    size_t count;
    size_t next;
    pthread_mutex_t lock;
    pthread_mutex_t out_lock;
} job_queue_t;

typedef struct {
    job_queue_t *q;
    int worker_id;
} worker_arg_t;

static uint64_t elapsed_us(struct timespec start, struct timespec end) {
    uint64_t s = (uint64_t)(end.tv_sec - start.tv_sec) * 1000000ULL;
    int64_t d = (end.tv_nsec - start.tv_nsec) / 1000L;
    return (uint64_t)((int64_t)s + d);
}

static void *worker_fn(void *arg) {
    worker_arg_t *w = (worker_arg_t *)arg;
    job_queue_t *q = w->q;

    for (;;) {
        size_t idx = 0;
        bool has_job = false;
        pthread_mutex_lock(&q->lock);
        if (q->next < q->count) {
            idx = q->next++;
            has_job = true;
        }
        pthread_mutex_unlock(&q->lock);
        if (!has_job) break;

        const char *cmd = q->items[idx];
        struct timespec t0, t1;
        clock_gettime(CLOCK_MONOTONIC, &t0);
        int raw_status = system(cmd);
        clock_gettime(CLOCK_MONOTONIC, &t1);

        int exit_code = WIFEXITED(raw_status) ? WEXITSTATUS(raw_status) : -1;
        uint64_t dur_us = elapsed_us(t0, t1);

        pthread_mutex_lock(&q->out_lock);
        printf("{\"job\":%zu,\"worker\":%d,\"exit\":%d,\"us\":%llu}\n",
               idx, w->worker_id, exit_code, (unsigned long long)dur_us);
        fflush(stdout);
        pthread_mutex_unlock(&q->out_lock);
    }
    return NULL;
}

int main(int argc, char **argv) {
    long nprocs = sysconf(_SC_NPROCESSORS_ONLN);
    int workers = (nprocs > 0) ? (int)nprocs : 4;
    if (argc == 2) {
        int requested = atoi(argv[1]);
        if (requested > 0) workers = requested;
    }

    job_queue_t q = { .items = NULL, .count = 0, .next = 0 };
    pthread_mutex_init(&q.lock, NULL);
    pthread_mutex_init(&q.out_lock, NULL);

    size_t cap = 64;
    q.items = calloc(cap, sizeof(char *));
    if (!q.items) return 1;

    char *line = NULL;
    size_t line_cap = 0;
    ssize_t nread;
    while ((nread = getline(&line, &line_cap, stdin)) != -1) {
        while (nread > 0 && (line[nread - 1] == '\n' || line[nread - 1] == '\r')) {
            line[--nread] = '\0';
        }
        if (nread == 0) continue;
        if (q.count == cap) {
            cap *= 2;
            char **grown = realloc(q.items, cap * sizeof(char *));
            if (!grown) return 1;
            q.items = grown;
        }
        q.items[q.count] = strdup(line);
        if (!q.items[q.count]) return 1;
        q.count++;
    }
    free(line);

    if (q.count == 0) {
        free(q.items);
        return 0;
    }

    int thread_count = ((size_t)workers < q.count) ? workers : (int)q.count;
    pthread_t *tids = calloc((size_t)thread_count, sizeof(pthread_t));
    worker_arg_t *args = calloc((size_t)thread_count, sizeof(worker_arg_t));
    if (!tids || !args) return 1;

    for (int i = 0; i < thread_count; i++) {
        args[i].q = &q;
        args[i].worker_id = i;
        pthread_create(&tids[i], NULL, worker_fn, &args[i]);
    }
    for (int i = 0; i < thread_count; i++) {
        pthread_join(tids[i], NULL);
    }

    for (size_t i = 0; i < q.count; i++) free(q.items[i]);
    free(q.items);
    free(tids);
    free(args);
    pthread_mutex_destroy(&q.lock);
    pthread_mutex_destroy(&q.out_lock);
    return 0;
}
