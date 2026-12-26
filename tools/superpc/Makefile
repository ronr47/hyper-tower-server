CC      ?= cc
CFLAGS  := -std=c11 -Wall -Wextra -Werror -pedantic -O3 -march=native \
           -I../../docs/truth-blueprint/include
BINS    := silicon_hud arena_bench shm_ring_xray

.PHONY: all clean
all: $(BINS)

%: %.c
	$(CC) $(CFLAGS) $< -o $@

clean:
	rm -f $(BINS)
