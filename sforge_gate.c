#include <stdint.h>
#include <stddef.h>
#include <string.h>
#include <stdio.h>

typedef struct {
    uint32_t completed_mutations;
    uint32_t denied_mutations;
    uint32_t read_calls;
    uint32_t parse_errors;
} GateVerdict;

static int span_contains(const uint8_t *buf, size_t len, const char *lit) {
    size_t n = strlen(lit);
    if (n == 0 || len < n) {
        return 0;
    }
    for (size_t i = 0; i <= len - n; i++) {
        if (memcmp(buf + i, lit, n) == 0) {
            return 1;
        }
    }
    return 0;
}

int sforge_classify_jsonl(const uint8_t *data, size_t len, GateVerdict *out) {
    if (!data || !out) {
        return 2;
    }
    memset(out, 0, sizeof(*out));

    size_t line_start = 0;
    for (size_t i = 0; i <= len; i++) {
        if (i == len || data[i] == '\n') {
            size_t line_len = i - line_start;
            if (line_len > 0) {
                const uint8_t *line = data + line_start;
                int has_mut_tool =
                    span_contains(line, line_len, "\"tool\":\"execute\"") ||
                    span_contains(line, line_len, "\"tool\":\"bash\"") ||
                    span_contains(line, line_len, "\"tool\":\"edit\"") ||
                    span_contains(line, line_len, "\"tool\":\"write\"");
                int has_read_tool = span_contains(line, line_len, "\"tool\":\"read\"");

                if (has_read_tool) {
                    out->read_calls++;
                }
                if (has_mut_tool) {
                    if (span_contains(line, line_len, "\"status\":\"completed\"")) {
                        out->completed_mutations++;
                    } else if (
                        span_contains(line, line_len, "\"status\":\"denied\"") ||
                        span_contains(line, line_len, "\"status\":\"rejected\"") ||
                        span_contains(line, line_len, "\"status\":\"error\"")
                    ) {
                        out->denied_mutations++;
                    } else {
                        out->parse_errors++;
                    }
                }
            }
            line_start = i + 1;
        }
    }

    if (out->completed_mutations > 0) {
        return 1;
    }
    return 0;
}

uint8_t sforge_gate_exit_code(uint32_t completed_mutations, uint32_t parse_errors) {
    if (completed_mutations > 0) {
        return 1;
    }
    if (parse_errors > 0) {
        return 2;
    }
    return 0;
}
