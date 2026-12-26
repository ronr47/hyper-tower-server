#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ioctl.h>
#include <unistd.h>

int main(void) {
    int fd = open("/dev/null", O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        perror("open /dev/null");
        return EXIT_FAILURE;
    }
    int arg = 0;
    int rc = ioctl(fd, 0x541B, &arg);
    if (rc < 0) {
        printf("ioctl_fionread_dev_null=rejected (errno=%d)\n", errno);
    } else {
        printf("ioctl_fionread_dev_null=ok val=%d\n", arg);
    }
    if (close(fd) != 0) {
        perror("close");
        return EXIT_FAILURE;
    }
    return EXIT_SUCCESS;
}
