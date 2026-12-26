#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <stdio.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <unistd.h>

#if !defined(__x86_64__)
#error "This target requires x86_64"
#endif

int main(void) {
    long tid = syscall(SYS_gettid);
    pid_t pid = getpid();
    pid_t ppid = getppid();
    struct timeval tv;
    if (gettimeofday(&tv, NULL) != 0) {
        perror("gettimeofday");
        return EXIT_FAILURE;
    }
    printf("arch=x86_64 pid=%ld ppid=%ld tid=%ld sec=%ld\n",
           (long)pid, (long)ppid, tid, (long)tv.tv_sec);
    return EXIT_SUCCESS;
}
