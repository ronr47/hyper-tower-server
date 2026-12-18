/* elf_payload.c — test program the kernel loads from GPT partition 2 with
 * elf_load and calls in ring 0. One segment of each kind: .text (RX),
 * .rodata (R), .data + .bss (RW). It returns 0xBAD if .bss was not zero,
 * otherwise a value the kernel recomputes (see payload_expected). */
#include <stdint.h>

uint64_t payload_entry(uint64_t seed);

static const volatile uint32_t table[8] = { 3, 1, 4, 1, 5, 9, 2, 6 };   /* .rodata */
static uint64_t counter = 0x1111;                                    /* .data */
static volatile uint8_t scratch[5000];                               /* .bss, two pages */

uint64_t payload_entry(uint64_t seed) {
    for (unsigned i = 0; i < sizeof scratch; i++) {
        if (scratch[i] != 0) {
            return 0xBAD;
        }
    }
    for (unsigned i = 0; i < sizeof scratch; i++) {
        scratch[i] = (uint8_t)i;
    }
    uint64_t acc = seed;
    for (unsigned i = 0; i < 8; i++) {
        acc = acc * 31u + table[i];
    }
    counter += acc;
    return counter ^ scratch[sizeof scratch - 1];
}
