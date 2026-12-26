# SCG C11 Systems Utilities

Compiled with `gcc -std=c11 -Wall -Wextra -Wpedantic -O2 -D_POSIX_C_SOURCE=200809L -D_GNU_SOURCE`:

- `process/proc_demo.c` (`build/proc_demo`): Demonstrates `fork`, `execve`, and `waitpid`.
- `files/file_demo.c` (`build/file_demo`): Demonstrates `mkstemp`, `write`, `lseek`, `read`, `close`, and `unlink`.
- `devices/dev_demo.c` (`build/dev_demo`): Demonstrates `open` on `/dev/null`, `ioctl`, and `close`.
- `ipc/pipe_demo.c` (`build/pipe_demo`): Demonstrates `pipe`, `fork`, `read`/`write`, and `waitpid`.
- `syscalls/syscall_demo.c` (`build/syscall_demo`): Demonstrates architecture check, `getpid`, `getppid`, `gettimeofday`, and `syscall(SYS_gettid)`.

Build & test:

```bash
make -C c-tools test
make -C c-tools clean
