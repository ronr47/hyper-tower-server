/* host_test.c — hosted unit tests for storage_and_elf.c and ipc_cap.c.
 * Built with ASan + UBSan by tests/run_host_tests.sh. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../ipc_cap.h"
#include "../storage_and_elf.h"

static int g_fail;
static int g_pass;

#define CHECK(cond)                                                            \
    do {                                                                       \
        if (cond) {                                                            \
            g_pass++;                                                          \
        } else {                                                               \
            g_fail++;                                                          \
            fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond);    \
        }                                                                      \
    } while (0)

/* ---------------- CRC32 / GPT ---------------- */
static void put32(uint8_t *p, uint32_t v) { memcpy(p, &v, 4); }
static void put64(uint8_t *p, uint64_t v) { memcpy(p, &v, 8); }

static void build_gpt(uint8_t *sec, uint32_t header_size, uint32_t entry_size) {
    memset(sec, 0, 512);
    memcpy(sec, "EFI PART", 8);
    put32(sec + 8, 0x00010000u);
    put32(sec + 12, header_size);
    put64(sec + 24, 1);          /* my_lba */
    put64(sec + 32, 2047);       /* alternate */
    put64(sec + 40, 34);         /* first usable */
    put64(sec + 48, 2014);       /* last usable */
    put64(sec + 72, 2);          /* entries lba */
    put32(sec + 80, 128);        /* entry count */
    put32(sec + 84, entry_size);
    for (uint32_t i = 92; i < header_size; i++) {
        sec[i] = (uint8_t)(i * 7u); /* non-zero bytes beyond 92 must be covered by CRC */
    }
    uint32_t crc = crc32_ieee(sec, header_size); /* crc field is zero here */
    put32(sec + 16, crc);
}

static void test_gpt(void) {
    static const uint8_t vec[] = "123456789";
    CHECK(crc32_ieee(vec, 9) == 0xCBF43926u);

    uint8_t sec[512];
    build_gpt(sec, 92, 128);
    CHECK(validate_gpt_header(sec, sizeof(sec)) == STATUS_OK);

    build_gpt(sec, 128, 128); /* header_size > sizeof(GptHeader): old code read past its stack copy */
    CHECK(validate_gpt_header(sec, sizeof(sec)) == STATUS_OK);
    sec[100] ^= 1u;           /* byte beyond 92 is CRC-protected */
    CHECK(validate_gpt_header(sec, sizeof(sec)) == STATUS_ERR_CORRUPT);

    build_gpt(sec, 128, 128);
    CHECK(validate_gpt_header(sec, 100) == STATUS_ERR_CORRUPT); /* header_size > buffer */

    build_gpt(sec, 92, 100);
    CHECK(validate_gpt_header(sec, sizeof(sec)) == STATUS_ERR_CORRUPT); /* bad entry size */

    build_gpt(sec, 92, 128);
    sec[0] = 'X';
    CHECK(validate_gpt_header(sec, sizeof(sec)) == STATUS_ERR_CORRUPT);
    CHECK(validate_gpt_header(NULL, 512) == STATUS_ERR_ARG);
    CHECK(validate_gpt_header(sec, 50) == STATUS_ERR_ARG);
}

/* ---------------- NVMe ---------------- */
static void test_nvme(void) {
    NvmeSqe sqe;
    uint64_t *list = aligned_alloc(4096, 4096);
    const uint64_t buf = 0x200000;
    const uint64_t list_phys = 0x300000;

    CHECK(nvme_build_io_sqe(&sqe, 1, 1, false, buf, NULL, 0, 4096, 10, 9) == STATUS_OK);
    CHECK(sqe.opc == NVME_OPC_READ && sqe.prp1 == buf && sqe.prp2 == 0 && sqe.nlb == 7 && sqe.slba == 10);

    CHECK(nvme_build_io_sqe(&sqe, 2, 1, true, buf, NULL, 0, 8192, 0, 12) == STATUS_OK);
    CHECK(sqe.opc == NVME_OPC_WRITE && sqe.prp2 == buf + 4096 && sqe.nlb == 1);

    CHECK(nvme_build_io_sqe(&sqe, 3, 1, false, buf, list, list_phys, 3 * 4096, 0, 12) == STATUS_OK);
    CHECK(sqe.prp2 == list_phys && list[0] == buf + 4096 && list[1] == buf + 8192);

    CHECK(nvme_build_io_sqe(&sqe, 4, 1, false, buf, list, list_phys, 513u * 4096u, 0, 12) == STATUS_OK);
    CHECK(list[511] == buf + 512u * 4096u);
    CHECK(nvme_build_io_sqe(&sqe, 5, 1, false, buf, list, list_phys, 514u * 4096u, 0, 12) == STATUS_ERR_OVERFLOW);

    CHECK(nvme_build_io_sqe(&sqe, 6, 1, false, buf, NULL, 0, 3 * 4096, 0, 12) == STATUS_ERR_ARG);
    CHECK(nvme_build_io_sqe(&sqe, 7, 1, false, buf, list, list_phys + 8, 3 * 4096, 0, 12) == STATUS_ERR_ALIGN);
    CHECK(nvme_build_io_sqe(&sqe, 8, 1, false, buf + 512, NULL, 0, 4096, 0, 9) == STATUS_ERR_ALIGN);
    CHECK(nvme_build_io_sqe(&sqe, 9, 1, false, buf, NULL, 0, 700, 0, 9) == STATUS_ERR_ALIGN);
    CHECK(nvme_build_io_sqe(&sqe, 10, 1, false, buf, NULL, 0, 4096, 0, 8) == STATUS_ERR_ARG);
    CHECK(nvme_build_io_sqe(&sqe, 11, 1, false, buf, NULL, 0, 4096, 0, 64) == STATUS_ERR_ARG);
    CHECK(nvme_build_io_sqe(&sqe, 12, 1, false, buf, NULL, 0, 4096, UINT64_MAX, 9) == STATUS_ERR_OVERFLOW);
    free(list);
}

/* ---------------- Arena / dot product ---------------- */
static void test_arena_and_dot(void) {
    arena_reset();
    void *a = arena_alloc_aligned(100, 8);
    void *b = arena_alloc_aligned(10, 256);
    CHECK(a && b && ((uintptr_t)a % 64) == 0 && ((uintptr_t)b % 256) == 0);
    size_t m = arena_mark();
    CHECK(arena_alloc_aligned(1000, 64) != NULL);
    arena_release(m);
    CHECK(arena_used() == m);
    CHECK(arena_alloc_aligned(64u * 1024u, 64) == NULL);
    CHECK(arena_alloc_aligned(16, 3) == NULL);
    arena_reset();

    int32_t va[3] = { 1 << 16, 2 << 16, -(3 << 16) };
    int32_t vb[3] = { 4 << 16, 5 << 16, 6 << 16 };
    int64_t out = 0;
    CHECK(deterministic_dot_q16_16(va, vb, 3, 0, &out) == STATUS_OK && out == -(4LL << 16));

    size_t n = 200000;
    int32_t *big = malloc(n * sizeof(int32_t));
    for (size_t i = 0; i < n; i++) {
        big[i] = INT32_MAX;
    }
    CHECK(deterministic_dot_q16_16(big, big, n, 0, &out) == STATUS_ERR_OVERFLOW);
    free(big);

    Xoshiro256State s1 = { { 1, 2, 3, 4 } };
    Xoshiro256State s2 = { { 1, 2, 3, 4 } };
    for (int i = 0; i < 100; i++) {
        CHECK(xoshiro256_next(&s1) == xoshiro256_next(&s2));
    }
    CHECK(sse_selftest());
}

/* ---------------- ELF loader ---------------- */
#define MAX_MAPS 64
static struct { uint64_t va, pa, flags; } g_maps[MAX_MAPS];
static int g_map_count;
static int g_unmap_count;
static int g_fail_map_at = -1;

static StatusCode mock_map(uint64_t va, uint64_t pa, uint64_t flags) {
    if (g_map_count == g_fail_map_at) {
        return STATUS_ERR_HW_FAULT;
    }
    if (g_map_count < MAX_MAPS) {
        g_maps[g_map_count].va = va;
        g_maps[g_map_count].pa = pa;
        g_maps[g_map_count].flags = flags;
    }
    g_map_count++;
    return STATUS_OK;
}

static void mock_unmap(uint64_t va) {
    (void)va;
    g_unmap_count++;
}

static void reset_mocks(void) {
    g_map_count = 0;
    g_unmap_count = 0;
    g_fail_map_at = -1;
}

#define IMG_SIZE 0x3000
#define SEG_TEXT_VA 0x400000ULL
#define SEG_DATA_VA 0x401000ULL

static void build_elf(uint8_t *img) {
    memset(img, 0, IMG_SIZE);
    Elf64_Ehdr eh = { 0 };
    eh.e_ident[0] = 0x7F; eh.e_ident[1] = 'E'; eh.e_ident[2] = 'L'; eh.e_ident[3] = 'F';
    eh.e_ident[4] = 2; eh.e_ident[5] = 1; eh.e_ident[6] = 1;
    eh.e_type = 2; eh.e_machine = 62; eh.e_version = 1;
    eh.e_entry = SEG_TEXT_VA + 4;
    eh.e_phoff = sizeof(Elf64_Ehdr);
    eh.e_ehsize = sizeof(Elf64_Ehdr);
    eh.e_phentsize = sizeof(Elf64_Phdr);
    eh.e_phnum = 2;
    memcpy(img, &eh, sizeof(eh));

    Elf64_Phdr ph[2] = { 0 };
    ph[0].p_type = PT_LOAD_TYPE; ph[0].p_flags = PF_R_FLAG | PF_X_FLAG;
    ph[0].p_offset = 0x1000; ph[0].p_vaddr = SEG_TEXT_VA; ph[0].p_filesz = 0x20; ph[0].p_memsz = 0x20;
    ph[1].p_type = PT_LOAD_TYPE; ph[1].p_flags = PF_R_FLAG | PF_W_FLAG;
    ph[1].p_offset = 0x2000; ph[1].p_vaddr = SEG_DATA_VA; ph[1].p_filesz = 0x10; ph[1].p_memsz = 0x2000;
    memcpy(img + eh.e_phoff, ph, sizeof(ph));

    for (int i = 0; i < 0x20; i++) img[0x1000 + i] = (uint8_t)(0xC0 + i);
    for (int i = 0; i < 0x10; i++) img[0x2000 + i] = (uint8_t)(0x10 + i);
}

static Elf64_Phdr *phdr(uint8_t *img, int i) {
    return (Elf64_Phdr *)(img + sizeof(Elf64_Ehdr) + (size_t)i * sizeof(Elf64_Phdr));
}

static void test_elf(void) {
    uint8_t *img = malloc(IMG_SIZE);
    uint8_t *dest = aligned_alloc(4096, 0x3000);
    /* va < hhdm, so pa = va and the copy lands at hhdm + va == dest */
    uint64_t hhdm = (uint64_t)(uintptr_t)dest - SEG_TEXT_VA;
    uint64_t entry = 0;

    build_elf(img);
    memset(dest, 0xAA, 0x3000);
    reset_mocks();
    size_t used_before = arena_used();
    CHECK(load_elf64_segments(img, IMG_SIZE, hhdm, mock_map, mock_unmap, &entry) == STATUS_OK);
    CHECK(entry == SEG_TEXT_VA + 4);
    CHECK(g_map_count == 3 && g_unmap_count == 0);
    CHECK(g_maps[0].va == SEG_TEXT_VA && g_maps[0].pa == SEG_TEXT_VA &&
          g_maps[0].flags == ELF_MAP_PRESENT);                                /* R-X */
    CHECK(g_maps[1].flags == (ELF_MAP_PRESENT | ELF_MAP_WRITE | ELF_MAP_NX));  /* RW- */
    CHECK(g_maps[2].va == SEG_DATA_VA + 0x1000);
    CHECK(dest[0] == 0xC0 && dest[0x1F] == 0xDF);
    CHECK(dest[0x1000] == 0x10 && dest[0x100F] == 0x1F);
    CHECK(dest[0x1010] == 0 && dest[0x2FFF] == 0);                            /* .bss zeroed */
    CHECK(arena_used() == used_before);                                       /* no arena leak */

    int ok = 1;
    for (int i = 0; i < 10; i++) {
        reset_mocks();
        ok &= load_elf64_segments(img, IMG_SIZE, hhdm, mock_map, mock_unmap, &entry) == STATUS_OK;
    }
    CHECK(ok); /* the original leaked 32 KiB of arena per call and failed on call 3 */

    /* W+X segment rejected, earlier mappings rolled back */
    build_elf(img);
    phdr(img, 1)->p_flags = PF_R_FLAG | PF_W_FLAG | PF_X_FLAG;
    reset_mocks();
    CHECK(load_elf64_segments(img, IMG_SIZE, hhdm, mock_map, mock_unmap, &entry) == STATUS_ERR_CORRUPT);
    CHECK(g_map_count == 1 && g_unmap_count == 1);

    /* map failure mid-load: ERR_MAP and full rollback */
    build_elf(img);
    reset_mocks();
    g_fail_map_at = 2;
    CHECK(load_elf64_segments(img, IMG_SIZE, hhdm, mock_map, mock_unmap, &entry) == STATUS_ERR_MAP);
    CHECK(g_unmap_count == 2);

    /* segments sharing a page rejected */
    build_elf(img);
    phdr(img, 1)->p_vaddr = SEG_TEXT_VA + 0x800;
    reset_mocks();
    CHECK(load_elf64_segments(img, IMG_SIZE, hhdm, mock_map, mock_unmap, &entry) == STATUS_ERR_CORRUPT);
    CHECK(g_unmap_count == g_map_count);

    /* wrong machine, wrong type, truncated program headers, filesz > memsz */
    build_elf(img);
    ((Elf64_Ehdr *)img)->e_machine = 3;
    CHECK(load_elf64_segments(img, IMG_SIZE, hhdm, mock_map, mock_unmap, &entry) == STATUS_ERR_CORRUPT);
    build_elf(img);
    ((Elf64_Ehdr *)img)->e_type = 3;
    CHECK(load_elf64_segments(img, IMG_SIZE, hhdm, mock_map, mock_unmap, &entry) == STATUS_ERR_CORRUPT);
    build_elf(img);
    CHECK(load_elf64_segments(img, sizeof(Elf64_Ehdr) + 60, hhdm, mock_map, mock_unmap, &entry) == STATUS_ERR_CORRUPT);
    build_elf(img);
    phdr(img, 0)->p_filesz = 0x40;
    reset_mocks();
    CHECK(load_elf64_segments(img, IMG_SIZE, hhdm, mock_map, mock_unmap, &entry) == STATUS_ERR_CORRUPT);

    /* entry point outside every executable segment */
    build_elf(img);
    ((Elf64_Ehdr *)img)->e_entry = SEG_DATA_VA;
    reset_mocks();
    CHECK(load_elf64_segments(img, IMG_SIZE, hhdm, mock_map, mock_unmap, &entry) == STATUS_ERR_CORRUPT);
    CHECK(g_unmap_count == g_map_count);

    /* segment file range beyond the image */
    build_elf(img);
    phdr(img, 1)->p_offset = IMG_SIZE - 4;
    reset_mocks();
    CHECK(load_elf64_segments(img, IMG_SIZE, hhdm, mock_map, mock_unmap, &entry) == STATUS_ERR_CORRUPT);

    free(img);
    free(dest);
}

/* ---------------- Capabilities / IPC ---------------- */
static void test_caps(void) {
    static CapTable t;
    static CapTable child;
    CHECK(cap_init_table(&t) == IPC_OK && cap_init_table(&child) == IPC_OK);

    CHECK(cap_install_root(&t, 0, CAP_TYPE_MEMORY, 0x100000, 16,
                           CAP_RIGHT_READ | CAP_RIGHT_WRITE | CAP_RIGHT_DMA | CAP_RIGHT_GRANT, COH_UC, 1) == IPC_OK);
    CHECK(cap_install_root(&t, 0, CAP_TYPE_MEMORY, 0, 1, CAP_RIGHT_READ, COH_WB, 1) == IPC_ERR_BUSY);
    CHECK(cap_install_root(&t, 1, CAP_TYPE_MEMORY, 0, 1, CAP_RIGHT_WRITE | CAP_RIGHT_EXEC, COH_WB, 1) == IPC_ERR_WX);
    CHECK(cap_install_root(&t, 1, CAP_TYPE_MEMORY, 0, 1, CAP_RIGHT_DMA, COH_WB, 1) == IPC_ERR_COH);
    CHECK(cap_install_root(&t, 1, CAP_TYPE_MEMORY, 0, 1, 1u << 9, COH_WB, 1) == IPC_ERR_ARG);
    CHECK(cap_install_root(&t, 2, CAP_TYPE_MEMORY, 0x900000, 4,
                           CAP_RIGHT_READ | CAP_RIGHT_EXEC | CAP_RIGHT_GRANT, COH_WB, 2) == IPC_OK);

    /* attenuation */
    CHECK(cap_delegate(&t, 0, &child, 0, CAP_RIGHT_READ | CAP_RIGHT_DMA, COH_UC, 10) == IPC_OK);
    CHECK(child.slots[0].rights == (CAP_RIGHT_READ | CAP_RIGHT_DMA) && child.slots[0].badge == 10);
    CHECK(cap_delegate(&t, 0, &child, 1, CAP_RIGHT_EXEC, COH_UC, 11) == IPC_ERR_PERM);        /* escalation */
    CHECK(cap_delegate(&t, 0, &child, 1, CAP_RIGHT_READ, COH_WB, 11) == IPC_ERR_COH);         /* UC -> WB up */
    CHECK(cap_delegate(&t, 0, &child, 0, CAP_RIGHT_READ, COH_UC, 12) == IPC_ERR_BUSY);        /* no clobber */
    CHECK(cap_delegate(&child, 0, &child, 1, CAP_RIGHT_READ, COH_UC, 13) == IPC_ERR_PERM);    /* no GRANT */
    CHECK(cap_delegate(&t, 0, &t, 0, CAP_RIGHT_READ, COH_UC, 14) == IPC_ERR_ARG);             /* self */
    CHECK(cap_delegate(&t, 2, &child, 2, CAP_RIGHT_READ, COH_WT, 15) == IPC_OK);              /* WB -> WT */
    CHECK(cap_delegate(&child, 2, &child, 3, CAP_RIGHT_READ, COH_WC, 16) == IPC_ERR_PERM);    /* no GRANT anyway */
    CHECK(cap_delegate(&t, 2, &child, 3, CAP_RIGHT_READ, (CoherencyGrade)9, 17) == IPC_ERR_ARG);

    /* M3 lattice: atoms are incomparable, UC <= all, all <= WB */
    CHECK(coh_leq(COH_UC, COH_WT) && coh_leq(COH_WT, COH_WB) && coh_leq(COH_WC, COH_WC));
    CHECK(!coh_leq(COH_WC, COH_WT) && !coh_leq(COH_WT, COH_WP) && !coh_leq(COH_WB, COH_WT));
    CHECK(!coh_leq(COH_UC, 7));

    /* exhaustive: no delegation ever widens rights or raises coherency */
    int violations = 0;
    for (uint32_t r = 0; r <= CAP_RIGHTS_ALL; r++) {
        for (unsigned c = 0; c <= COH_WB; c++) {
            static CapTable scratch;
            cap_init_table(&scratch);
            int rc = cap_delegate(&t, 2, &scratch, 0, r, (CoherencyGrade)c, 99);
            if (rc == IPC_OK) {
                const CapSlot *s = &scratch.slots[0];
                if ((s->rights & ~t.slots[2].rights) != 0 || !coh_leq(s->coherency, t.slots[2].coherency) ||
                    ((s->rights & CAP_RIGHT_WRITE) && (s->rights & CAP_RIGHT_EXEC))) {
                    violations++;
                }
            }
        }
    }
    CHECK(violations == 0);

    /* revoke */
    uint8_t gen = child.slots[0].generation;
    CHECK(cap_revoke(&child, 0) == IPC_OK);
    CHECK(child.slots[0].type == CAP_TYPE_FREE && child.slots[0].rights == 0 &&
          child.slots[0].generation == (uint8_t)(gen + 1u));
    CHECK(cap_delegate(&t, 0, &child, 0, CAP_RIGHT_READ, COH_UC, 18) == IPC_OK); /* slot reusable */
}

static void test_ipc(void) {
    static CapTable t;
    static IpcRing ring;
    cap_init_table(&t);
    ipc_ring_init(&ring, 42);
    CHECK(cap_install_root(&t, 0, CAP_TYPE_IPC_EP, 42, IPC_RING_SLOTS,
                           CAP_RIGHT_IPC_TX | CAP_RIGHT_IPC_RX | CAP_RIGHT_GRANT, COH_WB, 0x77) == IPC_OK);
    CHECK(cap_install_root(&t, 1, CAP_TYPE_IPC_EP, 43, IPC_RING_SLOTS,
                           CAP_RIGHT_IPC_TX | CAP_RIGHT_IPC_RX, COH_WB, 0x88) == IPC_OK);
    CHECK(cap_install_root(&t, 2, CAP_TYPE_MEMORY, 42, 1, CAP_RIGHT_READ, COH_WB, 0x99) == IPC_OK);

    IpcMsg m = { .opcode = 1, .badge = 0xDEAD };
    IpcMsg out;
    CHECK(ipc_recv(&ring, &t, 0, &out) == IPC_ERR_EMPTY);
    CHECK(ipc_send(&ring, &t, 1, &m) == IPC_ERR_PERM);   /* cap for another endpoint */
    CHECK(ipc_send(&ring, &t, 2, &m) == IPC_ERR_PERM);   /* not an endpoint cap */

    /* fill, overflow, drain in order, sender badge stamped */
    for (uint32_t i = 0; i < IPC_RING_SLOTS; i++) {
        m.arg0 = i;
        CHECK(ipc_send(&ring, &t, 0, &m) == IPC_OK);
    }
    CHECK(ipc_send(&ring, &t, 0, &m) == IPC_ERR_FULL);
    int ordered = 1;
    for (uint32_t i = 0; i < IPC_RING_SLOTS; i++) {
        ordered &= ipc_recv(&ring, &t, 0, &out) == IPC_OK && out.arg0 == i && out.badge == 0x77;
    }
    CHECK(ordered);

    /* index wrap-around at UINT32_MAX */
    ring.head = ring.tail = UINT32_MAX - 3u;
    int wrap_ok = 1;
    for (uint32_t i = 0; i < 10; i++) {
        m.arg0 = 1000 + i;
        wrap_ok &= ipc_send(&ring, &t, 0, &m) == IPC_OK;
    }
    for (uint32_t i = 0; i < 10; i++) {
        wrap_ok &= ipc_recv(&ring, &t, 0, &out) == IPC_OK && out.arg0 == 1000 + i;
    }
    CHECK(wrap_ok && ipc_recv(&ring, &t, 0, &out) == IPC_ERR_EMPTY);
    CHECK(ring.head == 6u && ring.tail == 6u);
}

int main(void) {
    test_gpt();
    test_nvme();
    test_arena_and_dot();
    test_elf();
    test_caps();
    test_ipc();
    printf("host tests: %d passed, %d failed\n", g_pass, g_fail);
    return g_fail == 0 ? 0 : 1;
}
