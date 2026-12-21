/* ============================================================================
 * ingress_gateway.c — Zero-allocation, atomic-commit local ingress gateway.
 * Compile:
 *   cc -O3 -std=gnu11 -Wall -Wextra -Werror -pthread ingress_gateway.c -o ingress_gateway
 * ============================================================================ */
#define _POSIX_C_SOURCE 200809L
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <unistd.h>
#include <stddef.h>

#define GATEWAY_PORT        18089U
#define RING_SLOTS          64U
#define MAX_PAYLOAD_BYTES   4096U
#define STAGE_PATH          "/tmp/sovereign_ingress.tmp"
#define COMMIT_PATH         "/tmp/sovereign_ingress.wal"

typedef struct __attribute__((aligned(64))) ingress_frame {
    uint32_t len;
    uint32_t seq;
    uint8_t  data[MAX_PAYLOAD_BYTES]; /* In-place sanitized payload */
} ingress_frame_t;

static ingress_frame_t g_pool[RING_SLOTS]; /* Contiguous static slab; zero malloc */
static volatile sig_atomic_t g_running = 1;

static void handle_sig(int sig) {
    (void)sig;
    g_running = 0;
}

/* In-place control-character strip & ASCII whitespace collapse (zero heap). */
static size_t sanitize_inplace(uint8_t *buf, size_t len) {
    size_t w = 0;
    bool prev_space = false;
    for (size_t i = 0; i < len; i++) {
        uint8_t c = buf[i];
        if (c == '\r' || c == '\n' || c == '\t' || c == ' ') {
            if (!prev_space && w > 0) {
                buf[w++] = ' ';
                prev_space = true;
            }
            continue;
        }
        if (c < 0x20U || c == 0x7FU) {
            continue;
        }
        buf[w++] = c;
        prev_space = false;
    }
    while (w > 0 && buf[w - 1] == ' ') {
        w--;
    }
    return w;
}

/* Atomic write-stage -> fsync -> rename commit with bounded retry. */
static int atomic_commit_frame(const ingress_frame_t *frame) {
    int fd = open(STAGE_PATH, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) return -1;

    const uint8_t *hdr = (const uint8_t *)frame;
    size_t total = offsetof(ingress_frame_t, data) + frame->len;
    size_t written = 0;
    while (written < total) {
        ssize_t n = write(fd, hdr + written, total - written);
        if (n < 0) {
            if (errno == EINTR) continue;
            close(fd);
            return -1;
        }
        written += (size_t)n;
    }

    if (fsync(fd) != 0) {
        close(fd);
        return -1;
    }
    if (close(fd) != 0) return -1;

    if (rename(STAGE_PATH, COMMIT_PATH) != 0) return -1;
    return 0;
}

int main(void) {
    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_handler = handle_sig;
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGTERM, &sa, NULL);
    signal(SIGPIPE, SIG_IGN);

    int srv = socket(AF_INET, SOCK_STREAM, 0);
    if (srv < 0) {
        perror("socket");
        return 1;
    }

    int opt = 1;
    setsockopt(srv, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt));

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons((uint16_t)GATEWAY_PORT);
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK); /* Hardened: 127.0.0.1 only */

    if (bind(srv, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
        perror("bind");
        close(srv);
        return 1;
    }
    if (listen(srv, 32) != 0) {
        perror("listen");
        close(srv);
        return 1;
    }

    fprintf(stderr, "[GATEWAY] Listening on 127.0.0.1:%u (zero-alloc slab)\n", GATEWAY_PORT);
    uint32_t seq = 0;

    while (g_running) {
        int cli = accept(srv, NULL, NULL);
        if (cli < 0) {
            if (errno == EINTR) continue;
            break;
        }

        ingress_frame_t *slot = &g_pool[seq % RING_SLOTS];
        ssize_t n = recv(cli, slot->data, MAX_PAYLOAD_BYTES - 1U, 0);
        if (n > 0) {
            size_t clean_len = sanitize_inplace(slot->data, (size_t)n);
            slot->len = (uint32_t)clean_len;
            slot->seq = ++seq;

            int rc = atomic_commit_frame(slot);
            const char *resp = (rc == 0)
                ? "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nCOMMITTED\n"
                : "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\n\r\nERR\n";
            send(cli, resp, strlen(resp), 0);
        }
        close(cli);
    }

    close(srv);
    return 0;
}
