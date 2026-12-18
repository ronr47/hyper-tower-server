CC       := gcc
CFLAGS   := -std=c11 -Wall -Wextra -Wpedantic -O2 -D_POSIX_C_SOURCE=200809L
BUILD    := build

SRCS := \
	process/proc_control.c \
	files/file_mgmt.c \
	devices/dev_mgmt.c \
	ipc/info_maint.c \
	ipc/ipc_pipe.c \
	syscalls/direct_syscall.c

BINS := $(patsubst %.c,$(BUILD)/%,$(notdir $(SRCS)))

.PHONY: all clean test

all: $(BINS)

$(BUILD):
	mkdir -p $(BUILD)

$(BUILD)/proc_control: process/proc_control.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

$(BUILD)/file_mgmt: files/file_mgmt.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

$(BUILD)/dev_mgmt: devices/dev_mgmt.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

$(BUILD)/info_maint: ipc/info_maint.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

$(BUILD)/ipc_pipe: ipc/ipc_pipe.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

$(BUILD)/direct_syscall: syscalls/direct_syscall.c | $(BUILD)
	$(CC) $(CFLAGS) $< -o $@

test: all
	@echo "=== Running C11 smoke tests ==="
	./$(BUILD)/file_mgmt
	./$(BUILD)/info_maint
	./$(BUILD)/ipc_pipe
	./$(BUILD)/direct_syscall
	@echo "=== All smoke tests passed ==="

clean:
	rm -rf $(BUILD)
