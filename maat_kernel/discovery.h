/* discovery.h — runtime platform discovery: PCI, ACPI and GPT.
 *
 * Zero heap, bounded loops, every table checksummed and length-checked before
 * use. Physical memory is reached only through a DiscPhysView window, so a
 * pointer from firmware outside the window is rejected rather than faulting.
 * PCI configuration access goes through caller-supplied accessors, so the same
 * code runs against port I/O in the kernel and a mock in host tests.
 */
#ifndef MAAT_DISCOVERY_H
#define MAAT_DISCOVERY_H

#include "storage_and_elf.h"

#define DISC_MAX_PCI_FUNCS   48u
#define DISC_MAX_ECAM        4u
#define DISC_MAX_IOAPICS     4u
#define DISC_MAX_TABLES      32u
#define DISC_MAX_PARTITIONS  16u
#define DISC_ACPI_MAX_TABLE  (1u << 20)   /* reject any SDT claiming > 1 MiB */
#define DISC_GPT_MAX_ENTRIES 1024u

/* ---------------- Physical memory window ---------------- */
typedef struct {
    const uint8_t *virt;   /* virtual address of phys_base */
    uint64_t phys_base;
    uint64_t size;         /* bytes; phys range is [phys_base, phys_base + size) */
} DiscPhysView;

/* Pointer to [pa, pa + len) or NULL if any byte lies outside the window. */
const uint8_t *disc_phys(const DiscPhysView *v, uint64_t pa, uint64_t len);

/* ---------------- PCI ---------------- */
typedef uint32_t (*DiscPciRead32)(void *ctx, uint8_t bus, uint8_t dev, uint8_t fn, uint8_t off);
typedef void (*DiscPciWrite32)(void *ctx, uint8_t bus, uint8_t dev, uint8_t fn, uint8_t off,
                               uint32_t val);

typedef struct {
    DiscPciRead32 read32;
    DiscPciWrite32 write32;   /* used only for BAR sizing; restores every value it touches */
    void *ctx;
} DiscPciAccess;

typedef enum {
    DISC_STORAGE_NONE = 0,
    DISC_STORAGE_AHCI = 1,   /* class 01:06:01, ABAR = BAR5 */
    DISC_STORAGE_NVME = 2    /* class 01:08:02, BAR0 (64-bit) */
} DiscStorageKind;

typedef struct {
    uint8_t bus, dev, fn;
    uint8_t class_code, subclass, prog_if;
    uint8_t header_type;      /* bit 7 cleared */
    uint8_t storage_kind;     /* DiscStorageKind */
    uint16_t vendor_id, device_id;
    uint64_t mmio_base;       /* storage devices: decoded MMIO BAR, else 0 */
    uint64_t mmio_size;       /* storage devices: sized BAR length, else 0 */
    bool mmio_64bit;
} DiscPciFunc;

typedef struct {
    uint32_t count;           /* functions recorded */
    uint32_t total_seen;      /* functions present, including any past the table */
    uint32_t storage_count;
    DiscPciFunc funcs[DISC_MAX_PCI_FUNCS];
} DiscPciInfo;

/* Port-I/O accessors (0xCF8/0xCFC). Kernel only. */
uint32_t disc_pci_port_read32(void *ctx, uint8_t bus, uint8_t dev, uint8_t fn, uint8_t off);
void disc_pci_port_write32(void *ctx, uint8_t bus, uint8_t dev, uint8_t fn, uint8_t off,
                           uint32_t val);

/* Brute-force scan of buses 0..max_bus. Sizes the storage BARs with memory
 * decode disabled for the duration and restores BAR and command register. */
StatusCode disc_pci_scan(const DiscPciAccess *pci, uint8_t max_bus, DiscPciInfo *out);

/* ---------------- ACPI ---------------- */
typedef struct {
    uint64_t base;
    uint16_t segment;
    uint8_t start_bus, end_bus;
} DiscEcam;

typedef struct {
    uint64_t base;
    uint32_t gsi_base;
    uint8_t id;
} DiscIoApic;

typedef struct {
    uint64_t rsdp_phys;
    uint8_t revision;
    bool used_xsdt;
    uint32_t table_count;                /* SDTs that passed length and checksum */
    uint32_t bad_tables;                 /* SDT pointers rejected (window, length, checksum) */
    char tables[DISC_MAX_TABLES][5];     /* NUL-terminated signatures */

    bool has_madt;
    uint64_t lapic_base;                 /* MADT field, or the type-5 64-bit override */
    uint32_t cpu_count;                  /* enabled or online-capable local APICs */
    uint32_t ioapic_count;
    DiscIoApic ioapics[DISC_MAX_IOAPICS];
    uint32_t irq_overrides;

    bool has_hpet;
    uint64_t hpet_base;

    uint32_t ecam_count;
    DiscEcam ecam[DISC_MAX_ECAM];
} DiscAcpiInfo;

/* Search the Multiboot 2 tags (15 = ACPI 2.0+, preferred; 14 = ACPI 1.0) for an
 * RSDP copy (the tags hold the RSDP bytes themselves, not a pointer).
 * Returns the physical address of the copy inside the info block, or 0. */
uint64_t disc_rsdp_from_mb2(const DiscPhysView *v, uint64_t mb2_info_phys);

/* BIOS search: first KiB of the EBDA (segment at 0x40E), then 0xE0000-0xFFFFF. */
uint64_t disc_rsdp_scan_bios(const DiscPhysView *v);

StatusCode disc_acpi_parse(const DiscPhysView *v, uint64_t rsdp_phys, DiscAcpiInfo *out);

/* ---------------- GPT ---------------- */
typedef struct {
    uint8_t type_guid[16];
    uint8_t unique_guid[16];
    uint64_t first_lba, last_lba;
    uint64_t attributes;
} DiscPartition;

typedef struct {
    uint64_t total_lbas;
    uint64_t first_usable, last_usable;
    uint64_t backup_lba;
    bool backup_ok;              /* backup header valid and mirrors the primary */
    uint32_t used_count;         /* non-empty entries */
    uint32_t recorded;           /* entries copied into parts[] */
    DiscPartition parts[DISC_MAX_PARTITIONS];
} DiscGptInfo;

/* Parse a whole disk image in memory: primary header at LBA 1, entry array CRC,
 * every used entry within the usable range, no two partitions overlapping, and
 * the backup header checked if the image is long enough to hold it. */
StatusCode disc_gpt_parse(const uint8_t *disk, uint64_t disk_len, uint32_t sector_size,
                          DiscGptInfo *out);

#endif /* MAAT_DISCOVERY_H */
