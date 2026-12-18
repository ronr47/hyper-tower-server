/* discovery.c — runtime platform discovery: PCI, ACPI and GPT. See discovery.h. */
#include "discovery.h"

#define PCI_CFG_ADDR_PORT  0x0CF8u
#define PCI_CFG_DATA_PORT  0x0CFCu
#define PCI_CMD_IO         (1u << 0)
#define PCI_CMD_MEM        (1u << 1)

#define MB2_TAG_END        0u
#define MB2_TAG_ACPI_OLD   14u
#define MB2_TAG_ACPI_NEW   15u
#define MB2_MAX_INFO       (1u << 20)

#define ACPI_SDT_HDR_LEN   36u
#define ACPI_RSDP_V1_LEN   20u
#define ACPI_RSDP_V2_LEN   36u
#define ACPI_MAX_ENTRIES   256u

#define GPT_ENTRY_MIN      128u

/* ---------------- Little-endian loads (no unaligned access through typed pointers) ---------------- */
static uint16_t rd16(const uint8_t *p) {
    return (uint16_t)(p[0] | (p[1] << 8));
}
static uint32_t rd32(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}
static uint64_t rd64(const uint8_t *p) {
    return (uint64_t)rd32(p) | ((uint64_t)rd32(p + 4) << 32);
}

static void zero_bytes(void *dst, size_t n) {
    volatile uint8_t *d = (volatile uint8_t *)dst;
    for (size_t i = 0; i < n; i++) {
        d[i] = 0;
    }
}

static bool bytes_eq(const uint8_t *a, const char *b, size_t n) {
    for (size_t i = 0; i < n; i++) {
        if (a[i] != (uint8_t)b[i]) {
            return false;
        }
    }
    return true;
}

static bool sum8_zero(const uint8_t *p, size_t n) {
    uint8_t s = 0;
    for (size_t i = 0; i < n; i++) {
        s = (uint8_t)(s + p[i]);
    }
    return s == 0;
}

/* ---------------- Physical window ---------------- */
const uint8_t *disc_phys(const DiscPhysView *v, uint64_t pa, uint64_t len) {
    if (!v || !v->virt || pa < v->phys_base) {
        return NULL;
    }
    uint64_t off = pa - v->phys_base;
    if (off > v->size || len > v->size - off) {
        return NULL;
    }
    return v->virt + off;
}

/* ---------------- PCI ---------------- */
static uint32_t pci_cfg_address(uint8_t bus, uint8_t dev, uint8_t fn, uint8_t off) {
    return 0x80000000u | ((uint32_t)bus << 16) | ((uint32_t)(dev & 0x1Fu) << 11) |
           ((uint32_t)(fn & 0x07u) << 8) | ((uint32_t)off & 0xFCu);
}

uint32_t disc_pci_port_read32(void *ctx, uint8_t bus, uint8_t dev, uint8_t fn, uint8_t off) {
    (void)ctx;
    outl_port(PCI_CFG_ADDR_PORT, pci_cfg_address(bus, dev, fn, off));
    return inl_port(PCI_CFG_DATA_PORT);
}

void disc_pci_port_write32(void *ctx, uint8_t bus, uint8_t dev, uint8_t fn, uint8_t off,
                           uint32_t val) {
    (void)ctx;
    outl_port(PCI_CFG_ADDR_PORT, pci_cfg_address(bus, dev, fn, off));
    outl_port(PCI_CFG_DATA_PORT, val);
}

/* Decode (and, if a write accessor exists, size) the memory BAR at `off`. */
static void pci_probe_mem_bar(const DiscPciAccess *pci, uint8_t bus, uint8_t dev, uint8_t fn,
                              uint8_t off, DiscPciFunc *f) {
    uint32_t lo = pci->read32(pci->ctx, bus, dev, fn, off);
    if ((lo & 1u) != 0) {
        return;   /* I/O BAR: not an MMIO controller window */
    }
    bool is64 = ((lo >> 1) & 3u) == 2u && off <= 0x20u;
    uint32_t hi = is64 ? pci->read32(pci->ctx, bus, dev, fn, (uint8_t)(off + 4u)) : 0;
    f->mmio_64bit = is64;
    f->mmio_base = ((uint64_t)hi << 32) | (uint64_t)(lo & ~0xFu);

    if (!pci->write32) {
        return;
    }
    /* Size with memory/IO decode off so the device never answers at the probe
     * address. Upper 16 bits of the command dword are RW1C status: write 0. */
    uint32_t cmd = pci->read32(pci->ctx, bus, dev, fn, 0x04u) & 0xFFFFu;
    pci->write32(pci->ctx, bus, dev, fn, 0x04u, cmd & ~(PCI_CMD_IO | PCI_CMD_MEM));
    pci->write32(pci->ctx, bus, dev, fn, off, 0xFFFFFFFFu);
    uint32_t szlo = pci->read32(pci->ctx, bus, dev, fn, off);
    uint32_t szhi = 0xFFFFFFFFu;
    if (is64) {
        pci->write32(pci->ctx, bus, dev, fn, (uint8_t)(off + 4u), 0xFFFFFFFFu);
        szhi = pci->read32(pci->ctx, bus, dev, fn, (uint8_t)(off + 4u));
        pci->write32(pci->ctx, bus, dev, fn, (uint8_t)(off + 4u), hi);
    }
    pci->write32(pci->ctx, bus, dev, fn, off, lo);
    pci->write32(pci->ctx, bus, dev, fn, 0x04u, cmd);

    uint64_t mask = ((uint64_t)szhi << 32) | (uint64_t)(szlo & ~0xFu);
    f->mmio_size = (szlo & ~0xFu) == 0 ? 0 : (~mask + 1u);
}

StatusCode disc_pci_scan(const DiscPciAccess *pci, uint8_t max_bus, DiscPciInfo *out) {
    if (!pci || !pci->read32 || !out) {
        return STATUS_ERR_ARG;
    }
    zero_bytes(out, sizeof(*out));
    for (uint32_t bus = 0; bus <= max_bus; bus++) {
        for (uint8_t dev = 0; dev < 32u; dev++) {
            uint32_t id0 = pci->read32(pci->ctx, (uint8_t)bus, dev, 0, 0x00u);
            if ((id0 & 0xFFFFu) == 0xFFFFu) {
                continue;
            }
            uint8_t hdr0 = (uint8_t)(pci->read32(pci->ctx, (uint8_t)bus, dev, 0, 0x0Cu) >> 16);
            uint8_t nfn = (hdr0 & 0x80u) ? 8u : 1u;
            for (uint8_t fn = 0; fn < nfn; fn++) {
                uint32_t id = fn == 0 ? id0 : pci->read32(pci->ctx, (uint8_t)bus, dev, fn, 0x00u);
                if ((id & 0xFFFFu) == 0xFFFFu) {
                    continue;
                }
                out->total_seen++;
                if (out->count >= DISC_MAX_PCI_FUNCS) {
                    continue;
                }
                uint32_t cc = pci->read32(pci->ctx, (uint8_t)bus, dev, fn, 0x08u);
                uint8_t hdr = (uint8_t)(pci->read32(pci->ctx, (uint8_t)bus, dev, fn, 0x0Cu) >> 16);
                DiscPciFunc *f = &out->funcs[out->count++];
                f->bus = (uint8_t)bus;
                f->dev = dev;
                f->fn = fn;
                f->vendor_id = (uint16_t)id;
                f->device_id = (uint16_t)(id >> 16);
                f->class_code = (uint8_t)(cc >> 24);
                f->subclass = (uint8_t)(cc >> 16);
                f->prog_if = (uint8_t)(cc >> 8);
                f->header_type = hdr & 0x7Fu;
                if (f->header_type != 0) {
                    continue;   /* bridges: BAR layout differs, not a storage endpoint */
                }
                uint8_t bar = 0;
                if (f->class_code == 0x01u && f->subclass == 0x06u && f->prog_if == 0x01u) {
                    f->storage_kind = DISC_STORAGE_AHCI;
                    bar = 0x24u;   /* BAR5 = ABAR */
                } else if (f->class_code == 0x01u && f->subclass == 0x08u && f->prog_if == 0x02u) {
                    f->storage_kind = DISC_STORAGE_NVME;
                    bar = 0x10u;   /* BAR0 */
                }
                if (f->storage_kind != DISC_STORAGE_NONE) {
                    out->storage_count++;
                    pci_probe_mem_bar(pci, (uint8_t)bus, dev, fn, bar, f);
                }
            }
        }
    }
    return STATUS_OK;
}

/* ---------------- ACPI ---------------- */
static bool rsdp_valid_at(const DiscPhysView *v, uint64_t pa) {
    const uint8_t *r = disc_phys(v, pa, ACPI_RSDP_V1_LEN);
    if (!r || !bytes_eq(r, "RSD PTR ", 8) || !sum8_zero(r, ACPI_RSDP_V1_LEN)) {
        return false;
    }
    if (r[15] >= 2u) {
        const uint8_t *r2 = disc_phys(v, pa, ACPI_RSDP_V2_LEN);
        if (!r2) {
            return false;
        }
        uint32_t len = rd32(r2 + 20);
        if (len < ACPI_RSDP_V2_LEN || len > 4096u) {
            return false;
        }
        const uint8_t *full = disc_phys(v, pa, len);
        return full && sum8_zero(full, len);
    }
    return true;
}

uint64_t disc_rsdp_from_mb2(const DiscPhysView *v, uint64_t mb2_info_phys) {
    const uint8_t *head = disc_phys(v, mb2_info_phys, 8);
    if (!head) {
        return 0;
    }
    uint32_t total = rd32(head);
    if (total < 16u || total > MB2_MAX_INFO) {
        return 0;
    }
    const uint8_t *info = disc_phys(v, mb2_info_phys, total);
    if (!info) {
        return 0;
    }
    uint64_t old_copy = 0;
    uint32_t off = 8;
    while (off + 8u <= total) {
        uint32_t type = rd32(info + off);
        uint32_t size = rd32(info + off + 4);
        if (type == MB2_TAG_END || size < 8u || size > total - off) {
            break;
        }
        /* Tags 14/15 hold a copy of the RSDP itself, not a pointer to it. */
        uint64_t copy_pa = mb2_info_phys + off + 8u;
        if (type == MB2_TAG_ACPI_NEW && rsdp_valid_at(v, copy_pa)) {
            return copy_pa;
        }
        if (type == MB2_TAG_ACPI_OLD && old_copy == 0 && rsdp_valid_at(v, copy_pa)) {
            old_copy = copy_pa;
        }
        uint32_t step = (size + 7u) & ~7u;
        if (step > total - off) {
            break;
        }
        off += step;
    }
    return old_copy;
}

static uint64_t scan_range(const DiscPhysView *v, uint64_t start, uint64_t end) {
    for (uint64_t pa = start; pa + ACPI_RSDP_V1_LEN <= end; pa += 16u) {
        if (rsdp_valid_at(v, pa)) {
            return pa;
        }
    }
    return 0;
}

uint64_t disc_rsdp_scan_bios(const DiscPhysView *v) {
    const uint8_t *seg = disc_phys(v, 0x40Eu, 2);
    if (seg) {
        uint64_t ebda = (uint64_t)rd16(seg) << 4;
        if (ebda >= 0x80000u && ebda < 0xA0000u) {
            uint64_t pa = scan_range(v, ebda, ebda + 1024u);
            if (pa) {
                return pa;
            }
        }
    }
    return scan_range(v, 0xE0000u, 0x100000u);
}

/* Validate the SDT at `pa`; on success return its bytes and set *len. */
static const uint8_t *sdt_map(const DiscPhysView *v, uint64_t pa, uint32_t *len) {
    const uint8_t *h = disc_phys(v, pa, ACPI_SDT_HDR_LEN);
    if (!h) {
        return NULL;
    }
    uint32_t l = rd32(h + 4);
    if (l < ACPI_SDT_HDR_LEN || l > DISC_ACPI_MAX_TABLE) {
        return NULL;
    }
    const uint8_t *t = disc_phys(v, pa, l);
    if (!t || !sum8_zero(t, l)) {
        return NULL;
    }
    *len = l;
    return t;
}

static void parse_madt(const uint8_t *body, uint32_t blen, DiscAcpiInfo *out) {
    if (blen < 8u) {
        return;
    }
    out->has_madt = true;
    out->lapic_base = rd32(body);
    uint32_t off = 8;
    while (off + 2u <= blen) {
        uint8_t type = body[off];
        uint8_t len = body[off + 1];
        if (len < 2u || len > blen - off) {
            break;   /* malformed entry: stop rather than loop or overrun */
        }
        const uint8_t *e = body + off;
        if (type == 0 && len >= 8u) {
            if (rd32(e + 4) & 3u) {      /* enabled | online-capable */
                out->cpu_count++;
            }
        } else if (type == 9 && len >= 16u) {
            if (rd32(e + 8) & 3u) {      /* x2APIC entry */
                out->cpu_count++;
            }
        } else if (type == 1 && len >= 12u) {
            if (out->ioapic_count < DISC_MAX_IOAPICS) {
                DiscIoApic *io = &out->ioapics[out->ioapic_count];
                io->id = e[2];
                io->base = rd32(e + 4);
                io->gsi_base = rd32(e + 8);
            }
            out->ioapic_count++;
        } else if (type == 2) {
            out->irq_overrides++;
        } else if (type == 5 && len >= 12u) {
            out->lapic_base = rd64(e + 4);
        }
        off += len;
    }
}

static void parse_table(const uint8_t *t, uint32_t len, DiscAcpiInfo *out) {
    if (out->table_count < DISC_MAX_TABLES) {
        for (int i = 0; i < 4; i++) {
            out->tables[out->table_count][i] = (char)t[i];
        }
        out->tables[out->table_count][4] = '\0';
    }
    out->table_count++;

    const uint8_t *body = t + ACPI_SDT_HDR_LEN;
    uint32_t blen = len - ACPI_SDT_HDR_LEN;
    if (bytes_eq(t, "APIC", 4)) {
        parse_madt(body, blen, out);
    } else if (bytes_eq(t, "HPET", 4) && blen >= 16u) {
        if (body[4] == 0) {              /* GAS address space 0 = system memory */
            out->has_hpet = true;
            out->hpet_base = rd64(body + 8);
        }
    } else if (bytes_eq(t, "MCFG", 4)) {
        for (uint32_t off = 8; off + 16u <= blen; off += 16u) {
            if (out->ecam_count >= DISC_MAX_ECAM) {
                break;
            }
            DiscEcam *ec = &out->ecam[out->ecam_count++];
            ec->base = rd64(body + off);
            ec->segment = rd16(body + off + 8);
            ec->start_bus = body[off + 10];
            ec->end_bus = body[off + 11];
        }
    }
}

static bool walk_root(const DiscPhysView *v, uint64_t pa, bool xsdt, DiscAcpiInfo *out) {
    uint32_t len = 0;
    const uint8_t *root = sdt_map(v, pa, &len);
    if (!root || !bytes_eq(root, xsdt ? "XSDT" : "RSDT", 4)) {
        return false;
    }
    uint32_t esz = xsdt ? 8u : 4u;
    uint32_t n = (len - ACPI_SDT_HDR_LEN) / esz;
    if (n > ACPI_MAX_ENTRIES) {
        n = ACPI_MAX_ENTRIES;
    }
    for (uint32_t i = 0; i < n; i++) {
        const uint8_t *e = root + ACPI_SDT_HDR_LEN + i * esz;
        uint64_t tpa = xsdt ? rd64(e) : rd32(e);
        uint32_t tlen = 0;
        const uint8_t *t = tpa ? sdt_map(v, tpa, &tlen) : NULL;
        if (!t) {
            out->bad_tables++;
            continue;
        }
        parse_table(t, tlen, out);
    }
    out->used_xsdt = xsdt;
    return true;
}

StatusCode disc_acpi_parse(const DiscPhysView *v, uint64_t rsdp_phys, DiscAcpiInfo *out) {
    if (!v || !out) {
        return STATUS_ERR_ARG;
    }
    zero_bytes(out, sizeof(*out));
    if (!rsdp_valid_at(v, rsdp_phys)) {
        return STATUS_ERR_CORRUPT;
    }
    const uint8_t *r = disc_phys(v, rsdp_phys, ACPI_RSDP_V1_LEN);
    out->rsdp_phys = rsdp_phys;
    out->revision = r[15];
    uint64_t rsdt = rd32(r + 16);
    uint64_t xsdt = 0;
    if (out->revision >= 2u) {
        xsdt = rd64(disc_phys(v, rsdp_phys, ACPI_RSDP_V2_LEN) + 24);
    }
    if (xsdt && walk_root(v, xsdt, true, out)) {
        return STATUS_OK;
    }
    if (rsdt && walk_root(v, rsdt, false, out)) {
        return STATUS_OK;
    }
    return STATUS_ERR_CORRUPT;
}

/* ---------------- GPT ---------------- */
static bool guid_zero(const uint8_t *g) {
    for (int i = 0; i < 16; i++) {
        if (g[i]) {
            return false;
        }
    }
    return true;
}

/* Validate the header at `lba` and its entry array. On success fill the
 * array geometry. Does not check where the header claims to live. */
static StatusCode gpt_check_one(const uint8_t *disk, uint64_t total, uint32_t ss, uint64_t lba,
                                const GptHeader **hdr_out, const uint8_t **arr_out,
                                uint64_t *arr_bytes_out) {
    const uint8_t *sec = disk + lba * ss;
    StatusCode rc = validate_gpt_header(sec, ss);
    if (rc != STATUS_OK) {
        return rc;
    }
    const GptHeader *h = (const GptHeader *)sec;
    uint64_t first = h->first_usable_lba, last = h->last_usable_lba;
    if (first < 2u || last >= total || first > last) {
        return STATUS_ERR_CORRUPT;
    }
    uint32_t n = h->num_partition_entries, esz = h->size_of_partition_entry;
    if (n == 0 || n > DISC_GPT_MAX_ENTRIES || esz < GPT_ENTRY_MIN || esz > ss) {
        return STATUS_ERR_CORRUPT;
    }
    uint64_t bytes = (uint64_t)n * esz;
    uint64_t arr_lbas = (bytes + ss - 1u) / ss;
    uint64_t pe = h->partition_entry_lba;
    if (pe < 2u || pe >= total || arr_lbas > total - pe) {
        return STATUS_ERR_CORRUPT;
    }
    /* The array must not overlap the usable range (or the header holding it). */
    if (!(pe + arr_lbas <= first || pe > last) || (pe <= lba && lba < pe + arr_lbas)) {
        return STATUS_ERR_CORRUPT;
    }
    const uint8_t *arr = disk + pe * ss;
    if (crc32_ieee(arr, (size_t)bytes) != h->partition_entry_array_crc32) {
        return STATUS_ERR_CORRUPT;
    }
    *hdr_out = h;
    *arr_out = arr;
    *arr_bytes_out = bytes;
    return STATUS_OK;
}

StatusCode disc_gpt_parse(const uint8_t *disk, uint64_t disk_len, uint32_t sector_size,
                          DiscGptInfo *out) {
    if (!disk || !out || (sector_size != 512u && sector_size != 4096u)) {
        return STATUS_ERR_ARG;
    }
    zero_bytes(out, sizeof(*out));
    uint64_t total = disk_len / sector_size;
    if (total < 4u) {
        return STATUS_ERR_ARG;
    }
    const GptHeader *h = NULL;
    const uint8_t *arr = NULL;
    uint64_t bytes = 0;
    StatusCode rc = gpt_check_one(disk, total, sector_size, 1, &h, &arr, &bytes);
    if (rc != STATUS_OK) {
        return rc;
    }
    if (h->my_lba != 1u || h->alternate_lba >= total || h->alternate_lba < 2u) {
        return STATUS_ERR_CORRUPT;
    }
    out->total_lbas = total;
    out->first_usable = h->first_usable_lba;
    out->last_usable = h->last_usable_lba;
    out->backup_lba = h->alternate_lba;

    uint32_t esz = h->size_of_partition_entry;
    uint32_t n = h->num_partition_entries;
    for (uint32_t i = 0; i < n; i++) {
        const uint8_t *e = arr + (uint64_t)i * esz;
        if (guid_zero(e)) {
            continue;
        }
        uint64_t a0 = rd64(e + 32), a1 = rd64(e + 40);
        if (a0 > a1 || a0 < out->first_usable || a1 > out->last_usable) {
            return STATUS_ERR_CORRUPT;
        }
        for (uint32_t j = 0; j < i; j++) {
            const uint8_t *o = arr + (uint64_t)j * esz;
            if (guid_zero(o)) {
                continue;
            }
            uint64_t b0 = rd64(o + 32), b1 = rd64(o + 40);
            if (a0 <= b1 && b0 <= a1) {
                return STATUS_ERR_CORRUPT;   /* overlapping partitions */
            }
        }
        if (out->recorded < DISC_MAX_PARTITIONS) {
            DiscPartition *p = &out->parts[out->recorded++];
            for (int k = 0; k < 16; k++) {
                p->type_guid[k] = e[k];
                p->unique_guid[k] = e[16 + k];
            }
            p->first_lba = a0;
            p->last_lba = a1;
            p->attributes = rd64(e + 48);
        }
        out->used_count++;
    }

    /* Backup header: valid, points back at LBA 1, and mirrors the primary. */
    const GptHeader *b = NULL;
    const uint8_t *barr = NULL;
    uint64_t bbytes = 0;
    if (gpt_check_one(disk, total, sector_size, h->alternate_lba, &b, &barr, &bbytes) == STATUS_OK &&
        b->my_lba == h->alternate_lba && b->alternate_lba == 1u &&
        b->first_usable_lba == h->first_usable_lba && b->last_usable_lba == h->last_usable_lba &&
        b->num_partition_entries == n && b->size_of_partition_entry == esz &&
        b->partition_entry_array_crc32 == h->partition_entry_array_crc32) {
        bool same_guid = true;
        for (int k = 0; k < 16; k++) {
            same_guid = same_guid && b->disk_guid[k] == h->disk_guid[k];
        }
        out->backup_ok = same_guid;
    }
    return STATUS_OK;
}
