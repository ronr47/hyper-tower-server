CC       ?= gcc
CFLAGS   := -std=c11 -Wall -Wextra -Wpedantic -O2 -D_POSIX_C_SOURCE=200809L -D_GNU_SOURCE
BUILD    := build

SRCS := \
	process/proc_demo.c \
	files/file_demo.c \
	devices/dev_demo.c \
	ipc/pipe_demo.c \
	syscalls/syscall_demo.c

BINS := $(patsubst %.c,$(BUILD)/%,$(notdir $(SRCS)))

.PHONY: all clean test check-srcs

all: check-srcs $(BINS)

check-srcs:
	@for s in $(SRCS); do \
		if [ ! -f "$$s" ]; then \
			echo "missing source: c-tools/$$s" >&2; \
			exit 1; \
		fi; \
	done

$(BUILD):
	mkdir -p $(BUILD)

$(BUILD)/proc_demo: process/proc_demo.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

$(BUILD)/file_demo: files/file_demo.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

$(BUILD)/dev_demo: devices/dev_demo.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

$(BUILD)/pipe_demo: ipc/pipe_demo.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

$(BUILD)/syscall_demo: syscalls/syscall_demo.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

test: all
	@set -e; \
	for b in $(BINS); do \
		echo "=== Running $$b ==="; \
		"./$$b"; \
	done

clean:
	rm -rf $(BUILD) process/proc_demo files/file_demo devices/dev_demo ipc/pipe_demo syscalls/syscall_demo
