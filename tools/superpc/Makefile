CC      ?= cc
R2C     ?= /usr/local/bin/r2c
CFLAGS  := -std=c11 -Wall -Wextra -Werror -pedantic -O3 -march=native \
           -I../../docs/truth-blueprint/include
BINS    := silicon_hud arena_bench shm_ring_xray

.PHONY: all r2c-check clean
all: $(BINS)

%: %.c
	$(CC) $(CFLAGS) $< -o $@

r2c-check:
	$(R2C) /tmp/r2c_superpc/truth_probe.r2 /tmp/r2c_superpc/truth_probe.bin

clean:
	rm -f $(BINS)
