/* discovery_test.c — hosted tests for discovery.c (ACPI, PCI, GPT).
 * Built with ASan + UBSan by tests/run_host_tests.sh, which also passes the
 * path of a real GPT image made by sgdisk as argv[1]. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../discovery.h"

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

static void put16(uint8_t *p, uint16_t v) { memcpy(p, &v, 2); }
static void put32(uint8_t *p, uint32_t v) { memcpy(p, &v, 4); }
static void put64(uint8_t *p, uint64_t v) { memcpy(p, &v, 8); }
static uint32_t get32(const uint8_t *p) { uint32_t v; memcpy(&v, p, 4); return v; }

static void fix_sum(uint8_t *p, size_t len, size_t sum_off) {
    p[sum_off] = 0;
    uint8_t s = 0;
    for (size_t i = 0; i < len; i++) s = (uint8_t)(s + p[i]);
    p[sum_off] = (uint8_t)(0u - s);
}

/* ================= ACPI ================= */
/* Fake physical memory: 2 MiB starting at phys 0. */
#define PHYS_SIZE (2u * 1024u * 1024u)
static uint8_t *g_mem;

static void sdt_header(uint8_t *t, const char sig[4], uint32_t len) {
    memset(t, 0, 36);
    memcpy(t, sig, 4);
    put32(t + 4, len);
    t[8] = 1;
    memcpy(t + 10, "MAATT ", 6);
}

enum { RSDP_PA = 0xE0040, XSDT_PA = 0x100000, RSDT_PA = 0x100800, MADT_PA = 0x101000,
       HPET_PA = 0x102000, MCFG_PA = 0x103000 };

static void build_acpi(int revision) {
    memset(g_mem, 0, PHYS_SIZE);
    /* MADT: LAPIC 0xFEE00000, 2 enabled CPUs + 1 disabled, 1 IOAPIC, 1 override */
    uint8_t *m = g_mem + MADT_PA;
    uint32_t off = 44;
    uint8_t lapic_en[8] = { 0, 8, 0, 0, 1, 0, 0, 0 };
    uint8_t lapic_en2[8] = { 0, 8, 1, 1, 1, 0, 0, 0 };
    uint8_t lapic_off[8] = { 0, 8, 2, 2, 0, 0, 0, 0 };
    memcpy(m + off, lapic_en, 8); off += 8;
    memcpy(m + off, lapic_en2, 8); off += 8;
    memcpy(m + off, lapic_off, 8); off += 8;
    uint8_t io[12] = { 1, 12, 7, 0 };
    put32(io + 4, 0xFEC00000u);
    put32(io + 8, 0);
    memcpy(m + off, io, 12); off += 12;
    uint8_t iso[10] = { 2, 10, 0, 0 };
    memcpy(m + off, iso, 10); off += 10;
    sdt_header(m, "APIC", off);
    put32(m + 36, 0xFEE00000u);
    put32(m + 40, 1);
    fix_sum(m, off, 9);

    /* HPET: GAS system memory, base 0xFED00000 */
    uint8_t *h = g_mem + HPET_PA;
    sdt_header(h, "HPET", 56);
    put32(h + 36, 0x8086A201u);
    h[40] = 0;
    put64(h + 44, 0xFED00000u);
    fix_sum(h, 56, 9);

    /* MCFG: one ECAM window */
    uint8_t *c = g_mem + MCFG_PA;
    sdt_header(c, "MCFG", 60);
    put64(c + 44, 0xB0000000u);
    put16(c + 52, 0);
    c[54] = 0;
    c[55] = 0xFF;
    fix_sum(c, 60, 9);

    /* XSDT and RSDT both list the three tables */
    uint8_t *x = g_mem + XSDT_PA;
    sdt_header(x, "XSDT", 36 + 3 * 8);
    put64(x + 36, MADT_PA); put64(x + 44, HPET_PA); put64(x + 52, MCFG_PA);
    fix_sum(x, 60, 9);
    uint8_t *r = g_mem + RSDT_PA;
    sdt_header(r, "RSDT", 36 + 3 * 4);
    put32(r + 36, MADT_PA); put32(r + 40, HPET_PA); put32(r + 44, MCFG_PA);
    fix_sum(r, 48, 9);

    uint8_t *p = g_mem + RSDP_PA;
    memcpy(p, "RSD PTR ", 8);
    memcpy(p + 9, "MAATT ", 6);
    p[15] = (uint8_t)revision;
    put32(p + 16, RSDT_PA);
    if (revision >= 2) {
        put32(p + 20, 36);
        put64(p + 24, XSDT_PA);
    }
    fix_sum(p, 20, 8);
    if (revision >= 2) fix_sum(p, 36, 32);
}

static void test_acpi(void) {
    g_mem = calloc(1, PHYS_SIZE);
    DiscPhysView v = { g_mem, 0, PHYS_SIZE };
    DiscAcpiInfo a;

    /* disc_phys window arithmetic */
    CHECK(disc_phys(&v, 0, PHYS_SIZE) == g_mem);
    CHECK(disc_phys(&v, PHYS_SIZE, 1) == NULL);
    CHECK(disc_phys(&v, PHYS_SIZE - 4, 8) == NULL);
    CHECK(disc_phys(&v, UINT64_MAX - 2, 8) == NULL);
    DiscPhysView hi = { g_mem, 0x1000, PHYS_SIZE };
    CHECK(disc_phys(&hi, 0x800, 4) == NULL);

    /* ACPI 2.0: XSDT path, every table decoded */
    build_acpi(2);
    CHECK(disc_rsdp_scan_bios(&v) == RSDP_PA);
    CHECK(disc_acpi_parse(&v, RSDP_PA, &a) == STATUS_OK);
    CHECK(a.used_xsdt && a.revision == 2 && a.table_count == 3 && a.bad_tables == 0);
    CHECK(strcmp(a.tables[0], "APIC") == 0 && strcmp(a.tables[2], "MCFG") == 0);
    CHECK(a.has_madt && a.lapic_base == 0xFEE00000u);
    CHECK(a.cpu_count == 2);
    CHECK(a.ioapic_count == 1 && a.ioapics[0].base == 0xFEC00000u && a.ioapics[0].id == 7);
    CHECK(a.irq_overrides == 1);
    CHECK(a.has_hpet && a.hpet_base == 0xFED00000u);
    CHECK(a.ecam_count == 1 && a.ecam[0].base == 0xB0000000u && a.ecam[0].end_bus == 0xFF);

    /* ACPI 1.0: RSDT path */
    build_acpi(0);
    CHECK(disc_acpi_parse(&v, RSDP_PA, &a) == STATUS_OK);
    CHECK(!a.used_xsdt && a.table_count == 3 && a.lapic_base == 0xFEE00000u);

    /* Corrupt XSDT checksum: falls back to the RSDT */
    build_acpi(2);
    g_mem[XSDT_PA + 40] ^= 0x55;
    CHECK(disc_acpi_parse(&v, RSDP_PA, &a) == STATUS_OK && !a.used_xsdt && a.table_count == 3);

    /* Corrupt HPET checksum: table skipped and counted, others kept */
    build_acpi(2);
    g_mem[HPET_PA + 50] ^= 1;
    CHECK(disc_acpi_parse(&v, RSDP_PA, &a) == STATUS_OK && !a.has_hpet && a.bad_tables == 1 &&
          a.has_madt);

    /* XSDT entry pointing outside the window (above 4 GiB): rejected, no fault */
    build_acpi(2);
    put64(g_mem + XSDT_PA + 52, 0x100000000ULL);
    fix_sum(g_mem + XSDT_PA, 60, 9);
    CHECK(disc_acpi_parse(&v, RSDP_PA, &a) == STATUS_OK && a.bad_tables == 1 && a.ecam_count == 0);

    /* Table claiming a length that runs past the window: rejected */
    build_acpi(2);
    put32(g_mem + MCFG_PA + 4, PHYS_SIZE);
    CHECK(disc_acpi_parse(&v, RSDP_PA, &a) == STATUS_OK && a.bad_tables == 1);

    /* MADT entry of length 0: parsing stops (no infinite loop) */
    build_acpi(2);
    g_mem[MADT_PA + 44 + 1] = 0;
    fix_sum(g_mem + MADT_PA, get32(g_mem + MADT_PA + 4), 9);
    CHECK(disc_acpi_parse(&v, RSDP_PA, &a) == STATUS_OK && a.has_madt && a.cpu_count == 0);

    /* MADT entry overrunning the table: stops at it */
    build_acpi(2);
    g_mem[MADT_PA + 44 + 24 + 1] = 200;
    fix_sum(g_mem + MADT_PA, get32(g_mem + MADT_PA + 4), 9);
    CHECK(disc_acpi_parse(&v, RSDP_PA, &a) == STATUS_OK && a.cpu_count == 2 && a.ioapic_count == 0);

    /* Bad RSDP checksum / signature */
    build_acpi(2);
    g_mem[RSDP_PA + 9] ^= 1;
    CHECK(disc_acpi_parse(&v, RSDP_PA, &a) == STATUS_ERR_CORRUPT);
    CHECK(disc_rsdp_scan_bios(&v) == 0);
    build_acpi(2);
    g_mem[RSDP_PA] = 'X';
    CHECK(disc_acpi_parse(&v, RSDP_PA, &a) == STATUS_ERR_CORRUPT);

    /* RSDP v2 with a bad extended checksum is not accepted */
    build_acpi(2);
    g_mem[RSDP_PA + 33] ^= 1;
    CHECK(disc_rsdp_scan_bios(&v) == 0);

    /* EBDA scan: RSDP in the first KiB of the EBDA */
    build_acpi(2);
    memmove(g_mem + 0x9FC10, g_mem + RSDP_PA, 36);
    memset(g_mem + RSDP_PA, 0, 36);
    put16(g_mem + 0x40E, 0x9FC0);
    CHECK(disc_rsdp_scan_bios(&v) == 0x9FC10);

    /* Multiboot 2: tag 15 preferred over 14; tags hold RSDP copies */
    build_acpi(2);
    uint8_t *mb = g_mem + 0x10000;
    uint32_t o = 8;
    put32(mb + o, 14); put32(mb + o + 4, 8 + 20);
    memcpy(mb + o + 8, g_mem + RSDP_PA, 20);
    mb[o + 8 + 15] = 0;
    fix_sum(mb + o + 8, 20, 8);
    uint32_t tag14 = 0x10000 + o + 8;
    o += 32;
    put32(mb + o, 15); put32(mb + o + 4, 8 + 36);
    memcpy(mb + o + 8, g_mem + RSDP_PA, 36);
    uint32_t tag15 = 0x10000 + o + 8;
    o += 48;
    put32(mb + o, 0); put32(mb + o + 4, 8);
    o += 8;
    put32(mb, o);
    CHECK(disc_rsdp_from_mb2(&v, 0x10000) == tag15);
    CHECK(disc_acpi_parse(&v, tag15, &a) == STATUS_OK && a.used_xsdt);
    put32(mb + 40, 99);   /* hide tag 15 -> falls back to tag 14 */
    CHECK(disc_rsdp_from_mb2(&v, 0x10000) == tag14);
    CHECK(disc_acpi_parse(&v, tag14, &a) == STATUS_OK && !a.used_xsdt);
    put32(mb + 8 + 4, 0x7FFFFFFF);   /* tag size past the info block: stop, return 0 */
    CHECK(disc_rsdp_from_mb2(&v, 0x10000) == 0);
    put32(mb, 0x40000000u);   /* absurd total_size */
    CHECK(disc_rsdp_from_mb2(&v, 0x10000) == 0);
    CHECK(disc_rsdp_from_mb2(&v, PHYS_SIZE - 4) == 0);

    free(g_mem);
}

/* ================= PCI (mock configuration space) ================= */
typedef struct {
    bool present;
    uint32_t cfg[64];            /* 256 bytes of config space as dwords */
    uint64_t bar_size[6];        /* 0 = unimplemented */
    bool bar_is64[6];
} MockFn;

typedef struct {
    MockFn fn[2][32][8];
    int writes;
    int mem_on_while_sizing;    /* BAR written all-ones with memory decode on */
} MockBus;

static uint32_t mock_read(void *ctx, uint8_t bus, uint8_t dev, uint8_t fn, uint8_t off) {
    MockBus *m = ctx;
    if (bus >= 2 || !m->fn[bus][dev][fn].present) return 0xFFFFFFFFu;
    return m->fn[bus][dev][fn].cfg[off >> 2];
}

static void mock_write(void *ctx, uint8_t bus, uint8_t dev, uint8_t fn, uint8_t off, uint32_t val) {
    MockBus *m = ctx;
    m->writes++;
    if (bus >= 2) return;
    MockFn *f = &m->fn[bus][dev][fn];
    if (!f->present) return;
    unsigned idx = off >> 2;
    if (idx >= 4 && idx <= 9) {
        unsigned b = idx - 4;
        if (val == 0xFFFFFFFFu && (f->cfg[1] & 2u)) m->mem_on_while_sizing++;
        bool upper = b > 0 && f->bar_is64[b - 1];
        uint64_t size = upper ? f->bar_size[b - 1] : f->bar_size[b];
        if (size == 0) { f->cfg[idx] = 0; return; }
        uint64_t mask = ~(size - 1u);
        if (upper) {
            f->cfg[idx] = val & (uint32_t)(mask >> 32);
        } else {
            uint32_t flags = f->cfg[idx] & 0xFu;
            f->cfg[idx] = (val & (uint32_t)mask & ~0xFu) | flags;
        }
        return;
    }
    if (idx == 1) { f->cfg[1] = (f->cfg[1] & 0xFFFF0000u) | (val & 0xFFFFu); return; }
    f->cfg[idx] = val;
}

static MockFn *mock_add(MockBus *m, int bus, int dev, int fn, uint16_t vid, uint16_t did,
                        uint32_t class_rev, uint8_t hdr) {
    MockFn *f = &m->fn[bus][dev][fn];
    f->present = true;
    f->cfg[0] = ((uint32_t)did << 16) | vid;
    f->cfg[1] = 0x00100007u;   /* status: cap list; cmd: io|mem|bm */
    f->cfg[2] = class_rev;
    f->cfg[3] = (uint32_t)hdr << 16;
    return f;
}

static void test_pci(void) {
    static MockBus m;
    memset(&m, 0, sizeof(m));
    mock_add(&m, 0, 0, 0, 0x8086, 0x29C0, 0x06000000u, 0x00);           /* host bridge */
    mock_add(&m, 0, 1, 0, 0x1B36, 0x000C, 0x06040000u, 0x01);           /* PCI bridge */
    MockFn *nv = mock_add(&m, 0, 3, 0, 0x1B36, 0x0010, 0x01080200u, 0x00);
    nv->cfg[4] = 0xFEBF0000u | 0x4u;   /* 64-bit memory BAR */
    nv->cfg[5] = 0x00000001u;          /* upper dword: base 0x1_FEBF0000 */
    nv->bar_is64[0] = true;
    nv->bar_size[0] = 0x4000;
    mock_add(&m, 0, 31, 0, 0x8086, 0x2918, 0x06010000u, 0x80);          /* multifunction */
    MockFn *ahci = mock_add(&m, 0, 31, 2, 0x8086, 0x2922, 0x01060100u, 0x00);
    ahci->cfg[9] = 0xFEBF1000u;
    ahci->bar_size[5] = 0x1000;
    mock_add(&m, 0, 31, 3, 0x8086, 0x2930, 0x0C050000u, 0x00);
    mock_add(&m, 1, 0, 0, 0x1AF4, 0x1041, 0x02000000u, 0x00);           /* behind bridge */
    /* function 5 present but device 5 is not multifunction: must be ignored */
    mock_add(&m, 0, 5, 0, 0x1234, 0x1111, 0x03000000u, 0x00);
    mock_add(&m, 0, 5, 5, 0x1234, 0x2222, 0x03000000u, 0x00);

    DiscPciAccess acc = { mock_read, mock_write, &m };
    DiscPciInfo p;
    CHECK(disc_pci_scan(&acc, 1, &p) == STATUS_OK);
    CHECK(p.count == 8 && p.total_seen == 8);
    CHECK(p.storage_count == 2);
    const DiscPciFunc *fnv = NULL, *fah = NULL;
    for (uint32_t i = 0; i < p.count; i++) {
        if (p.funcs[i].storage_kind == DISC_STORAGE_NVME) fnv = &p.funcs[i];
        if (p.funcs[i].storage_kind == DISC_STORAGE_AHCI) fah = &p.funcs[i];
        CHECK(!(p.funcs[i].dev == 5 && p.funcs[i].fn == 5));
    }
    CHECK(fnv && fnv->mmio_64bit && fnv->mmio_base == 0x1FEBF0000ULL && fnv->mmio_size == 0x4000);
    CHECK(fah && fah->bus == 0 && fah->dev == 31 && fah->fn == 2 && !fah->mmio_64bit &&
          fah->mmio_base == 0xFEBF1000u && fah->mmio_size == 0x1000);
    CHECK(p.funcs[p.count - 1].bus == 1 && p.funcs[p.count - 1].vendor_id == 0x1AF4);
    /* Sizing restored every BAR and the command register, with decode off while probing */
    CHECK(nv->cfg[4] == (0xFEBF0000u | 0x4u) && nv->cfg[5] == 1u && ahci->cfg[9] == 0xFEBF1000u);
    CHECK((nv->cfg[1] & 0xFFFFu) == 7u && (ahci->cfg[1] & 0xFFFFu) == 7u);
    CHECK(m.mem_on_while_sizing == 0);

    /* No write accessor: decode only, never writes */
    int w = m.writes;
    DiscPciAccess ro = { mock_read, NULL, &m };
    CHECK(disc_pci_scan(&ro, 1, &p) == STATUS_OK && m.writes == w);
    CHECK(p.storage_count == 2 && p.funcs[2].mmio_size == 0);

    /* Table overflow: everything counted, table capped */
    static MockBus big;
    memset(&big, 0, sizeof(big));
    for (int d = 0; d < 32; d++)
        for (int f = 0; f < 8; f++)
            mock_add(&big, 0, d, f, 0x1000, (uint16_t)(d * 8 + f), 0x02000000u, 0x80);
    DiscPciAccess ab = { mock_read, mock_write, &big };
    CHECK(disc_pci_scan(&ab, 0, &p) == STATUS_OK && p.total_seen == 256 &&
          p.count == DISC_MAX_PCI_FUNCS);
    CHECK(disc_pci_scan(NULL, 0, &p) == STATUS_ERR_ARG);
}

/* ================= GPT ================= */
#define SS 512u
#define NLBA 2048u

static uint8_t g_disk[SS * NLBA];

static void seal_header(uint8_t *h) {
    put32(h + 16, 0);
    put32(h + 16, crc32_ieee(h, get32(h + 12)));
}

/* Writes a primary (LBA 1) or backup (LBA NLBA-1) header with `hsize` bytes. */
static void write_header(uint64_t my, uint64_t alt, uint64_t pe, uint32_t hsize) {
    uint8_t *h = g_disk + my * SS;
    memset(h, 0, SS);
    memcpy(h, "EFI PART", 8);
    put32(h + 8, 0x00010000u);
    put32(h + 12, hsize);
    put64(h + 24, my);
    put64(h + 32, alt);
    put64(h + 40, 34);
    put64(h + 48, NLBA - 34);
    memset(h + 56, 0xAB, 16);
    put64(h + 72, pe);
    put32(h + 80, 128);
    put32(h + 84, 128);
    put32(h + 88, crc32_ieee(g_disk + 2 * SS, 128 * 128));
    if (hsize > 92) h[hsize - 1] = 0x5A;   /* byte past the 92-byte struct, covered by the CRC */
    seal_header(h);
}

static void set_part(int idx, uint64_t first, uint64_t last) {
    uint8_t *e = g_disk + 2 * SS + (size_t)idx * 128;
    memset(e, 0, 128);
    memset(e, 0x11 + idx, 16);
    memset(e + 16, 0x80 + idx, 16);
    put64(e + 32, first);
    put64(e + 40, last);
    put64(e + 48, 1ULL << 60);
}

static void build_disk(uint32_t hsize) {
    memset(g_disk, 0, sizeof(g_disk));
    set_part(0, 40, 1063);
    set_part(1, 1064, NLBA - 34);
    memcpy(g_disk + (NLBA - 33) * SS, g_disk + 2 * SS, 128 * 128);   /* backup array */
    write_header(1, NLBA - 1, 2, hsize);
    write_header(NLBA - 1, 1, NLBA - 33, hsize);
}

static void reseal_all(void) {
    uint32_t hsize = get32(g_disk + SS + 12);
    uint32_t crc = crc32_ieee(g_disk + 2 * SS, 128 * 128);
    put32(g_disk + SS + 88, crc);
    seal_header(g_disk + SS);
    (void)hsize;
}

static void test_gpt_synthetic(void) {
    DiscGptInfo g;

    /* 1-2. Valid 92-byte and 128-byte headers, backup mirrored */
    build_disk(92);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_OK);
    CHECK(g.used_count == 2 && g.recorded == 2 && g.backup_ok);
    CHECK(g.parts[0].first_lba == 40 && g.parts[1].last_lba == NLBA - 34);
    CHECK(g.parts[0].type_guid[0] == 0x11 && g.parts[1].unique_guid[15] == 0x81);
    CHECK(g.parts[0].attributes == (1ULL << 60));
    build_disk(128);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_OK && g.backup_ok);

    /* 3. Flip a byte at offset 100 (inside the 128-byte header, past 92): header CRC fails */
    g_disk[SS + 100] ^= 1;
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* 4. Tamper an entry: entry-array CRC fails */
    build_disk(92);
    g_disk[2 * SS + 50] ^= 1;
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* 5. Bad signature */
    build_disk(92);
    g_disk[SS] = 'X';
    seal_header(g_disk + SS);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* 6. last_usable beyond the disk (image truncated to 1024 LBAs) */
    build_disk(92);
    CHECK(disc_gpt_parse(g_disk, 1024u * SS, SS, &g) == STATUS_ERR_CORRUPT);

    /* 7. first_usable > last_usable */
    build_disk(92);
    put64(g_disk + SS + 40, NLBA - 20);
    seal_header(g_disk + SS);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* 8. header_size < 92 and > 512 */
    build_disk(92);
    put32(g_disk + SS + 12, 91);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);
    put32(g_disk + SS + 12, 513);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* 9. Entry array runs past the end of the disk */
    build_disk(92);
    put64(g_disk + SS + 72, NLBA - 10);
    seal_header(g_disk + SS);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* Entry array overlapping the usable range */
    build_disk(92);
    memcpy(g_disk + 100 * SS, g_disk + 2 * SS, 128 * 128);
    put64(g_disk + SS + 72, 100);
    seal_header(g_disk + SS);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* Partition outside the usable range */
    build_disk(92);
    set_part(1, 1064, NLBA - 2);
    reseal_all();
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* Partition with first > last */
    build_disk(92);
    set_part(1, 1500, 1400);
    reseal_all();
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* Overlapping partitions (non-adjacent entries) */
    build_disk(92);
    set_part(5, 1000, 1100);
    reseal_all();
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* Primary claims a different my_lba */
    build_disk(92);
    put64(g_disk + SS + 24, 2);
    seal_header(g_disk + SS);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* Huge entry count (overflow guard) */
    build_disk(92);
    put32(g_disk + SS + 80, 0xFFFFFFFFu);
    seal_header(g_disk + SS);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_ERR_CORRUPT);

    /* Corrupt backup: primary still accepted, backup_ok false */
    build_disk(92);
    g_disk[(NLBA - 1) * SS + 60] ^= 1;
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_OK && !g.backup_ok);

    /* Backup that does not point back at LBA 1 */
    build_disk(92);
    put64(g_disk + (NLBA - 1) * SS + 32, 5);
    seal_header(g_disk + (NLBA - 1) * SS);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), SS, &g) == STATUS_OK && !g.backup_ok);

    /* Arguments */
    CHECK(disc_gpt_parse(NULL, sizeof(g_disk), SS, &g) == STATUS_ERR_ARG);
    CHECK(disc_gpt_parse(g_disk, sizeof(g_disk), 1000, &g) == STATUS_ERR_ARG);
    CHECK(disc_gpt_parse(g_disk, 3 * SS, SS, &g) == STATUS_ERR_ARG);
}

static void test_gpt_real_image(const char *path) {
    FILE *f = fopen(path, "rb");
    CHECK(f != NULL);
    if (!f) return;
    fseek(f, 0, SEEK_END);
    long len = ftell(f);
    fseek(f, 0, SEEK_SET);
    uint8_t *img = malloc((size_t)len);
    CHECK(img && fread(img, 1, (size_t)len, f) == (size_t)len);
    fclose(f);
    DiscGptInfo g;
    CHECK(disc_gpt_parse(img, (uint64_t)len, 512, &g) == STATUS_OK);
    CHECK(g.used_count == 2 && g.backup_ok && g.backup_lba == (uint64_t)len / 512 - 1);
    /* sgdisk -t1:ef00 = EFI System: C12A7328-F81F-11D2-BA4B-00A0C93EC93B (mixed-endian) */
    static const uint8_t esp[16] = { 0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11,
                                     0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B };
    CHECK(memcmp(g.parts[0].type_guid, esp, 16) == 0);
    CHECK(g.parts[0].first_lba == 40 && g.parts[0].last_lba == 40 + 2048 - 1);
    printf("real image: %ld bytes, %u partitions, p1 %llu-%llu, p2 %llu-%llu, backup at %llu\n",
           len, g.used_count, (unsigned long long)g.parts[0].first_lba,
           (unsigned long long)g.parts[0].last_lba, (unsigned long long)g.parts[1].first_lba,
           (unsigned long long)g.parts[1].last_lba, (unsigned long long)g.backup_lba);
    free(img);
}

int main(int argc, char **argv) {
    test_acpi();
    test_pci();
    test_gpt_synthetic();
    if (argc > 1) {
        test_gpt_real_image(argv[1]);
    } else {
        fprintf(stderr, "FAIL: no sgdisk image path given\n");
        g_fail++;
    }
    printf("discovery_test: %d passed, %d failed\n", g_pass, g_fail);
    return g_fail ? 1 : 0;
}
