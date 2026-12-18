/* hw_spec.h — Freestanding C hardware definitions, invariants, and barriers */
#ifndef MAAT_HW_SPEC_H
#define MAAT_HW_SPEC_H

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>

#define PACKED __attribute__((packed))
#define ALIGNED(x) __attribute__((aligned(x)))

/* Compile-time layout assertions (C11/GCC freestanding) */
#define STATIC_ASSERT(cond, msg) _Static_assert((cond), msg)

/* Memory barriers for MMIO, descriptor rings, and DMA visibility */
static inline void barrier_mfence(void) {
    __asm__ __volatile__("mfence" ::: "memory");
}
static inline void barrier_lfence(void) {
    __asm__ __volatile__("lfence" ::: "memory");
}
static inline void barrier_sfence(void) {
    __asm__ __volatile__("sfence" ::: "memory");
}

static inline uint64_t rdtscp_cycles(uint32_t *aux_out) {
    uint32_t lo, hi, aux;
    __asm__ __volatile__("rdtscp" : "=a"(lo), "=d"(hi), "=c"(aux) :: "memory");
    if (aux_out) {
        *aux_out = aux;
    }
    return ((uint64_t)hi << 32) | (uint64_t)lo;
}

static inline void invlpg_addr(uint64_t virt) {
    __asm__ __volatile__("invlpg (%0)" :: "r"(virt) : "memory");
}

static inline void outb_port(uint16_t port, uint8_t val) {
    __asm__ __volatile__("outb %0, %1" :: "a"(val), "Nd"(port) : "memory");
}

static inline uint8_t inb_port(uint16_t port) {
    uint8_t ret;
    __asm__ __volatile__("inb %1, %0" : "=a"(ret) : "Nd"(port) : "memory");
    return ret;
}

static inline void outl_port(uint16_t port, uint32_t val) {
    __asm__ __volatile__("outl %0, %1" :: "a"(val), "Nd"(port) : "memory");
}

static inline uint32_t inl_port(uint16_t port) {
    uint32_t ret;
    __asm__ __volatile__("inl %1, %0" : "=a"(ret) : "Nd"(port) : "memory");
    return ret;
}

static inline void mmio_write32(volatile uint32_t *addr, uint32_t val) {
    barrier_sfence();
    *addr = val;
    barrier_mfence();
}

static inline uint32_t mmio_read32(const volatile uint32_t *addr) {
    barrier_lfence();
    return *addr;
}

/* ---------------- Layer 2: IDT Entry (x86_64) ---------------- */
typedef struct PACKED {
    uint16_t offset_low;
    uint16_t selector;
    uint8_t  ist;        /* bits 0..2: IST index (0 or 1..7) */
    uint8_t  type_attr;  /* 0x8E = interrupt gate, DPL=0, P=1 */
    uint16_t offset_mid;
    uint32_t offset_high;
    uint32_t reserved;
} IdtEntry64;
STATIC_ASSERT(sizeof(IdtEntry64) == 16, "IdtEntry64 must be 16 bytes");

/* ---------------- Layer 3: AHCI / SATA Structures ---------------- */
#define AHCI_SATA_SIG_ATA      0x00000101u
#define AHCI_CMD_READ_DMA_EXT  0x25u
#define AHCI_CMD_WRITE_DMA_EXT 0x35u
#define AHCI_FIS_TYPE_REG_H2D  0x27u

typedef struct PACKED {
    uint8_t  cfl_dw_b_p_r_c_pmp; /* bits 0..4: CFL (in dwords), bit 7: C (1=write) */
    uint8_t  flags;              /* bit 0: PRDTL present, bit 6: Clear busy on R_OK */
    uint16_t prdtl;              /* PRDT entry count */
    volatile uint32_t prdbc;     /* PRD byte count transferred */
    uint32_t ctba;               /* Command table base address low (128B aligned) */
    uint32_t ctbau;              /* Command table base address high */
    uint32_t reserved[4];
} HbaCmdHeader;
STATIC_ASSERT(sizeof(HbaCmdHeader) == 32, "HbaCmdHeader must be 32 bytes");

typedef struct PACKED {
    uint32_t dba;                /* Data base address low (2B aligned) */
    uint32_t dbau;               /* Data base address high */
    uint32_t reserved;
    uint32_t dbc_i;              /* bits 0..21: byte count - 1 (max 4MiB-1); bit 31: I */
} HbaPrdtEntry;
STATIC_ASSERT(sizeof(HbaPrdtEntry) == 16, "HbaPrdtEntry must be 16 bytes");

typedef struct PACKED {
    uint8_t  fis_type;           /* 0x27 Register H2D */
    uint8_t  pm_port_c;          /* bit 7: 1 = command register, 0 = control */
    uint8_t  command;            /* ATA command (0x25 / 0x35) */
    uint8_t  feature_low;
    uint8_t  lba0;
    uint8_t  lba1;
    uint8_t  lba2;
    uint8_t  device;             /* bit 6: LBA mode (0x40) */
    uint8_t  lba3;
    uint8_t  lba4;
    uint8_t  lba5;
    uint8_t  feature_high;
    uint16_t count;              /* Sector count */
    uint8_t  icc;
    uint8_t  control;
    uint8_t  reserved[4];
} FisRegH2D;
STATIC_ASSERT(sizeof(FisRegH2D) == 20, "FisRegH2D must be 20 bytes");

typedef struct PACKED ALIGNED(128) {
    uint8_t      cfis[64];
    uint8_t      acmd[16];
    uint8_t      reserved[48];
    HbaPrdtEntry prdt[1];        /* Variable length in real allocation; >= 1 entry */
} HbaCmdTable;
STATIC_ASSERT(offsetof(HbaCmdTable, acmd) == 64, "ACMD must start at offset 64");
STATIC_ASSERT(offsetof(HbaCmdTable, prdt) == 128, "PRDT must start at offset 128");

/* ---------------- Layer 3: NVMe Queue & PRP Structures ---------------- */
#define NVME_OPC_WRITE 0x01u
#define NVME_OPC_READ  0x02u

typedef struct PACKED {
    uint8_t  opc;                /* Opcode */
    uint8_t  fuse_psdt;          /* Fuse [1:0], PSDT [7:6] (0 = PRP) */
    uint16_t cid;                /* Command Identifier */
    uint32_t nsid;               /* Namespace ID */
    uint64_t rsvd2;
    uint64_t mptr;               /* Metadata pointer */
    uint64_t prp1;               /* PRP Entry 1 */
    uint64_t prp2;               /* PRP Entry 2 or PRP list pointer */
    uint64_t slba;               /* Starting LBA */
    uint16_t nlb;                /* Number of Logical Blocks (0-based) */
    uint16_t control;
    uint32_t dsmgmt;
    uint32_t ref;
    uint16_t appt;
    uint16_t appti;
} NvmeSqe;
STATIC_ASSERT(sizeof(NvmeSqe) == 64, "NvmeSqe must be 64 bytes");

typedef struct PACKED {
    uint32_t dw0;
    uint32_t rsvd;
    uint16_t sq_head;
    uint16_t sq_id;
    uint16_t cid;
    uint16_t status;             /* bit 0: Phase Tag; bits 15:1: Status Code */
} NvmeCqe;
STATIC_ASSERT(sizeof(NvmeCqe) == 16, "NvmeCqe must be 16 bytes");

/* ---------------- Layer 3: GPT Header (LBA 1) ---------------- */
typedef struct PACKED {
    uint8_t  signature[8];       /* "EFI PART" = 0x5452415020494645ULL */
    uint32_t revision;
    uint32_t header_size;
    uint32_t header_crc32;
    uint32_t reserved;
    uint64_t my_lba;
    uint64_t alternate_lba;
    uint64_t first_usable_lba;
    uint64_t last_usable_lba;
    uint8_t  disk_guid[16];
    uint64_t partition_entry_lba;
    uint32_t num_partition_entries;
    uint32_t size_of_partition_entry;
    uint32_t partition_entry_array_crc32;
} GptHeader;
STATIC_ASSERT(sizeof(GptHeader) == 92, "GptHeader must be 92 bytes");

/* ---------------- Layer 4: ELF64 Header & Program Header ---------------- */
#define ELF_MAGIC_0  0x7Fu
#define ELF_MAGIC_1  'E'
#define ELF_MAGIC_2  'L'
#define ELF_MAGIC_3  'F'
#define PT_LOAD_TYPE 1u
#define PF_X_FLAG    (1u << 0)
#define PF_W_FLAG    (1u << 1)
#define PF_R_FLAG    (1u << 2)

typedef struct PACKED {
    uint8_t  e_ident[16];
    uint16_t e_type;
    uint16_t e_machine;
    uint32_t e_version;
    uint64_t e_entry;
    uint64_t e_phoff;
    uint64_t e_shoff;
    uint32_t e_flags;
    uint16_t e_ehsize;
    uint16_t e_phentsize;
    uint16_t e_phnum;
    uint16_t e_shentsize;
    uint16_t e_shnum;
    uint16_t e_shstrndx;
} Elf64_Ehdr;
STATIC_ASSERT(sizeof(Elf64_Ehdr) == 64, "Elf64_Ehdr must be 64 bytes");

typedef struct PACKED {
    uint32_t p_type;
    uint32_t p_flags;
    uint64_t p_offset;
    uint64_t p_vaddr;
    uint64_t p_paddr;
    uint64_t p_filesz;
    uint64_t p_memsz;
    uint64_t p_align;
} Elf64_Phdr;
STATIC_ASSERT(sizeof(Elf64_Phdr) == 56, "Elf64_Phdr must be 56 bytes");

#endif /* MAAT_HW_SPEC_H */
