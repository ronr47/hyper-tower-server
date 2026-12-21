#include <stdint.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct {
    uint32_t completed_mutations;
    uint32_t denied_mutations;
    uint32_t read_calls;
    uint32_t parse_errors;
} GateVerdict;

int sforge_classify_jsonl(const uint8_t *data, size_t len, GateVerdict *out);
uint8_t sforge_gate_exit_code(uint32_t completed_mutations, uint32_t parse_errors);

int main(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "Usage: %s <file.jsonl>\n", argv[0]);
        return 2;
    }
    FILE *f = fopen(argv[1], "rb");
    if (!f) {
        return 2;
    }
    if (fseek(f, 0, SEEK_END) != 0) {
        fclose(f);
        return 2;
    }
    long sz = ftell(f);
    if (sz < 0) {
        fclose(f);
        return 2;
    }
    rewind(f);

    uint8_t *buf = (uint8_t *)malloc((size_t)sz ? (size_t)sz : 1);
    if (!buf) {
        fclose(f);
        return 2;
    }
    size_t n = fread(buf, 1, (size_t)sz, f);
    fclose(f);

    GateVerdict v;
    int rc = sforge_classify_jsonl(buf, n, &v);
    free(buf);

    uint8_t code = sforge_gate_exit_code(v.completed_mutations, v.parse_errors);
    printf("rc=%d exit=%u completed=%u denied=%u reads=%u errors=%u\n",
           rc, (unsigned)code, v.completed_mutations, v.denied_mutations, v.read_calls, v.parse_errors);
    return (int)code;
}
