#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

int main(void) {
    char path[] = "/tmp/scg_c11_file_XXXXXX";
    int fd = mkstemp(path);
    if (fd < 0) {
        perror("mkstemp");
        return EXIT_FAILURE;
    }
    const char msg[] = "SCG-C11-FILE-OK\n";
    size_t len = strlen(msg);
    ssize_t w = write(fd, msg, len);
    if (w < 0 || (size_t)w != len) {
        perror("write");
        close(fd);
        unlink(path);
        return EXIT_FAILURE;
    }
    if (lseek(fd, 0, SEEK_SET) < 0) {
        perror("lseek");
        close(fd);
        unlink(path);
        return EXIT_FAILURE;
    }
    char buf[64] = {0};
    ssize_t r = read(fd, buf, sizeof(buf) - 1);
    if (r < 0) {
        perror("read");
        close(fd);
        unlink(path);
        return EXIT_FAILURE;
    }
    buf[r] = '\0';
    printf("read_bytes=%zd payload=%s", r, buf);
    if (close(fd) != 0) {
        perror("close");
        unlink(path);
        return EXIT_FAILURE;
    }
    if (unlink(path) != 0) {
        perror("unlink");
        return EXIT_FAILURE;
    }
    return EXIT_SUCCESS;
}
