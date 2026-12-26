#define _POSIX_C_SOURCE 200809L
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

int main(void) {
    int pipefd[2];
    if (pipe(pipefd) != 0) {
        perror("pipe");
        return EXIT_FAILURE;
    }
    pid_t pid = fork();
    if (pid < 0) {
        perror("fork");
        close(pipefd[0]);
        close(pipefd[1]);
        return EXIT_FAILURE;
    }
    if (pid == 0) {
        close(pipefd[0]);
        const char msg[] = "PIPE-FRAME-64B";
        ssize_t w = write(pipefd[1], msg, strlen(msg));
        close(pipefd[1]);
        _exit((w == (ssize_t)strlen(msg)) ? 0 : 1);
    }
    close(pipefd[1]);
    char buf[64] = {0};
    ssize_t r = read(pipefd[0], buf, sizeof(buf) - 1);
    close(pipefd[0]);
    int status = 0;
    if (waitpid(pid, &status, 0) < 0) {
        perror("waitpid");
        return EXIT_FAILURE;
    }
    if (r < 0) {
        perror("read");
        return EXIT_FAILURE;
    }
    buf[r] = '\0';
    printf("ipc_msg=%s child_status=%d\n", buf, WIFEXITED(status) ? WEXITSTATUS(status) : -1);
    return EXIT_SUCCESS;
}
