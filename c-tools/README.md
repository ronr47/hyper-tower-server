# C11 Systems Programming Utilities

Minimal, strict C11 (`-std=c11 -Wall -Wextra -Wpedantic -O2`) reference programs:

- `process/proc_control.c` — `fork`, `execve`, `wait`
- `files/file_mgmt.c` — `open`, `read`, `write`, `close`
- `devices/dev_mgmt.c` — `ioctl` (`TIOCGWINSZ`)
- `ipc/info_maint.c` — `getpid`, `getppid`, `gettimeofday`
- `ipc/ipc_pipe.c` — `pipe` + `fork`
- `syscalls/direct_syscall.c` — inline assembly `openat` + `close` (x86-64 / ARM64)

Build & run smoke tests:
```bash
make all
make test
