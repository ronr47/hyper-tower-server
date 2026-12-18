#define _GNU_SOURCE
#include <fcntl.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#if defined(__AVX2__)
#include <immintrin.h>
#endif

/* ── Zero-Malloc Anonymous mmap Bump Arena ───────────────────────────────── */
typedef struct {
    uint8_t *base;
    size_t   cap;
    size_t   used;
} slab_arena_t;

static slab_arena_t arena_create(size_t cap_bytes) {
    int flags = MAP_PRIVATE | MAP_ANONYMOUS;
#ifdef MAP_NORESERVE
    flags |= MAP_NORESERVE;
#endif
    void *p = mmap(NULL, cap_bytes, PROT_READ | PROT_WRITE, flags, -1, 0);
    if (p == MAP_FAILED) {
        perror("mmap arena");
        exit(1);
    }
    return (slab_arena_t){ .base = (uint8_t *)p, .cap = cap_bytes, .used = 0U };
}

static void *arena_alloc(slab_arena_t *a, size_t bytes, size_t align) {
    size_t mask = align - 1U;
    size_t off  = (a->used + mask) & ~mask;
    if (bytes > a->cap || off > a->cap - bytes) {
        fprintf(stderr, "v8_slab_autopsy: arena exhausted (%zu + %zu > %zu)\n", off, bytes, a->cap);
        exit(1);
    }
    void *ptr = a->base + off;
    a->used = off + bytes;
    return ptr;
}

static void arena_destroy(slab_arena_t *a) {
    if (a->base && a->cap) {
        munmap(a->base, a->cap);
    }
    *a = (slab_arena_t){0};
}

static inline uint64_t ns_now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

/* ── Zero-DOM Streaming JSON Lexer Primitives ────────────────────────────── */
typedef struct {
    uint64_t off;
    uint32_t len;
} str_slice_t;

static inline const char *skip_ws(const char *p, const char *end) {
    while (p < end && (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r')) {
        p++;
    }
    return p;
}

/* Advances past a double-quoted JSON string starting AT opening `"`, returning pointer past closing `"` */
static inline const char *scan_json_string(const char *base, const char *p, const char *end,
                                           str_slice_t *out_slice) {
    if (p >= end || *p != '"') return NULL;
    p++;
    const char *start = p;
    while (p < end) {
        char c = *p;
        if (c == '\\') {
            p += (p + 1 < end) ? 2 : 1;
            continue;
        }
        if (c == '"') {
            if (out_slice) {
                out_slice->off = (uint64_t)(start - base);
                out_slice->len = (uint32_t)(p - start);
            }
            return p + 1;
        }
        p++;
    }
    return NULL;
}

/* Skips any arbitrary JSON value (object, array, string, number, bool, null) in O(len) with zero recursion */
static const char *skip_json_value(const char *base, const char *p, const char *end) {
    p = skip_ws(p, end);
    if (p >= end) return end;
    if (*p == '"') {
        return scan_json_string(base, p, end, NULL);
    }
    if (*p == '{' || *p == '[') {
        int depth = 1;
        p++;
        while (p < end && depth > 0) {
            char c = *p;
            if (c == '"') {
                p = scan_json_string(base, p, end, NULL);
                if (!p) return end;
                continue;
            }
            if (c == '{' || c == '[') depth++;
            else if (c == '}' || c == ']') depth--;
            p++;
        }
        return p;
    }
    while (p < end && *p != ',' && *p != '}' && *p != ']' &&
           *p != ' ' && *p != '\t' && *p != '\n' && *p != '\r') {
        p++;
    }
    return p;
}

static inline bool slice_eq(const char *base, str_slice_t s, const char *lit) {
    size_t l = strlen(lit);
    return (s.len == l) && (memcmp(base + s.off, lit, l) == 0);
}

static inline bool slice_contains(const char *base, str_slice_t s, const char *sub) {
    size_t l = strlen(sub);
    if (l == 0U) return true;
    if (s.len < l) return false;
    return memmem(base + s.off, s.len, sub, l) != NULL;
}

static void print_unescaped_slice(FILE *out, const char *base, str_slice_t s, size_t max_chars) {
    const char *p = base + s.off;
    const char *end = p + s.len;
    size_t emitted = 0U;
    while (p < end && emitted < max_chars) {
        if (*p == '\\' && (p + 1 < end)) {
            p++;
            switch (*p) {
                case 'n':  fputs("\\n", out); break;
                case 'r':  fputs("\\r", out); break;
                case 't':  fputs("\\t", out); break;
                case '"':  fputc('"',   out); break;
                case '\\': fputc('\\',  out); break;
                default:   fputc(*p,    out); break;
            }
            p++;
        } else {
            fputc(*p++, out);
        }
        emitted++;
    }
    if (p < end) fputs("...", out);
}

static inline bool parse_next_i64(const char **pp, const char *end, int64_t *out_val) {
    const char *p = *pp;
    while (p < end && (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r' || *p == ',')) {
        p++;
    }
    if (p >= end || *p == ']') {
        *pp = p;
        return false;
    }
    bool neg = false;
    if (*p == '-') { neg = true; p++; }
    if (p >= end || *p < '0' || *p > '9') {
        *pp = p;
        return false;
    }
    int64_t v = 0;
    while (p < end && *p >= '0' && *p <= '9') {
        v = (v * 10) + (int64_t)(*p - '0');
        p++;
    }
    *out_val = neg ? -v : v;
    *pp = p;
    return true;
}

/* ── Top-Level .heapsnapshot Section Locator (Exact Depth-1 Key Scan) ────── */
typedef struct {
    const char *snapshot_obj;
    const char *nodes_arr;   /* points right after opening `[` of "nodes"   */
    const char *edges_arr;   /* points right after opening `[` of "edges"   */
    const char *strings_arr; /* points right after opening `[` of "strings" */
    uint64_t    node_count;
    uint64_t    edge_count;
    bool        has_counts;
} v8_sections_t;

typedef struct {
    int         node_stride;
    int         idx_type, idx_name, idx_id, idx_self_size, idx_edge_count, idx_detached;
    int         edge_stride;
    int         eidx_type, eidx_name_or_idx, eidx_to_node;
    str_slice_t node_type_names[32];
    int         node_type_count;
    str_slice_t edge_type_names[16];
    int         edge_type_count;
} v8_meta_t;

typedef struct {
    uint32_t type;
    uint32_t name_idx;
    uint64_t id;
    uint64_t self_size;
    uint32_t edge_deg;
    uint8_t  detached;
} v8_node_t;

static int parse_flat_string_array(const char *base, const char *arr_after_bracket, const char *end,
                                   str_slice_t *out, int cap) {
    const char *p = arr_after_bracket;
    int cnt = 0;
    while (p && p < end && cnt < cap) {
        p = skip_ws(p, end);
        if (p >= end || *p == ']') break;
        if (*p == ',') { p++; continue; }
        if (*p == '"') {
            p = scan_json_string(base, p, end, &out[cnt]);
            if (!p) break;
            cnt++;
        } else {
            p = skip_json_value(base, p, end);
        }
    }
    return cnt;
}

static void parse_meta_object(const char *base, const char *p, const char *end, v8_meta_t *m) {
    p = skip_ws(p, end);
    if (p >= end || *p != '{') return;
    p++;

    while (p && p < end) {
        p = skip_ws(p, end);
        if (p >= end || *p == '}') break;
        if (*p == ',') { p++; continue; }
        str_slice_t key = {0};
        p = scan_json_string(base, p, end, &key);
        if (!p) break;
        p = skip_ws(p, end);
        if (p >= end || *p != ':') break;
        p = skip_ws(p + 1, end);

        if (slice_eq(base, key, "node_fields") && p < end && *p == '[') {
            str_slice_t nf[16];
            int nfc = parse_flat_string_array(base, p + 1, end, nf, 16);
            if (nfc >= 5) {
                m->node_stride = nfc;
                m->idx_detached = -1;
                for (int i = 0; i < nfc; i++) {
                    if (slice_eq(base, nf[i], "type"))              m->idx_type = i;
                    else if (slice_eq(base, nf[i], "name"))         m->idx_name = i;
                    else if (slice_eq(base, nf[i], "id"))           m->idx_id = i;
                    else if (slice_eq(base, nf[i], "self_size"))    m->idx_self_size = i;
                    else if (slice_eq(base, nf[i], "edge_count"))   m->idx_edge_count = i;
                    else if (slice_eq(base, nf[i], "detachedness")) m->idx_detached = i;
                }
            }
            p = skip_json_value(base, p, end);
        } else if (slice_eq(base, key, "edge_fields") && p < end && *p == '[') {
            str_slice_t ef[8];
            int efc = parse_flat_string_array(base, p + 1, end, ef, 8);
            if (efc >= 3) {
                m->edge_stride = efc;
                for (int i = 0; i < efc; i++) {
                    if (slice_eq(base, ef[i], "type"))               m->eidx_type = i;
                    else if (slice_eq(base, ef[i], "name_or_index")) m->eidx_name_or_idx = i;
                    else if (slice_eq(base, ef[i], "to_node"))       m->eidx_to_node = i;
                }
            }
            p = skip_json_value(base, p, end);
        } else if (slice_eq(base, key, "node_types") && p < end && *p == '[') {
            const char *inner = skip_ws(p + 1, end);
            if (inner < end && *inner == '[') {
                m->node_type_count = parse_flat_string_array(base, inner + 1, end, m->node_type_names, 32);
            }
            p = skip_json_value(base, p, end);
        } else if (slice_eq(base, key, "edge_types") && p < end && *p == '[') {
            const char *inner = skip_ws(p + 1, end);
            if (inner < end && *inner == '[') {
                m->edge_type_count = parse_flat_string_array(base, inner + 1, end, m->edge_type_names, 16);
            }
            p = skip_json_value(base, p, end);
        } else {
            p = skip_json_value(base, p, end);
        }
    }
}

static void parse_snapshot_header_obj(const char *base, const char *p, const char *end,
                                      v8_sections_t *sec, v8_meta_t *meta) {
    p = skip_ws(p, end);
    if (p >= end || *p != '{') return;
    p++;
    bool got_nc = false, got_ec = false;

    while (p && p < end) {
        p = skip_ws(p, end);
        if (p >= end || *p == '}') break;
        if (*p == ',') { p++; continue; }
        str_slice_t key = {0};
        p = scan_json_string(base, p, end, &key);
        if (!p) break;
        p = skip_ws(p, end);
        if (p >= end || *p != ':') break;
        p = skip_ws(p + 1, end);

        if (slice_eq(base, key, "meta")) {
            parse_meta_object(base, p, end, meta);
            p = skip_json_value(base, p, end);
        } else if (slice_eq(base, key, "node_count")) {
            int64_t v = 0;
            if (parse_next_i64(&p, end, &v) && v >= 0) { sec->node_count = (uint64_t)v; got_nc = true; }
        } else if (slice_eq(base, key, "edge_count")) {
            int64_t v = 0;
            if (parse_next_i64(&p, end, &v) && v >= 0) { sec->edge_count = (uint64_t)v; got_ec = true; }
        } else {
            p = skip_json_value(base, p, end);
        }
    }
    sec->has_counts = got_nc && got_ec;
}

static bool locate_heapsnapshot_sections(const char *base, size_t len,
                                         v8_sections_t *sec, v8_meta_t *meta) {
    memset(sec, 0, sizeof(*sec));
    memset(meta, 0, sizeof(*meta));
    meta->node_stride = 7;
    meta->idx_type = 0; meta->idx_name = 1; meta->idx_id = 2;
    meta->idx_self_size = 3; meta->idx_edge_count = 4; meta->idx_detached = -1;
    meta->edge_stride = 3;
    meta->eidx_type = 0; meta->eidx_name_or_idx = 1; meta->eidx_to_node = 2;

    const char *end = base + len;
    const char *p = skip_ws(base, end);
    if (p >= end || *p != '{') return false;
    p++;

    while (p && p < end) {
        p = skip_ws(p, end);
        if (p >= end || *p == '}') break;
        if (*p == ',') { p++; continue; }

        str_slice_t key = {0};
        p = scan_json_string(base, p, end, &key);
        if (!p) return false;
        p = skip_ws(p, end);
        if (p >= end || *p != ':') return false;
        p = skip_ws(p + 1, end);

        if (slice_eq(base, key, "snapshot") && p < end && *p == '{') {
            sec->snapshot_obj = p;
            parse_snapshot_header_obj(base, p, end, sec, meta);
            p = skip_json_value(base, p, end);
        } else if (slice_eq(base, key, "nodes") && p < end && *p == '[') {
            sec->nodes_arr = p + 1;
            p = skip_json_value(base, p, end);
        } else if (slice_eq(base, key, "edges") && p < end && *p == '[') {
            sec->edges_arr = p + 1;
            p = skip_json_value(base, p, end);
        } else if (slice_eq(base, key, "strings") && p < end && *p == '[') {
            sec->strings_arr = p + 1;
            p = skip_json_value(base, p, end);
        } else {
            p = skip_json_value(base, p, end);
        }
    }

    return sec->has_counts && sec->nodes_arr && sec->edges_arr && sec->strings_arr;
}

static uint32_t count_and_parse_strings(const char *base, const char *arr_start, const char *end,
                                        slab_arena_t *arena, str_slice_t **out_table) {
    /* Pass 1: exact count of string entries in "strings":[...] */
    const char *p = arr_start;
    uint32_t count = 0U;
    while (p && p < end) {
        p = skip_ws(p, end);
        if (p >= end || *p == ']') break;
        if (*p == ',') { p++; continue; }
        if (*p == '"') {
            p = scan_json_string(base, p, end, NULL);
            if (!p) break;
            count++;
        } else {
            p = skip_json_value(base, p, end);
        }
    }

    str_slice_t *tbl = (str_slice_t *)arena_alloc(arena, (size_t)(count > 0U ? count : 1U) * sizeof(str_slice_t), 64U);
    p = arr_start;
    uint32_t idx = 0U;
    while (p && p < end && idx < count) {
        p = skip_ws(p, end);
        if (p >= end || *p == ']') break;
        if (*p == ',') { p++; continue; }
        if (*p == '"') {
            p = scan_json_string(base, p, end, &tbl[idx++]);
        } else {
            p = skip_json_value(base, p, end);
        }
    }
    *out_table = tbl;
    return idx;
}

static bool is_non_retaining_edge_type(const char *base, const v8_meta_t *meta, uint8_t et) {
    if (et >= (uint8_t)meta->edge_type_count) return false;
    str_slice_t nm = meta->edge_type_names[et];
    /* Both V8 "weak" (WeakMap/WeakRef) and DevTools "shortcut" ($0..$4 console refs)
     * must be excluded when reconstructing true GC-retaining paths. */
    return slice_eq(base, nm, "weak") || slice_eq(base, nm, "shortcut");
}

static int run_csr_retainer_autopsy(const char *base, size_t len, const char *target_filter) {
    uint64_t t0 = ns_now();
    const char *end = base + len;

    v8_sections_t sec;
    v8_meta_t meta;
    if (!locate_heapsnapshot_sections(base, len, &sec, &meta)) {
        fprintf(stderr, "v8_slab_autopsy: malformed V8 .heapsnapshot top-level JSON structure.\n");
        return 1;
    }

    uint32_t N = (uint32_t)sec.node_count;
    uint32_t E = (uint32_t)sec.edge_count;
    if (N == 0U) {
        fprintf(stderr, "v8_slab_autopsy: empty snapshot (node_count == 0).\n");
        return 1;
    }

    size_t reserve = (size_t)N * sizeof(v8_node_t)
                   + (size_t)(N + 1U) * sizeof(uint32_t)
                   + (size_t)(E > 0U ? E : 1U) * (sizeof(uint32_t) * 2U + sizeof(uint8_t))
                   + (size_t)N * (sizeof(int32_t) + sizeof(uint32_t) * 2U)
                   + (len / 2U) + (64ULL * 1024ULL * 1024ULL);

    slab_arena_t arena = arena_create(reserve);

    v8_node_t *nodes     = (v8_node_t *)arena_alloc(&arena, (size_t)N * sizeof(v8_node_t), 64U);
    uint32_t  *row_ptr   = (uint32_t *)arena_alloc(&arena, (size_t)(N + 1U) * sizeof(uint32_t), 64U);
    uint32_t  *col_idx   = (uint32_t *)arena_alloc(&arena, (size_t)(E > 0U ? E : 1U) * sizeof(uint32_t), 64U);
    uint32_t  *edge_name = (uint32_t *)arena_alloc(&arena, (size_t)(E > 0U ? E : 1U) * sizeof(uint32_t), 64U);
    uint8_t   *edge_type = (uint8_t *)arena_alloc(&arena, (size_t)(E > 0U ? E : 1U) * sizeof(uint8_t), 64U);

    /* Stream flat integer `nodes` array */
    const char *cursor = sec.nodes_arr;
    uint32_t edge_offset = 0U;
    int64_t nf[16] = {0};
    for (uint32_t i = 0U; i < N; i++) {
        for (int f = 0; f < meta.node_stride; f++) {
            if (!parse_next_i64(&cursor, end, &nf[f])) {
                fprintf(stderr, "Truncated nodes array at ordinal %u\n", i);
                arena_destroy(&arena);
                return 1;
            }
        }
        nodes[i].type      = (uint32_t)nf[meta.idx_type];
        nodes[i].name_idx  = (uint32_t)nf[meta.idx_name];
        nodes[i].id        = (uint64_t)nf[meta.idx_id];
        nodes[i].self_size = (uint64_t)nf[meta.idx_self_size];
        nodes[i].edge_deg  = (uint32_t)nf[meta.idx_edge_count];
        nodes[i].detached  = (meta.idx_detached >= 0 && nf[meta.idx_detached] > 0) ? 1U : 0U;
        row_ptr[i]         = edge_offset;
        edge_offset       += nodes[i].edge_deg;
    }
    row_ptr[N] = edge_offset;

    /* Stream flat integer `edges` array.
     * In V8 .heapsnapshot format, `to_node` is strictly `dst_ordinal * meta.node_stride`. */
    cursor = sec.edges_arr;
    uint32_t actual_edges = (edge_offset < E) ? edge_offset : E;
    int64_t ef[8] = {0};
    const uint64_t stride_u64 = (uint64_t)meta.node_stride;

    for (uint32_t e = 0U; e < actual_edges; e++) {
        for (int f = 0; f < meta.edge_stride; f++) {
            if (!parse_next_i64(&cursor, end, &ef[f])) {
                fprintf(stderr, "Truncated edges array at edge %u\n", e);
                arena_destroy(&arena);
                return 1;
            }
        }
        edge_type[e] = (uint8_t)ef[meta.eidx_type];
        edge_name[e] = (uint32_t)ef[meta.eidx_name_or_idx];
        uint64_t raw_to = (uint64_t)ef[meta.eidx_to_node];
        if ((raw_to % stride_u64) != 0ULL || (raw_to / stride_u64) >= (uint64_t)N) {
            fprintf(stderr, "Invalid V8 to_node offset %llu (stride=%llu, N=%u) at edge %u\n",
                    (unsigned long long)raw_to, (unsigned long long)stride_u64, N, e);
            arena_destroy(&arena);
            return 1;
        }
        col_idx[e] = (uint32_t)(raw_to / stride_u64);
    }

    /* Stream `strings` table directly into zero-copy mmap slices */
    str_slice_t *strings = NULL;
    uint32_t str_count = count_and_parse_strings(base, sec.strings_arr, end, &arena, &strings);

    uint32_t gc_root = 0U;
    for (uint32_t i = 0U; i < N; i++) {
        if (nodes[i].name_idx < str_count && slice_eq(base, strings[nodes[i].name_idx], "(GC roots)")) {
            gc_root = i;
            break;
        }
    }

    /* O(V + E) CSR BFS from `(GC roots)` skipping weak & shortcut edges */
    int32_t  *parent_node = (int32_t *)arena_alloc(&arena, (size_t)N * sizeof(int32_t), 64U);
    uint32_t *parent_edge = (uint32_t *)arena_alloc(&arena, (size_t)N * sizeof(uint32_t), 64U);
    uint32_t *bfs_queue   = (uint32_t *)arena_alloc(&arena, (size_t)N * sizeof(uint32_t), 64U);

    for (uint32_t i = 0U; i < N; i++) parent_node[i] = -1;
    uint32_t q_head = 0U, q_tail = 0U;

    parent_node[gc_root] = (int32_t)gc_root;
    bfs_queue[q_tail++]  = gc_root;

    while (q_head < q_tail) {
        uint32_t u = bfs_queue[q_head++];
        uint32_t e_begin = row_ptr[u];
        uint32_t e_end   = row_ptr[u + 1U];
        if (e_end > actual_edges) e_end = actual_edges;

        for (uint32_t e = e_begin; e < e_end; e++) {
            uint8_t et = edge_type[e];
            if (is_non_retaining_edge_type(base, &meta, et)) {
                continue;
            }
            uint32_t v = col_idx[e];
            if (v < N && parent_node[v] == -1) {
                parent_node[v] = (int32_t)u;
                parent_edge[v] = e;
                bfs_queue[q_tail++] = v;
            }
        }
    }

    uint64_t dt_ns = ns_now() - t0;
    printf("CSR GRAPH : nodes=%u | edges=%u | strings=%u | strong_reachable=%u | arena=%.2f MiB | %.4f s\n",
           N, actual_edges, str_count, q_tail,
           (double)arena.used / (1024.0 * 1024.0), (double)dt_ns / 1e9);

    uint32_t top_ids[10] = {0};
    int top_n = 0;
    for (uint32_t i = 0U; i < N; i++) {
        if (i == gc_root || parent_node[i] < 0) continue;
        str_slice_t nm = (nodes[i].name_idx < str_count) ? strings[nodes[i].name_idx] : (str_slice_t){0, 0};
        bool match = false;
        if (target_filter && target_filter[0] != '\0') {
            match = slice_contains(base, nm, target_filter);
        } else {
            match = (nodes[i].detached > 0U) ||
                    slice_contains(base, nm, "Detached") ||
                    slice_contains(base, nm, "Generator") ||
                    slice_contains(base, nm, "Context") ||
                    (nodes[i].self_size > 0ULL);
        }
        if (!match) continue;

        if (top_n < 10) {
            top_ids[top_n++] = i;
        } else {
            int min_k = 0;
            for (int k = 1; k < 10; k++) {
                if (nodes[top_ids[k]].self_size < nodes[top_ids[min_k]].self_size) min_k = k;
            }
            if (nodes[i].self_size > nodes[top_ids[min_k]].self_size) top_ids[min_k] = i;
        }
    }

    for (int a = 0; a < top_n; a++) {
        for (int b = a + 1; b < top_n; b++) {
            if (nodes[top_ids[b]].self_size > nodes[top_ids[a]].self_size) {
                uint32_t tmp = top_ids[a]; top_ids[a] = top_ids[b]; top_ids[b] = tmp;
            }
        }
    }

    if (top_n == 0) {
        printf("RETAINERS : Zero strongly reachable nodes matched filter \"%s\"\n",
               target_filter ? target_filter : "*");
    }

    uint32_t chain_nodes[64];
    uint32_t chain_edges[64];

    for (int k = 0; k < top_n; k++) {
        uint32_t cur = top_ids[k];
        int depth = 0;
        while (depth < 63 && parent_node[cur] != (int32_t)cur && parent_node[cur] >= 0) {
            chain_nodes[depth] = cur;
            chain_edges[depth] = parent_edge[cur];
            cur = (uint32_t)parent_node[cur];
            depth++;
        }
        str_slice_t root_nm = (nodes[cur].name_idx < str_count) ? strings[nodes[cur].name_idx] : (str_slice_t){0, 0};
        printf("\n[PATH #%d | target_self=%llu B | hops=%d]\n  ",
               k + 1, (unsigned long long)nodes[top_ids[k]].self_size, depth);
        print_unescaped_slice(stdout, base, root_nm, 96U);
        printf(" @%llu", (unsigned long long)nodes[cur].id);

        for (int d = depth - 1; d >= 0; d--) {
            uint32_t v  = chain_nodes[d];
            uint32_t ed = chain_edges[d];
            uint8_t  et = edge_type[ed];
            uint32_t en = edge_name[ed];

            str_slice_t et_nm = (et < (uint8_t)meta.edge_type_count) ? meta.edge_type_names[et] : (str_slice_t){0, 0};
            bool numeric_edge = (et < (uint8_t)meta.edge_type_count) &&
                                (slice_eq(base, et_nm, "element") || slice_eq(base, et_nm, "hidden"));

            printf("\n   +--[");
            if (et_nm.len) {
                print_unescaped_slice(stdout, base, et_nm, 32U);
                fputc(':', stdout);
            }
            if (!numeric_edge && en < str_count) {
                print_unescaped_slice(stdout, base, strings[en], 64U);
            } else {
                printf("%u", en);
            }

            str_slice_t v_type = (nodes[v].type < (uint32_t)meta.node_type_count)
                                     ? meta.node_type_names[nodes[v].type] : (str_slice_t){0, 0};
            str_slice_t v_nm   = (nodes[v].name_idx < str_count) ? strings[nodes[v].name_idx] : (str_slice_t){0, 0};
            printf("]--> (");
            print_unescaped_slice(stdout, base, v_type, 32U);
            printf(") ");
            print_unescaped_slice(stdout, base, v_nm, 96U);
            printf(" @%llu [%llu B]%s",
                   (unsigned long long)nodes[v].id,
                   (unsigned long long)nodes[v].self_size,
                   nodes[v].detached ? " [DETACHED]" : "");
        }
        fputc('\n', stdout);
    }

    arena_destroy(&arena);
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "Usage: %s --retainers <file.heapsnapshot> [target_substring]\n", argv[0]);
        return 1;
    }

    const char *path = (strcmp(argv[1], "--retainers") == 0) ? (argc >= 3 ? argv[2] : NULL) : argv[1];
    const char *flt  = (strcmp(argv[1], "--retainers") == 0) ? (argc >= 4 ? argv[3] : NULL) : (argc >= 3 ? argv[2] : NULL);
    if (!path) return 1;

    int fd = open(path, O_RDONLY);
    if (fd < 0) { perror("open"); return 1; }
    struct stat st;
    if (fstat(fd, &st) < 0 || st.st_size <= 0) { close(fd); return 1; }

    size_t len = (size_t)st.st_size;
    const char *base = (const char *)mmap(NULL, len, PROT_READ, MAP_PRIVATE, fd, 0);
    if (base == MAP_FAILED) { perror("mmap"); close(fd); return 1; }

    int rc = run_csr_retainer_autopsy(base, len, flt);
    munmap((void *)base, len);
    close(fd);
    return rc;
}
