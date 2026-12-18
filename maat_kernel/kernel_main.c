/* kernel_main.c — Stage-1 boot self-test.
 *
 * Built with -mgeneral-regs-only: the exception handlers here use GCC's
 * interrupt attribute, which saves only general registers, so nothing in this
 * file (or reachable from a handler) may touch SSE/x87 state.
 *
 * Reports over COM1 and, under QEMU, exits through the isa-debug-exit device
 * at port 0xF4: code 0x10 (QEMU status 33) = all checks passed, 0x11 (35) =
 * a check failed or an unexpected exception was taken.
 */
#include "storage_and_elf.h"
#include "ipc_cap.h"
#include "discovery.h"
#include "vmm_wx.h"
#include "pmm.h"
#include "ahci.h"
#include "nvme.h"
#include "blkdev.h"
#include "elf_load.h"
#include "apic.h"

#define COM1             0x3F8u
#define DEBUG_EXIT_PORT  0xF4u
#define EXIT_PASS        0x10u
#define EXIT_FAIL        0x11u
#define HHDM_BASE        0xFFFF800000000000ULL

#define MB1_BOOT_MAGIC   0x2BADB002u
#define MB2_BOOT_MAGIC   0x36D76289u

#define MSR_EFER         0xC0000080u
#define MSR_APIC_BASE    0x1Bu
#define EFER_LME         (1ULL << 8)
#define EFER_LMA         (1ULL << 10)
#define EFER_NXE         (1ULL << 11)
#define CR0_PG           (1ULL << 31)
#define CR0_WP           (1ULL << 16)
#define CR0_EM           (1ULL << 2)
#define CR4_PAE          (1ULL << 5)
#define CR4_OSFXSR       (1ULL << 9)

#define PF_ERR_P         (1ULL << 0)
#define PF_ERR_W         (1ULL << 1)
#define PF_ERR_ID        (1ULL << 4)

typedef struct {
    uint64_t rip;
    uint64_t cs;
    uint64_t rflags;
    uint64_t rsp;
    uint64_t ss;
} InterruptFrame;

typedef struct PACKED {
    uint32_t reserved0;
    uint64_t rsp[3];
    uint64_t reserved1;
    uint64_t ist[7];
    uint64_t reserved2;
    uint16_t reserved3;
    uint16_t iopb_offset;
} Tss64;
STATIC_ASSERT(sizeof(Tss64) == 104, "Tss64 must be 104 bytes");

typedef struct PACKED {
    uint32_t flags;
    uint32_t mem_lower;
    uint32_t mem_upper;
} Mb1InfoHead;

typedef struct PACKED {
    uint16_t limit;
    uint64_t base;
} DescriptorPtr;

extern Tss64 tss64;
extern uint8_t __text_start[];
extern uint8_t __text_end[];
extern uint8_t __rodata_start[];
extern uint8_t __rodata_end[];
extern uint8_t _kernel_start[];
extern uint8_t _kernel_end[];

void kernel_main(uint64_t magic, uint64_t info);

/* Recovery address for an expected fault; read and written by inline asm. */
volatile uint64_t g_recover_rip;

static volatile uint64_t g_pf_count;
static volatile uint64_t g_last_pf_err;
static volatile uint64_t g_last_pf_cr2;
static volatile int g_expect_exec_fault;

static ALIGNED(16) IdtEntry64 g_idt[256];
static ALIGNED(16) uint8_t g_df_stack[8192];
static unsigned g_failures;

/* One `ret` instruction placed in .data, which is mapped NX. */
static ALIGNED(16) uint8_t g_exec_probe[16] = { 0xC3 };
static volatile uint32_t g_hhdm_sentinel = 0xC0FFEE11u;

/* ---------------- Serial (COM1, 115200 8N1) ---------------- */
static void serial_init(void) {
    outb_port(COM1 + 1, 0x00); /* disable interrupts */
    outb_port(COM1 + 3, 0x80); /* DLAB on */
    outb_port(COM1 + 0, 0x01); /* divisor 1 = 115200 */
    outb_port(COM1 + 1, 0x00);
    outb_port(COM1 + 3, 0x03); /* 8N1, DLAB off */
    outb_port(COM1 + 2, 0xC7); /* FIFO on, clear, 14-byte threshold */
    outb_port(COM1 + 4, 0x03); /* DTR + RTS */
}

static void serial_putc(char c) {
    for (uint32_t spin = 0; spin < 100000u; spin++) {
        if (inb_port(COM1 + 5) & 0x20u) {
            break;
        }
    }
    outb_port(COM1, (uint8_t)c);
}

static void serial_puts(const char *s) {
    while (*s) {
        if (*s == '\n') {
            serial_putc('\r');
        }
        serial_putc(*s++);
    }
}

static void serial_hex(uint64_t v) {
    static const char digits[] = "0123456789abcdef";
    serial_puts("0x");
    for (int shift = 60; shift >= 0; shift -= 4) {
        serial_putc(digits[(v >> shift) & 0xFu]);
    }
}

static void halt_forever(void) __attribute__((noreturn));
static void halt_forever(void) {
    for (;;) {
        __asm__ __volatile__("cli; hlt");
    }
}

static void qemu_exit(uint8_t code) __attribute__((noreturn));
static void qemu_exit(uint8_t code) {
    outb_port(DEBUG_EXIT_PORT, code);
    halt_forever(); /* real hardware, or no debug-exit device */
}

static void check(bool ok, const char *name) {
    serial_puts(ok ? "[PASS] " : "[FAIL] ");
    serial_puts(name);
    serial_puts("\n");
    if (!ok) {
        g_failures++;
    }
}

/* ---------------- Control registers ---------------- */
static uint64_t read_cr0(void) {
    uint64_t v;
    __asm__ __volatile__("mov %%cr0, %0" : "=r"(v));
    return v;
}

static uint64_t read_cr3(void) {
    uint64_t v;
    __asm__ __volatile__("mov %%cr3, %0" : "=r"(v));
    return v;
}

static uint64_t read_cr2(void) {
    uint64_t v;
    __asm__ __volatile__("mov %%cr2, %0" : "=r"(v));
    return v;
}

static uint64_t read_cr4(void) {
    uint64_t v;
    __asm__ __volatile__("mov %%cr4, %0" : "=r"(v));
    return v;
}

static uint64_t rdmsr(uint32_t msr) {
    uint32_t lo, hi;
    __asm__ __volatile__("rdmsr" : "=a"(lo), "=d"(hi) : "c"(msr));
    return ((uint64_t)hi << 32) | lo;
}

static void wrmsr(uint32_t msr, uint64_t v) {
    __asm__ __volatile__("wrmsr" :: "c"(msr), "a"((uint32_t)v), "d"((uint32_t)(v >> 32)) : "memory");
}

static uint16_t read_tr(void) {
    uint16_t sel;
    __asm__ __volatile__("str %0" : "=r"(sel));
    return sel;
}

static uint32_t read_mxcsr(void) {
    uint32_t v;
    __asm__ __volatile__("stmxcsr %0" : "=m"(v));
    return v;
}

/* ---------------- Exceptions ---------------- */
static void fatal(const char *what, const InterruptFrame *f, uint64_t err) __attribute__((noreturn));
static void fatal(const char *what, const InterruptFrame *f, uint64_t err) {
    serial_puts("\n[FATAL] unexpected ");
    serial_puts(what);
    serial_puts(" rip=");
    serial_hex(f->rip);
    serial_puts(" err=");
    serial_hex(err);
    serial_puts(" cr2=");
    serial_hex(read_cr2());
    serial_puts("\n");
    qemu_exit(EXIT_FAIL);
}

__attribute__((interrupt)) static void isr_page_fault(InterruptFrame *f, unsigned long err) {
    uint64_t cr2 = read_cr2();
    g_last_pf_err = err;
    g_last_pf_cr2 = cr2;
    g_pf_count = g_pf_count + 1;

    /* GCC treats the interrupt frame like dead incoming arguments and drops
     * plain stores to it, so frame edits must go through a volatile pointer. */
    volatile InterruptFrame *vf = f;
    if (g_recover_rip != 0) {
        /* Expected data-access fault from a probe: resume at its label */
        vf->rip = g_recover_rip;
        g_recover_rip = 0;
        return;
    }
    if (g_expect_exec_fault && cr2 == vf->rip) {
        /* Expected instruction-fetch fault after a `call`: emulate `ret` */
        g_expect_exec_fault = 0;
        vf->rip = *(const uint64_t *)(uintptr_t)vf->rsp;
        vf->rsp = vf->rsp + 8;
        return;
    }
    fatal("#PF", f, err);
}

__attribute__((interrupt)) static void isr_double_fault(InterruptFrame *f, unsigned long err) {
    fatal("#DF", f, err);
}

__attribute__((interrupt)) static void isr_exc_err(InterruptFrame *f, unsigned long err) {
    fatal("exception (with error code)", f, err);
}

__attribute__((interrupt)) static void isr_exc_noerr(InterruptFrame *f) {
    fatal("exception", f, 0);
}

/* ---- Device interrupts: LAPIC timer, spurious, stray 8259 vectors ---- */
#define VEC_TIMER     0x40u
#define VEC_ONESHOT   0x41u
#define VEC_SPURIOUS  0xFFu

static Lapic g_lapic;
static volatile uint64_t g_ticks;           /* periodic timer interrupts */
static volatile uint64_t g_oneshot_hits;
static volatile uint64_t g_apic_spurious;
static volatile uint64_t g_pic_stray;

__attribute__((interrupt)) static void isr_timer(InterruptFrame *f) {
    (void)f;
    g_ticks = g_ticks + 1;
    lapic_eoi(&g_lapic);
}

__attribute__((interrupt)) static void isr_oneshot(InterruptFrame *f) {
    (void)f;
    g_oneshot_hits = g_oneshot_hits + 1;
    lapic_eoi(&g_lapic);
}

/* The APIC's spurious vector: no EOI (SDM 10.9). */
__attribute__((interrupt)) static void isr_apic_spurious(InterruptFrame *f) {
    (void)f;
    g_apic_spurious = g_apic_spurious + 1;
}

/* Remapped 8259 vectors. Every line is masked, so only spurious IRQ7/IRQ15
 * can arrive, and those take no EOI either. Counted and reported. */
__attribute__((interrupt)) static void isr_pic_stray(InterruptFrame *f) {
    (void)f;
    g_pic_stray = g_pic_stray + 1;
}

static void idt_set(unsigned vec, void *handler, uint8_t ist) {
    uint64_t addr = (uint64_t)(uintptr_t)handler;
    IdtEntry64 *e = &g_idt[vec];
    e->offset_low = (uint16_t)addr;
    e->selector = 0x08;
    e->ist = ist;
    e->type_attr = 0x8E; /* present, DPL 0, 64-bit interrupt gate */
    e->offset_mid = (uint16_t)(addr >> 16);
    e->offset_high = (uint32_t)(addr >> 32);
    e->reserved = 0;
}

static void idt_install(void) {
    for (unsigned v = 0; v < 32; v++) {
        bool has_err = (v == 8 || v == 10 || v == 11 || v == 12 || v == 13 ||
                        v == 14 || v == 17 || v == 21 || v == 29 || v == 30);
        idt_set(v, has_err ? (void *)isr_exc_err : (void *)isr_exc_noerr, 0);
    }
    idt_set(14, (void *)isr_page_fault, 0);
    idt_set(8, (void *)isr_double_fault, 1); /* #DF on its own stack (IST1) */
    for (unsigned v = PIC_VECTOR_BASE; v < PIC_VECTOR_BASE + 16u; v++) {
        idt_set(v, (void *)isr_pic_stray, 0);
    }
    idt_set(VEC_TIMER, (void *)isr_timer, 0);
    idt_set(VEC_ONESHOT, (void *)isr_oneshot, 0);
    idt_set(VEC_SPURIOUS, (void *)isr_apic_spurious, 0);

    tss64.ist[0] = (uint64_t)(uintptr_t)(g_df_stack + sizeof(g_df_stack));

    DescriptorPtr idtr = { .limit = sizeof(g_idt) - 1, .base = (uint64_t)(uintptr_t)g_idt };
    __asm__ __volatile__("lidt %0" :: "m"(idtr) : "memory");
}

/* ---------------- Fault probes ---------------- */
/* Reads a byte and writes it back unchanged; faults if the page is read-only. */
static void probe_write(volatile uint8_t *p) {
    __asm__ __volatile__(
        "leaq 1f(%%rip), %%rax\n\t"
        "movq %%rax, g_recover_rip(%%rip)\n\t"
        "movb (%0), %%cl\n\t"
        "movb %%cl, (%0)\n\t"
        "1:\n\t"
        "movq $0, g_recover_rip(%%rip)\n\t"
        :: "r"(p) : "rax", "rcx", "memory");
}

static void probe_read(volatile const uint8_t *p) {
    __asm__ __volatile__(
        "leaq 1f(%%rip), %%rax\n\t"
        "movq %%rax, g_recover_rip(%%rip)\n\t"
        "movb (%0), %%cl\n\t"
        "1:\n\t"
        "movq $0, g_recover_rip(%%rip)\n\t"
        :: "r"(p) : "rax", "rcx", "memory");
}

static void probe_exec(void *code) {
    g_expect_exec_fault = 1;
    void (*fn)(void) = (void (*)(void))(uintptr_t)code;
    fn();
    g_expect_exec_fault = 0;
}

/* ---------------- vmm_wx: live page mapping under the CPU's own checks ---------------- */
#define VMM_POOL_FRAMES 8u
static ALIGNED(4096) uint8_t g_vmm_frames[VMM_POOL_FRAMES][4096];
static bool g_vmm_used[VMM_POOL_FRAMES];
static unsigned g_vmm_live;

/* The kernel image is loaded at its link address, so a BSS frame's physical
 * address equals its virtual address. */
static uint64_t vmm_pool_alloc(void *ctx) {
    (void)ctx;
    for (unsigned i = 0; i < VMM_POOL_FRAMES; i++) {
        if (!g_vmm_used[i]) {
            g_vmm_used[i] = true;
            g_vmm_live++;
            return (uint64_t)(uintptr_t)g_vmm_frames[i];
        }
    }
    return 0;
}

static void vmm_pool_free(void *ctx, uint64_t pa) {
    (void)ctx;
    for (unsigned i = 0; i < VMM_POOL_FRAMES; i++) {
        if (pa == (uint64_t)(uintptr_t)g_vmm_frames[i] && g_vmm_used[i]) {
            g_vmm_used[i] = false;
            g_vmm_live--;
            return;
        }
    }
}

static void run_vmm_checks(void) {
    const VmmSpace s = { read_cr3() & VMM_ADDR_MASK, HHDM_BASE, vmm_pool_alloc, vmm_pool_free,
                         invlpg_addr, NULL };
    const uint64_t base = 0xFFFFC00000010000ULL;   /* PML4[384]: unused by boot.asm */
    uint64_t data_pa = vmm_pool_alloc(NULL);
    uint64_t code_pa = vmm_pool_alloc(NULL);
    volatile uint8_t *data_alias = (volatile uint8_t *)(uintptr_t)(HHDM_BASE + data_pa);
    volatile uint8_t *code_alias = (volatile uint8_t *)(uintptr_t)(HHDM_BASE + code_pa);
    code_alias[0] = 0xC3;   /* ret */

    StatusCode rc = vmm_map_4k(&s, base, data_pa, VMM_PROT_W);
    volatile uint32_t *data_va = (volatile uint32_t *)(uintptr_t)base;
    if (rc == STATUS_OK) {
        *data_va = 0x5A5AA5A5u;
    }
    check(rc == STATUS_OK && g_vmm_live == 5 && data_alias[0] == 0xA5 && data_alias[3] == 0x5A,
          "vmm: RW page in fresh PML4 slot writes through to its frame");
    check(vmm_map_4k(&s, base, code_pa, VMM_PROT_W) == STATUS_ERR_MAP,
          "vmm: remapping a live page refused");
    check(vmm_map_4k(&s, base + 0x5000, code_pa, VMM_PROT_W | VMM_PROT_X) == STATUS_ERR_PERM,
          "vmm: W+X mapping refused");
    check(vmm_map_4k(&s, 0x400000u, data_pa, VMM_PROT_W) == STATUS_ERR_MAP,
          "vmm: mapping inside a boot 2 MiB page refused (no split)");

    uint64_t before = g_pf_count;
    rc = vmm_map_4k(&s, base + 0x1000, data_pa, VMM_PROT_R);
    if (rc == STATUS_OK) {
        probe_write((volatile uint8_t *)(uintptr_t)(base + 0x1000));
    }
    check(rc == STATUS_OK && g_pf_count == before + 1 &&
          (g_last_pf_err & (PF_ERR_P | PF_ERR_W)) == (PF_ERR_P | PF_ERR_W),
          "vmm: write to read-only mapping faults");

    before = g_pf_count;
    rc = vmm_map_4k(&s, base + 0x2000, code_pa, VMM_PROT_X);
    if (rc == STATUS_OK) {
        void (*fn)(void) = (void (*)(void))(uintptr_t)(base + 0x2000);
        fn();
    }
    check(rc == STATUS_OK && g_pf_count == before,
          "vmm: code runs from new RX page (no NX inherited from new tables)");

    before = g_pf_count;
    rc = vmm_map_4k(&s, base + 0x3000, code_pa, VMM_PROT_W);
    if (rc == STATUS_OK) {
        probe_exec((void *)(uintptr_t)(base + 0x3000));
    }
    check(rc == STATUS_OK && g_pf_count == before + 1 && (g_last_pf_err & PF_ERR_ID) != 0,
          "vmm: executing the same bytes through an RW alias faults (NX)");

    VmmInfo qi;
    check(vmm_query(&s, (uint64_t)(uintptr_t)kernel_main, &qi) == STATUS_OK && qi.page_size == 4096u &&
          qi.prot == VMM_PROT_X && qi.pa == (uint64_t)(uintptr_t)kernel_main,
          "vmm: query of kernel text = 4 KiB, R-X, identity");
    check(vmm_query(&s, HHDM_BASE + 0x200000u, &qi) == STATUS_OK && qi.page_size == 0x200000u &&
          qi.prot == VMM_PROT_W && qi.pa == 0x200000u,
          "vmm: query of direct map = 2 MiB, RW-, NX");

    bool unmapped = true;
    for (uint64_t off = 0; off < 0x4000u; off += 0x1000u) {
        unmapped = unmapped && vmm_unmap_4k(&s, base + off, NULL) == STATUS_OK;
    }
    const volatile uint64_t *pml4 = (const volatile uint64_t *)(uintptr_t)(HHDM_BASE + s.pml4_pa);
    check(unmapped && g_vmm_live == 2 && pml4[384] == 0 &&
          vmm_query(&s, base, &qi) == STATUS_ERR_MAP,
          "vmm: unmap frees every table it created, PML4 slot cleared");

    /* The CPU, not just the tables, must forget the mapping: the RW page at
     * `base` was written above, so a stale TLB entry would let this through. */
    before = g_pf_count;
    probe_write((volatile uint8_t *)(uintptr_t)base);
    check(g_pf_count == before + 1 && (g_last_pf_err & PF_ERR_P) == 0 && g_last_pf_cr2 == base,
          "vmm: access after unmap faults not-present (TLB flushed)");
    vmm_pool_free(NULL, data_pa);
    vmm_pool_free(NULL, code_pa);
}

/* ---------------- Runtime discovery: ACPI, PCI, GPT ---------------- */
static void serial_sig(const char *s) {
    for (int i = 0; i < 4 && s[i]; i++) {
        serial_putc(s[i]);
    }
}

static uint32_t mem_rd32(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}

/* First boot module [start, end) from Multiboot 1 (flags bit 3) or 2 (tag 3). */
static bool find_boot_module(const DiscPhysView *v, uint64_t magic, uint64_t info,
                             uint64_t *start, uint64_t *end) {
    if (magic == MB1_BOOT_MAGIC) {
        const uint8_t *mbi = disc_phys(v, info, 32);
        if (!mbi || !(mem_rd32(mbi) & (1u << 3)) || mem_rd32(mbi + 20) == 0) {
            return false;
        }
        const uint8_t *mod = disc_phys(v, mem_rd32(mbi + 24), 16);
        if (!mod) {
            return false;
        }
        *start = mem_rd32(mod);
        *end = mem_rd32(mod + 4);
        return *end > *start;
    }
    const uint8_t *head = disc_phys(v, info, 8);
    uint32_t total = head ? mem_rd32(head) : 0;
    const uint8_t *mb = (total >= 16u && total <= (1u << 20)) ? disc_phys(v, info, total) : NULL;
    if (!mb) {
        return false;
    }
    for (uint32_t off = 8; off + 8u <= total;) {
        uint32_t type = mem_rd32(mb + off), size = mem_rd32(mb + off + 4);
        if (type == 0 || size < 8u || size > total - off) {
            break;
        }
        if (type == 3 && size >= 16u) {
            *start = mem_rd32(mb + off + 8);
            *end = mem_rd32(mb + off + 12);
            return *end > *start;
        }
        off += (size + 7u) & ~7u;
    }
    return false;
}

static uint64_t g_rsdp;   /* kept for the PMM checks */
static DiscPciFunc g_ahci_fn;   /* first AHCI controller found by the PCI scan */
static bool g_have_ahci;
static DiscPciFunc g_nvme_fn;   /* first NVMe controller found by the PCI scan */
static bool g_have_nvme;

static void run_discovery(uint64_t magic, uint64_t info) {
    /* Window over the direct map. Page 0 is unmapped there too, so the window
     * starts at 0x1000: a read of the BIOS data area is refused, not a #PF. */
    const DiscPhysView v = { (const uint8_t *)(uintptr_t)(HHDM_BASE + 0x1000u), 0x1000u,
                             (1ULL << 32) - 0x1000u };

    /* ACPI */
    uint64_t rsdp = 0;
    const char *src = "none";
    if (magic == MB2_BOOT_MAGIC) {
        rsdp = disc_rsdp_from_mb2(&v, info);
        src = "multiboot2 tag";
    }
    if (!rsdp) {
        rsdp = disc_rsdp_scan_bios(&v);
        src = "BIOS scan";
    }
    g_rsdp = rsdp;
    check(rsdp != 0, "ACPI RSDP located");
    serial_puts("       RSDP via ");
    serial_puts(src);
    serial_puts(" at ");
    serial_hex(rsdp);
    serial_puts("\n");

    static DiscAcpiInfo acpi;
    StatusCode st = disc_acpi_parse(&v, rsdp, &acpi);
    check(st == STATUS_OK && acpi.table_count > 0 && acpi.bad_tables == 0,
          "ACPI root table and every SDT pass length + checksum");
    serial_puts("       ACPI rev ");
    serial_hex(acpi.revision);
    serial_puts(acpi.used_xsdt ? " XSDT:" : " RSDT:");
    for (uint32_t i = 0; i < acpi.table_count && i < DISC_MAX_TABLES; i++) {
        serial_putc(' ');
        serial_sig(acpi.tables[i]);
    }
    serial_puts("\n");

    uint64_t apic_msr = rdmsr(MSR_APIC_BASE) & 0x000FFFFFFFFFF000ULL;
    check(acpi.has_madt && acpi.lapic_base == apic_msr, "MADT LAPIC base == IA32_APIC_BASE MSR");
    check(acpi.cpu_count >= 1 && acpi.ioapic_count >= 1, "MADT lists >= 1 CPU and >= 1 IOAPIC");
    serial_puts("       DISC_LAPIC=");
    serial_hex(acpi.lapic_base);
    serial_puts(" CPUs=");
    serial_hex(acpi.cpu_count);
    for (uint32_t i = 0; i < acpi.ioapic_count && i < DISC_MAX_IOAPICS; i++) {
        serial_puts(" IOAPIC=");
        serial_hex(acpi.ioapics[i].base);
    }
    serial_puts("\n");
    if (acpi.has_hpet) {
        serial_puts("       DISC_HPET=");
        serial_hex(acpi.hpet_base);
        serial_puts("\n");
    }
    for (uint32_t i = 0; i < acpi.ecam_count && i < DISC_MAX_ECAM; i++) {
        check((acpi.ecam[i].base & 0xFFFFFu) == 0 && acpi.ecam[i].start_bus <= acpi.ecam[i].end_bus,
              "MCFG ECAM window 1 MiB aligned, bus range ordered");
        serial_puts("       DISC_ECAM=");
        serial_hex(acpi.ecam[i].base);
        serial_puts(" buses ");
        serial_hex(acpi.ecam[i].start_bus);
        serial_puts("-");
        serial_hex(acpi.ecam[i].end_bus);
        serial_puts("\n");
    }

    /* PCI */
    static DiscPciInfo pci;
    const DiscPciAccess acc = { disc_pci_port_read32, disc_pci_port_write32, NULL };
    st = disc_pci_scan(&acc, 255, &pci);
    check(st == STATUS_OK && pci.count >= 1 && pci.funcs[0].bus == 0 && pci.funcs[0].dev == 0 &&
          pci.funcs[0].class_code == 0x06u && pci.funcs[0].subclass == 0x00u,
          "PCI scan finds host bridge at 00:00.0");
    bool bars_ok = true;
    for (uint32_t i = 0; i < pci.count; i++) {
        const DiscPciFunc *f = &pci.funcs[i];
        serial_puts("       PCI ");
        serial_hex(f->bus);
        serial_puts(":");
        serial_hex(f->dev);
        serial_puts(".");
        serial_hex(f->fn);
        serial_puts(" id=");
        serial_hex(((uint32_t)f->vendor_id << 16) | f->device_id);
        serial_puts(" class=");
        serial_hex(((uint32_t)f->class_code << 16) | ((uint32_t)f->subclass << 8) | f->prog_if);
        if (f->storage_kind == DISC_STORAGE_NVME && !g_have_nvme) {
            g_nvme_fn = *f;
            g_have_nvme = true;
        }
        if (f->storage_kind == DISC_STORAGE_AHCI && !g_have_ahci) {
            g_ahci_fn = *f;
            g_have_ahci = true;
        }
        if (f->storage_kind != DISC_STORAGE_NONE) {
            serial_puts(f->storage_kind == DISC_STORAGE_NVME ? " DISC_NVMe" : " DISC_AHCI");
            serial_puts(" bar=");
            serial_hex(f->mmio_base);
            serial_puts(" size=");
            serial_hex(f->mmio_size);
            uint64_t sz = f->mmio_size;
            if (f->mmio_base == 0 || sz < 0x1000u || (sz & (sz - 1u)) != 0 ||
                (f->mmio_base & (sz - 1u)) != 0) {
                bars_ok = false;
            }
        }
        serial_puts("\n");
    }
    check(bars_ok, "storage BARs assigned, power-of-two sized, naturally aligned");

    /* GPT, from a disk image passed as the first boot module */
    uint64_t ms = 0, me = 0;
    if (find_boot_module(&v, magic, info, &ms, &me)) {
        const uint8_t *img = disc_phys(&v, ms, me - ms);
        static DiscGptInfo gpt;
        st = img ? disc_gpt_parse(img, me - ms, 512, &gpt) : STATUS_ERR_ARG;
        check(st == STATUS_OK && gpt.used_count >= 1 && gpt.backup_ok,
              "GPT module: headers, entry CRC, bounds and backup valid");
        serial_puts("       DISC_GPT partitions=");
        serial_hex(gpt.used_count);
        for (uint32_t i = 0; i < gpt.recorded; i++) {
            serial_puts(" [");
            serial_hex(gpt.parts[i].first_lba);
            serial_puts("-");
            serial_hex(gpt.parts[i].last_lba);
            serial_puts("]");
        }
        serial_puts("\n");
    } else {
        serial_puts("       GPT: no boot module given, skipped\n");
    }
}

/* ---------------- pmm: frame allocator fed by the boot memory map ---------------- */
static Pmm g_pmm;
#define PMM_FILL_KEY 0x5A17C0DEF00DBEEFULL

static bool pmm_none_usable(uint64_t start, uint64_t end) {
    for (uint64_t pa = start & ~0xFFFULL; pa < end; pa += 4096u) {
        if (pmm_is_usable(&g_pmm, pa)) {
            return false;
        }
    }
    return true;
}

static void run_pmm_checks(uint64_t magic, uint64_t info) {
    const DiscPhysView v = { (const uint8_t *)(uintptr_t)(HHDM_BASE + 0x1000u), 0x1000u,
                             (1ULL << 32) - 0x1000u };
    static PmmBootMap bm;
    StatusCode st = pmm_parse_multiboot(&v, magic, info, &bm);
    check(st == STATUS_OK && bm.nregions > 0, "PMM: boot memory map parsed (no entry dropped)");
    if (st != STATUS_OK || bm.nreserved >= PMM_MAX_RESERVED) {
        return;
    }
    const uint64_t ks = (uint64_t)(uintptr_t)_kernel_start, ke = (uint64_t)(uintptr_t)_kernel_end;
    bm.reserved[bm.nreserved++] = (PmmSpan){ ks, ke };
    const PmmConfig cfg = { HHDM_BASE, bm.regions, bm.nregions, bm.reserved, bm.nreserved, 1ULL << 32 };
    st = pmm_init(&g_pmm, &cfg);
    check(st == STATUS_OK && g_pmm.usable_count > 0, "PMM: bitmaps placed in free RAM");
    if (st != STATUS_OK) {
        return;
    }
    serial_puts("       PMM regions=");
    serial_hex(bm.nregions);
    serial_puts(" reserved_spans=");
    serial_hex(bm.nreserved);
    serial_puts(" usable_frames=");
    serial_hex(g_pmm.usable_count);
    serial_puts(" bitmap=");
    serial_hex(g_pmm.bitmap_pa);
    serial_puts("\n");

    uint64_t ms = 0, me = 0;
    bool have_mod = find_boot_module(&v, magic, info, &ms, &me);
    check(pmm_none_usable(0, 0x100000) && pmm_none_usable(ks, ke) &&
          pmm_none_usable(info, info + 8) && (g_rsdp == 0 || pmm_none_usable(g_rsdp, g_rsdp + 36)) &&
          (!have_mod || pmm_none_usable(ms, me)) &&
          pmm_none_usable(g_pmm.bitmap_pa, g_pmm.bitmap_pa + g_pmm.bitmap_bytes),
          "PMM: low 1 MiB, kernel, boot info, RSDP, module and bitmaps not usable");
    check(pmm_free(&g_pmm, ks) == STATUS_ERR_PERM && pmm_free(&g_pmm, 0) == STATUS_ERR_PERM &&
          pmm_free(&g_pmm, g_pmm.bitmap_pa + 1) == STATUS_ERR_ARG,
          "PMM: freeing kernel, frame 0 or an unaligned address is refused");

    /* vmm_wx with page tables drawn from the PMM. */
    const VmmSpace s = { read_cr3() & VMM_ADDR_MASK, HHDM_BASE, pmm_vmm_alloc, pmm_vmm_free,
                         invlpg_addr, &g_pmm };
    const uint64_t va = 0xFFFFC00000020000ULL;
    uint64_t free0 = g_pmm.free_count;
    uint64_t data = pmm_alloc(&g_pmm);
    bool ok = data != 0 && vmm_map_4k(&s, va, data, VMM_PROT_W) == STATUS_OK &&
              g_pmm.free_count == free0 - 4;
    if (ok) {
        *(volatile uint64_t *)(uintptr_t)va = 0x1234ABCDull;
        ok = *(volatile uint64_t *)(uintptr_t)(HHDM_BASE + data) == 0x1234ABCDull;
        uint64_t got = 0;
        ok = vmm_unmap_4k(&s, va, &got) == STATUS_OK && got == data && ok;
    }
    ok = data != 0 && pmm_free(&g_pmm, data) == STATUS_OK && ok;
    check(ok && g_pmm.free_count == free0 && g_pmm.bad_frees == 0,
          "PMM: vmm_wx maps a PMM frame with PMM page tables, unmap returns all 4 frames");
    check(pmm_free(&g_pmm, data) == STATUS_ERR_CORRUPT, "PMM: double free detected");

    /* Take every frame and fill it. Frame word 0 links the list, the rest
     * holds a per-frame pattern: a frame handed out twice, or one that
     * overlaps live data, shows up below. */
    uint64_t head = 0, n = 0;
    for (uint64_t pa = pmm_alloc(&g_pmm); pa != 0; pa = pmm_alloc(&g_pmm)) {
        volatile uint64_t *q = (volatile uint64_t *)(uintptr_t)(HHDM_BASE + pa);
        q[0] = head;
        for (unsigned i = 1; i < 512; i++) {
            q[i] = pa ^ PMM_FILL_KEY ^ i;
        }
        head = pa;
        n++;
    }
    check(n == free0 && g_pmm.free_count == 0 && pmm_alloc(&g_pmm) == 0,
          "PMM: every usable frame allocated exactly once, then empty");
    serial_puts("       PMM filled ");
    serial_hex(n);
    serial_puts(" frames\n");

    ok = true;
    for (uint64_t pa = head; pa != 0;) {
        const volatile uint64_t *q = (const volatile uint64_t *)(uintptr_t)(HHDM_BASE + pa);
        for (unsigned i = 1; i < 512; i++) {
            ok = ok && q[i] == (pa ^ PMM_FILL_KEY ^ i);
        }
        pa = q[0];
    }
    check(ok, "PMM: every frame still holds its own pattern (no frame given twice)");

    static DiscAcpiInfo acpi;
    check(g_rsdp != 0 && disc_acpi_parse(&v, g_rsdp, &acpi) == STATUS_OK && acpi.table_count > 0 &&
          acpi.bad_tables == 0,
          "PMM: ACPI tables still pass checksums after filling all free RAM");
    static PmmBootMap again;
    check(pmm_parse_multiboot(&v, magic, info, &again) == STATUS_OK &&
          again.nregions == bm.nregions && again.nreserved + 1u == bm.nreserved,
          "PMM: Multiboot info and memory map intact after filling all free RAM");
    if (have_mod) {
        static DiscGptInfo gpt;
        const uint8_t *img = disc_phys(&v, ms, me - ms);
        check(img && disc_gpt_parse(img, me - ms, 512, &gpt) == STATUS_OK && gpt.backup_ok,
              "PMM: GPT boot module intact after filling all free RAM");
    }

    ok = true;
    for (uint64_t pa = head; pa != 0;) {
        uint64_t next = ((const volatile uint64_t *)(uintptr_t)(HHDM_BASE + pa))[0];
        ok = ok && pmm_free(&g_pmm, pa) == STATUS_OK;
        pa = next;
    }
    check(ok && g_pmm.free_count == free0, "PMM: all frames freed back");
}

/* ---------------- Interrupts: 8259 off, LAPIC on, LAPIC timer calibrated by the PIT ---------------- */
#define LAPIC_VA        0xFFFFC00000100000ULL   /* PML4[384], UC mapping of the xAPIC page */
#define APIC_BASE_EN    (1ULL << 11)
#define APIC_BASE_X2    (1ULL << 10)
#define TIMER_HZ        1000u

static uint32_t xapic_rd(void *ctx, uint32_t off) {
    return mmio_read32((const volatile uint32_t *)((uintptr_t)ctx + off));
}

static void xapic_wr(void *ctx, uint32_t off, uint32_t v) {
    mmio_write32((volatile uint32_t *)((uintptr_t)ctx + off), v);
}

static uint32_t x2apic_rd(void *ctx, uint32_t off) {
    (void)ctx;
    return (uint32_t)rdmsr(lapic_x2apic_msr(off));
}

static void x2apic_wr(void *ctx, uint32_t off, uint32_t v) {
    (void)ctx;
    wrmsr(lapic_x2apic_msr(off), v);
}

static uint8_t port_in8(void *ctx, uint16_t port) {
    (void)ctx;
    return inb_port(port);
}

static void port_out8(void *ctx, uint16_t port, uint8_t v) {
    (void)ctx;
    outb_port(port, v);
}

static void irq_enable(void) {
    __asm__ __volatile__("sti" ::: "memory");
}

static void irq_disable(void) {
    __asm__ __volatile__("cli" ::: "memory");
}

static uint64_t g_ticks_before_storage;
static bool g_timer_running;

static void run_timer_checks(void) {
    const VmmSpace s = { read_cr3() & VMM_ADDR_MASK, HHDM_BASE, pmm_vmm_alloc, pmm_vmm_free,
                         invlpg_addr, &g_pmm };
    const PortIo io = { port_in8, port_out8, NULL };

    check(pic_disable(&io) == STATUS_OK, "8259 PICs remapped to 0x20-0x2F and fully masked");

    /* Use the mode firmware left: x2APIC (MSRs) if enabled, else xAPIC MMIO
     * remapped UC (the direct map is write-back). */
    uint64_t base = rdmsr(MSR_APIC_BASE);
    if (!(base & APIC_BASE_EN)) {
        wrmsr(MSR_APIC_BASE, base | APIC_BASE_EN);
        base = rdmsr(MSR_APIC_BASE);
    }
    bool x2 = (base & APIC_BASE_X2) != 0;
    uint64_t pa = base & 0x000FFFFFFFFFF000ULL;
    bool mapped = false;
    bool ok = (base & APIC_BASE_EN) != 0;
    if (ok && !x2) {
        mapped = vmm_map_4k(&s, LAPIC_VA, pa, VMM_PROT_W | VMM_PROT_UC) == STATUS_OK;
        VmmInfo qi;
        ok = mapped && vmm_query(&s, LAPIC_VA, &qi) == STATUS_OK && qi.prot == (VMM_PROT_W | VMM_PROT_UC);
    }
    check(ok, x2 ? "LAPIC enabled, x2APIC mode (MSR access)" : "LAPIC enabled, xAPIC page mapped UC+NX through vmm_wx");

    g_lapic = (Lapic){ 0 };
    g_lapic.regs = x2 ? (LapicRegs){ x2apic_rd, x2apic_wr, NULL }
                      : (LapicRegs){ xapic_rd, xapic_wr, (void *)(uintptr_t)LAPIC_VA };
    g_lapic.io = io;
    g_lapic.x2apic = x2;
    g_lapic.spin_limit = 10000000u;
    StatusCode st = ok ? lapic_init(&g_lapic, VEC_SPURIOUS) : STATUS_ERR_HW_FAULT;
    check(st == STATUS_OK, "LAPIC software-enabled: LVTs masked, TPR 0, spurious vector 0xFF");

    /* Calibrate twice: both runs must succeed and agree within 2%. */
    uint32_t r1 = 0, r2 = 0;
    st = st == STATUS_OK ? lapic_calibrate(&g_lapic, 20) : st;
    r1 = g_lapic.ticks_per_ms;
    st = st == STATUS_OK ? lapic_calibrate(&g_lapic, 20) : st;
    r2 = g_lapic.ticks_per_ms;
    uint32_t diff = r1 > r2 ? r1 - r2 : r2 - r1;
    check(st == STATUS_OK && r1 && r2 && (uint64_t)diff * 50u <= r2,
          "LAPIC timer calibrated against PIT channel 0 (two runs agree within 2%)");
    serial_puts("       LAPIC id=");
    serial_hex(g_lapic.id);
    serial_puts(" version=");
    serial_hex(g_lapic.version);
    serial_puts(" max_lvt=");
    serial_hex(g_lapic.max_lvt);
    serial_puts(x2 ? " mode=x2apic" : " mode=xapic");
    serial_puts(" ticks_per_ms(div16)=");
    serial_hex(r2);
    serial_puts("\n");

    /* Interrupts on with every source masked: nothing may arrive. */
    bool cal = st == STATUS_OK;
    uint64_t t0 = g_ticks;
    irq_enable();
    ok = cal && pit_wait_ms(&io, 10, g_lapic.spin_limit) == STATUS_OK && g_ticks == t0;
    check(ok, "IF=1 with the timer LVT masked: no timer interrupts");

    /* Periodic 1 kHz: count ticks over 100 PIT milliseconds. */
    uint64_t dt = 0;
    if (cal && lapic_timer_periodic(&g_lapic, VEC_TIMER, TIMER_HZ) == STATUS_OK) {
        t0 = g_ticks;
        ok = pit_wait_ms(&io, 100, g_lapic.spin_limit) == STATUS_OK;
        dt = g_ticks - t0;
    } else {
        ok = false;
    }
    check(ok && dt >= 80 && dt <= 120, "periodic LAPIC timer at 1 kHz: 100 +/- 20 ticks in 100 PIT ms");
    serial_puts("       TIMER ticks_in_100ms=");
    serial_hex(dt);
    serial_puts("\n");

    /* hlt sleeps until the next interrupt; the timer must wake it each time. */
    t0 = g_ticks;
    for (unsigned i = 0; ok && i < 5; i++) {
        uint64_t before = g_ticks;
        __asm__ __volatile__("hlt" ::: "memory");
        ok = g_ticks > before;
    }
    check(ok && g_ticks >= t0 + 5, "hlt is woken by the timer interrupt (5 of 5)");

    /* One-shot: exactly one interrupt, then the counter stays at 0. */
    lapic_timer_stop(&g_lapic);
    uint64_t h0 = g_oneshot_hits;
    ok = cal && lapic_timer_oneshot(&g_lapic, VEC_ONESHOT, 5000) == STATUS_OK &&
         pit_wait_ms(&io, 20, g_lapic.spin_limit) == STATUS_OK && g_oneshot_hits == h0 + 1 &&
         g_lapic.regs.rd(g_lapic.regs.ctx, LAPIC_TIMER_CUR) == 0;
    check(ok, "one-shot LAPIC timer (5 ms) fires exactly once");

    /* Leave the 1 kHz tick running through the storage checks. */
    g_timer_running = cal && lapic_timer_periodic(&g_lapic, VEC_TIMER, TIMER_HZ) == STATUS_OK;
    g_ticks_before_storage = g_ticks;
    check(g_timer_running, "1 kHz timer left running for the storage and ELF checks");
    if (!g_timer_running) {
        irq_disable();
    }
}

/* After the storage checks: the timer kept running throughout, and stops. */
static void run_timer_final_checks(void) {
    const PortIo io = { port_in8, port_out8, NULL };
    uint64_t during = g_ticks - g_ticks_before_storage;
    check(g_timer_running && during > 0, "timer interrupts kept arriving during AHCI, NVMe and ELF checks");
    lapic_timer_stop(&g_lapic);
    uint64_t t0 = g_ticks;
    bool ok = pit_wait_ms(&io, 10, g_lapic.spin_limit) == STATUS_OK && g_ticks == t0;
    irq_disable();
    check(ok, "timer stopped: no interrupts in the next 10 PIT ms");
    serial_puts("       TIMER_OK ticks_during_storage=");
    serial_hex(during);
    serial_puts(" apic_spurious=");
    serial_hex(g_apic_spurious);
    serial_puts(" pic_stray=");
    serial_hex(g_pic_stray);
    serial_puts("\n");
}

/* ---------------- ELF: load and run the test program from GPT partition 2 ---------------- */
#define ELF_WIN_VA  0xFFFFC00010000000ULL   /* PML4[384]; tests/elf_payload.ld links here */
#define ELF_SEED    0x5EEDULL

/* What tests/elf_payload.c returns for a fresh load: .data counter 0x1111 plus
 * the table hash, xor the last .bss byte it wrote (4999 & 0xFF). */
static uint64_t payload_expected(uint64_t seed) {
    static const uint32_t table[8] = { 3, 1, 4, 1, 5, 9, 2, 6 };
    uint64_t acc = seed;
    for (unsigned i = 0; i < 8; i++) {
        acc = acc * 31u + table[i];
    }
    return (0x1111u + acc) ^ (uint8_t)4999u;
}

/* Open partition 2 through blkdev, load payload.elf with elf_load, let the CPU
 * confirm the permissions, run it, unload it. */
static void run_elf_from(const BlkDev *dev, const DiscGptInfo *gpt, bool nvme) {
    const VmmSpace s = { read_cr3() & VMM_ADDR_MASK, HHDM_BASE, pmm_vmm_alloc, pmm_vmm_free,
                         invlpg_addr, &g_pmm };
    const uint64_t free0 = g_pmm.free_count;
    static ElfImage img;

    BlkPart part;
    StatusCode st = blk_part_open(&part, dev, gpt, 1);
    check(st == STATUS_OK && part.first_lba == gpt->parts[1].first_lba &&
          part.nblocks == gpt->parts[1].last_lba - gpt->parts[1].first_lba + 1u,
          nvme ? "NVMe: GPT partition 2 opened through blkdev" : "AHCI: GPT partition 2 opened through blkdev");

    const ElfLoadEnv e = { &s, &g_pmm, HHDM_BASE, ELF_WIN_VA, ELF_WIN_VA + 0x1000000u, 0x100000u };
    st = st == STATUS_OK ? elf_load_part(&e, &part, &img) : st;
    static const uint32_t want[4] = { VMM_PROT_X, VMM_PROT_R, VMM_PROT_W, VMM_PROT_W };
    bool ok = st == STATUS_OK && img.npages == 4 && img.entry == ELF_WIN_VA &&
              img.va_lo == ELF_WIN_VA && img.va_hi == ELF_WIN_VA + 0x4000u;
    for (uint32_t i = 0; ok && i < img.npages; i++) {
        VmmInfo qi;
        uint64_t k = (img.pages[i].va - ELF_WIN_VA) / 4096u;
        ok = k < 4 && vmm_query(&s, img.pages[i].va, &qi) == STATUS_OK && qi.pa == img.pages[i].pa &&
             qi.prot == want[k] && img.pages[i].prot == want[k];
    }
    check(ok, nvme ? "NVMe: payload.elf loaded from partition 2: RX text, R rodata, RW data+bss"
                   : "AHCI: payload.elf loaded from partition 2: RX text, R rodata, RW data+bss");

    /* The CPU enforces them: writes to text and rodata fault, data does not,
     * and an instruction fetch from data faults (NX). */
    uint64_t before = g_pf_count;
    if (ok) {
        probe_write((volatile uint8_t *)(uintptr_t)ELF_WIN_VA);
        probe_write((volatile uint8_t *)(uintptr_t)(ELF_WIN_VA + 0x1000u));
        probe_write((volatile uint8_t *)(uintptr_t)(ELF_WIN_VA + 0x2000u));
        probe_exec((void *)(uintptr_t)(ELF_WIN_VA + 0x3000u));
    }
    check(ok && g_pf_count == before + 3,
          nvme ? "NVMe: CPU faults on writes to payload text/rodata and on executing its data"
               : "AHCI: CPU faults on writes to payload text/rodata and on executing its data");

    uint64_t r = 0;
    if (ok) {
        uint64_t (*entry)(uint64_t) = (uint64_t (*)(uint64_t))(uintptr_t)img.entry;
        r = entry(ELF_SEED);
    }
    check(ok && r == payload_expected(ELF_SEED),
          nvme ? "NVMe: payload ran in ring 0 and returned the expected value (its .bss started zeroed)"
               : "AHCI: payload ran in ring 0 and returned the expected value (its .bss started zeroed)");
    serial_puts(nvme ? "       ELF_RUN_NVME" : "       ELF_RUN_AHCI");
    serial_puts(" pages=");
    serial_hex(img.npages);
    serial_puts(" result=");
    serial_hex(r);
    serial_puts("\n");

    StatusCode ur = st == STATUS_OK ? elf_unload(&e, &img) : STATUS_OK;
    VmmInfo qi;
    check(ur == STATUS_OK && vmm_query(&s, ELF_WIN_VA, &qi) != STATUS_OK && g_pmm.free_count == free0 &&
          g_pmm.bad_frees == 0,
          nvme ? "NVMe: payload unloaded, every frame back in the PMM"
               : "AHCI: payload unloaded, every frame back in the PMM");
}

/* ---------------- AHCI: read the SATA disk through DMA into PMM frames ---------------- */
#define AHCI_ABAR_VA   0xFFFFC00000200000ULL   /* PML4[384], UC mapping of the ABAR */
#define AHCI_DISK_VA   0xFFFFC00000400000ULL   /* whole-disk copy, PMM frames mapped contiguously */
#define AHCI_DISK_MAX  1024u                   /* frames: disks up to 4 MiB are read whole */

static uint32_t ahci_mmio_rd(void *ctx, uint32_t off) {
    return *(volatile uint32_t *)(uintptr_t)((uint64_t)(uintptr_t)ctx + off);
}
static void ahci_mmio_wr(void *ctx, uint32_t off, uint32_t val) {
    *(volatile uint32_t *)(uintptr_t)((uint64_t)(uintptr_t)ctx + off) = val;
}

static bool bytes_equal(const volatile uint8_t *a, const volatile uint8_t *b, uint64_t n) {
    for (uint64_t i = 0; i < n; i++) {
        if (a[i] != b[i]) {
            return false;
        }
    }
    return true;
}

static uint64_t g_disk_frames[AHCI_DISK_MAX];

static void run_ahci_checks(uint64_t magic, uint64_t info) {
    if (!g_have_ahci) {
        serial_puts("       AHCI: no controller, skipped\n");
        return;
    }
    const DiscPhysView v = { (const uint8_t *)(uintptr_t)(HHDM_BASE + 0x1000u), 0x1000u,
                             (1ULL << 32) - 0x1000u };
    const VmmSpace s = { read_cr3() & VMM_ADDR_MASK, HHDM_BASE, pmm_vmm_alloc, pmm_vmm_free,
                         invlpg_addr, &g_pmm };
    const uint64_t free0 = g_pmm.free_count;

    /* Memory decode + bus mastering; status bits (RW1C) are written as 0. */
    const DiscPciFunc *f = &g_ahci_fn;
    uint32_t cmdreg = disc_pci_port_read32(NULL, f->bus, f->dev, f->fn, 0x04);
    disc_pci_port_write32(NULL, f->bus, f->dev, f->fn, 0x04, (cmdreg & 0xFFFFu) | 0x6u);

    /* ABAR mapped uncached and non-executable, not through the WB direct map. */
    uint64_t abar_pages = (f->mmio_size + 4095u) / 4096u;
    bool ok = abar_pages >= 1 && abar_pages <= 16;
    uint64_t mapped_abar = 0;
    for (; ok && mapped_abar < abar_pages; mapped_abar++) {
        ok = vmm_map_4k(&s, AHCI_ABAR_VA + mapped_abar * 4096u, f->mmio_base + mapped_abar * 4096u,
                        VMM_PROT_W | VMM_PROT_UC) == STATUS_OK;
    }
    if (!ok && mapped_abar) {
        mapped_abar--;   /* the page that failed is not mapped */
    }
    VmmInfo qi;
    check(ok && vmm_query(&s, AHCI_ABAR_VA, &qi) == STATUS_OK && qi.pa == f->mmio_base &&
          qi.prot == (VMM_PROT_W | VMM_PROT_UC),
          "AHCI: ABAR mapped UC+NX through vmm_wx with PMM page tables");

    AhciPort port = { 0 };
    port.regs = (AhciRegs){ ahci_mmio_rd, ahci_mmio_wr, (void *)(uintptr_t)AHCI_ABAR_VA };
    port.hhdm = HHDM_BASE;
    port.dma_pa = pmm_alloc(&g_pmm);
    port.spin_limit = 50000000u;
    uint64_t id_pa = pmm_alloc(&g_pmm), pat_pa = pmm_alloc(&g_pmm), rb_pa = pmm_alloc(&g_pmm);
    StatusCode st = ok && port.dma_pa && id_pa && pat_pa && rb_pa
                        ? ahci_find_port(&port.regs, &port.port) : STATUS_ERR_NOMEM;
    if (st == STATUS_OK) {
        st = ahci_port_start(&port);
    }
    if (st == STATUS_OK) {
        st = ahci_identify(&port, id_pa);
    }
    check(st == STATUS_OK && port.sectors > 0, "AHCI: SATA port found, engines started, IDENTIFY ok");

    /* Whole disk into PMM frames, 64 KiB per command, mapped contiguously. */
    uint64_t nframes = (port.sectors * AHCI_SECTOR + 4095u) / 4096u;
    uint64_t got = 0;
    ok = st == STATUS_OK && nframes <= AHCI_DISK_MAX && (port.sectors % 8u) == 0;
    for (; ok && got < nframes; got++) {
        g_disk_frames[got] = pmm_alloc(&g_pmm);
        ok = g_disk_frames[got] != 0 &&
             vmm_map_4k(&s, AHCI_DISK_VA + got * 4096u, g_disk_frames[got], VMM_PROT_W) == STATUS_OK;
        if (!ok && g_disk_frames[got]) {
            (void)pmm_free(&g_pmm, g_disk_frames[got]);
        }
    }
    if (!ok && got) {
        got--;   /* the failing frame was released above */
    }
    for (uint64_t i = 0; ok && i < nframes; i += AHCI_MAX_PRDT) {
        uint32_t n = (uint32_t)(nframes - i < AHCI_MAX_PRDT ? nframes - i : AHCI_MAX_PRDT);
        ok = ahci_rw(&port, i * 8u, n * 8u, &g_disk_frames[i], n, false) == STATUS_OK;
    }
    check(ok, "AHCI: whole disk read by DMA into scattered PMM frames");

    const volatile uint8_t *disk = (const volatile uint8_t *)(uintptr_t)AHCI_DISK_VA;
    uint64_t disk_bytes = port.sectors * AHCI_SECTOR;
    uint64_t ms = 0, me = 0;
    const uint8_t *mod = find_boot_module(&v, magic, info, &ms, &me) ? disc_phys(&v, ms, me - ms) : NULL;
    check(ok && mod && me - ms == disk_bytes && bytes_equal(disk, mod, disk_bytes),
          "AHCI: disk contents equal the GPT boot module byte for byte");
    static DiscGptInfo gpt;
    st = ok ? disc_gpt_parse((const uint8_t *)(uintptr_t)AHCI_DISK_VA, disk_bytes, AHCI_SECTOR, &gpt)
            : STATUS_ERR_ARG;
    check(st == STATUS_OK && gpt.backup_ok && gpt.recorded >= 2,
          "AHCI: GPT parsed from the disk (headers, CRCs, backup)");

    /* Write a pattern into partition 2, read it back, restore the original. */
    ok = st == STATUS_OK;
    uint64_t lba = ok ? (gpt.parts[1].first_lba + 7u) & ~7ULL : 0;
    ok = ok && lba + 8u <= gpt.parts[1].last_lba + 1u;
    if (ok) {
        volatile uint64_t *pat = (volatile uint64_t *)(uintptr_t)(HHDM_BASE + pat_pa);
        for (unsigned i = 0; i < 512; i++) {
            pat[i] = 0xA4C1D15C00000000ULL | i;
        }
        ok = ahci_rw(&port, lba, 8, &pat_pa, 1, true) == STATUS_OK &&
             ahci_rw(&port, lba, 8, &rb_pa, 1, false) == STATUS_OK &&
             bytes_equal((const volatile uint8_t *)(uintptr_t)(HHDM_BASE + rb_pa),
                         (const volatile uint8_t *)pat, 4096u);
        uint64_t orig = g_disk_frames[lba / 8u];
        ok = ok && ahci_rw(&port, lba, 8, &orig, 1, true) == STATUS_OK &&
             ahci_rw(&port, lba, 8, &rb_pa, 1, false) == STATUS_OK &&
             bytes_equal((const volatile uint8_t *)(uintptr_t)(HHDM_BASE + rb_pa),
                         disk + lba * AHCI_SECTOR, 4096u);
    }
    check(ok, "AHCI: write to partition 2 reads back, original sectors restored");
    check(port.sectors == 0 || ahci_rw(&port, port.sectors, 1, &rb_pa, 1, false) == STATUS_ERR_OVERFLOW,
          "AHCI: read past the end of the disk refused before reaching the device");

    serial_puts("       AHCI_GPT port=");
    serial_hex(port.port);
    serial_puts(" sectors=");
    serial_hex(port.sectors);
    serial_puts(" partitions=");
    serial_hex(st == STATUS_OK ? gpt.used_count : 0);
    serial_puts("\n");

    /* The same disk through the block layer: load and run the test program. */
    BlkDev bd;
    bool have_bd = st == STATUS_OK && blk_from_ahci(&bd, &port) == STATUS_OK;
    check(have_bd, "AHCI: blkdev over the SATA port");
    if (have_bd) {
        run_elf_from(&bd, &gpt, false);
    }

    /* Tear down: stop the port, unmap, give every frame back. */
    ok = !port.started || ahci_port_stop(&port) == STATUS_OK;
    for (uint64_t i = 0; i < got; i++) {
        ok = vmm_unmap_4k(&s, AHCI_DISK_VA + i * 4096u, NULL) == STATUS_OK &&
             pmm_free(&g_pmm, g_disk_frames[i]) == STATUS_OK && ok;
    }
    for (uint64_t i = 0; i < mapped_abar; i++) {
        ok = vmm_unmap_4k(&s, AHCI_ABAR_VA + i * 4096u, NULL) == STATUS_OK && ok;
    }
    const uint64_t singles[4] = { port.dma_pa, id_pa, pat_pa, rb_pa };
    for (unsigned i = 0; i < 4; i++) {
        ok = (singles[i] == 0 || pmm_free(&g_pmm, singles[i]) == STATUS_OK) && ok;
    }
    check(ok && g_pmm.free_count == free0 && g_pmm.bad_frees == 0,
          "AHCI: port stopped, mappings removed, every frame back in the PMM");
}

/* ---------------- NVMe: read namespace 1 through PRP lists into PMM frames ---------------- */
#define NVME_BAR_VA    0xFFFFC00000300000ULL   /* PML4[384], UC mapping of BAR0 */
#define NVME_DISK_MAX  1024u                   /* frames: namespaces up to 4 MiB are read whole */

static void run_nvme_checks(uint64_t magic, uint64_t info) {
    if (!g_have_nvme) {
        serial_puts("       NVMe: no controller, skipped\n");
        return;
    }
    const DiscPhysView v = { (const uint8_t *)(uintptr_t)(HHDM_BASE + 0x1000u), 0x1000u,
                             (1ULL << 32) - 0x1000u };
    const VmmSpace s = { read_cr3() & VMM_ADDR_MASK, HHDM_BASE, pmm_vmm_alloc, pmm_vmm_free,
                         invlpg_addr, &g_pmm };
    const uint64_t free0 = g_pmm.free_count;

    const DiscPciFunc *f = &g_nvme_fn;
    uint32_t cmdreg = disc_pci_port_read32(NULL, f->bus, f->dev, f->fn, 0x04);
    disc_pci_port_write32(NULL, f->bus, f->dev, f->fn, 0x04, (cmdreg & 0xFFFFu) | 0x6u);

    /* BAR0 may sit above 4 GiB (OVMF), outside the direct map: map it UC+NX. */
    uint64_t bar_pages = (f->mmio_size + 4095u) / 4096u;
    bool ok = bar_pages >= 2 && bar_pages <= 16;
    uint64_t mapped_bar = 0;
    for (; ok && mapped_bar < bar_pages; mapped_bar++) {
        ok = vmm_map_4k(&s, NVME_BAR_VA + mapped_bar * 4096u, f->mmio_base + mapped_bar * 4096u,
                        VMM_PROT_W | VMM_PROT_UC) == STATUS_OK;
    }
    if (!ok && mapped_bar) {
        mapped_bar--;
    }
    VmmInfo qi;
    check(ok && vmm_query(&s, NVME_BAR_VA, &qi) == STATUS_OK && qi.pa == f->mmio_base &&
          qi.prot == (VMM_PROT_W | VMM_PROT_UC),
          "NVMe: BAR0 mapped UC+NX through vmm_wx (works above 4 GiB)");

    static NvmeCtrl nc;
    nc = (NvmeCtrl){ 0 };
    nc.regs = (NvmeRegs){ ahci_mmio_rd, ahci_mmio_wr, (void *)(uintptr_t)NVME_BAR_VA };
    nc.hhdm = HHDM_BASE;
    nc.spin_limit = 50000000u;
    bool frames_ok = true;
    for (unsigned i = 0; i < NVME_F_COUNT; i++) {
        nc.frames[i] = pmm_alloc(&g_pmm);
        frames_ok = frames_ok && nc.frames[i] != 0;
    }
    StatusCode st = ok && frames_ok ? nvme_init(&nc) : STATUS_ERR_NOMEM;
    check(st == STATUS_OK && nc.ready && nc.lba_size == 512 && nc.nsze > 0,
          "NVMe: controller enabled, IDENTIFY ctrl+ns, I/O queue pair created");
    serial_puts("       NVMe model=\"");
    serial_puts(nc.model);
    serial_puts("\" mdts_bytes=");
    serial_hex(nc.max_xfer);
    serial_puts(" doorbell_stride=");
    serial_hex(nc.db_stride);
    serial_puts("\n");

    /* Whole namespace into one physically contiguous run from the PMM. */
    uint64_t bytes = st == STATUS_OK ? nc.nsze * nc.lba_size : 0;
    uint64_t nframes = (bytes + 4095u) / 4096u;
    uint64_t buf = (st == STATUS_OK && nframes <= NVME_DISK_MAX) ? pmm_alloc_contig(&g_pmm, nframes) : 0;
    ok = buf != 0;
    uint32_t per_cmd = nc.max_xfer / 4096u;
    for (uint64_t i = 0; ok && i < nframes; i++) {
        g_disk_frames[i] = buf + i * 4096u;
    }
    for (uint64_t i = 0; ok && i < nframes; i += per_cmd) {
        uint32_t n = (uint32_t)(nframes - i < per_cmd ? nframes - i : per_cmd);
        ok = nvme_rw(&nc, i * 8u, n * 8u, &g_disk_frames[i], n, false) == STATUS_OK;
    }
    check(ok, "NVMe: whole namespace read by PRP-list DMA into a pmm_alloc_contig buffer");

    const volatile uint8_t *disk = (const volatile uint8_t *)(uintptr_t)(HHDM_BASE + buf);
    uint64_t ms = 0, me = 0;
    const uint8_t *mod = find_boot_module(&v, magic, info, &ms, &me) ? disc_phys(&v, ms, me - ms) : NULL;
    check(ok && mod && me - ms == bytes && bytes_equal(disk, mod, bytes),
          "NVMe: namespace contents equal the GPT boot module byte for byte");
    static DiscGptInfo gpt;
    st = ok ? disc_gpt_parse((const uint8_t *)(uintptr_t)(HHDM_BASE + buf), bytes, 512, &gpt)
            : STATUS_ERR_ARG;
    check(st == STATUS_OK && gpt.backup_ok && gpt.recorded >= 2,
          "NVMe: GPT parsed from the namespace (headers, CRCs, backup)");

    /* Scattered frames: 2 (PRP2 direct) and 3 (PRP list), in reverse order. */
    uint64_t sc[3] = { pmm_alloc(&g_pmm), pmm_alloc(&g_pmm), pmm_alloc(&g_pmm) };
    ok = st == STATUS_OK && sc[0] && sc[1] && sc[2];
    uint64_t rev3[3] = { sc[2], sc[0], sc[1] }, rev2[2] = { sc[1], sc[0] };
    ok = ok && nvme_rw(&nc, 0, 24, rev3, 3, false) == STATUS_OK;
    for (unsigned i = 0; ok && i < 3; i++) {
        ok = bytes_equal((const volatile uint8_t *)(uintptr_t)(HHDM_BASE + rev3[i]), disk + i * 4096u, 4096u);
    }
    ok = ok && nvme_rw(&nc, 8, 16, rev2, 2, false) == STATUS_OK &&
         bytes_equal((const volatile uint8_t *)(uintptr_t)(HHDM_BASE + rev2[0]), disk + 4096u, 4096u) &&
         bytes_equal((const volatile uint8_t *)(uintptr_t)(HHDM_BASE + rev2[1]), disk + 8192u, 4096u);
    check(ok, "NVMe: scattered reads via PRP2 and PRP list match the contiguous copy");

    /* Write a pattern into partition 2, read back, restore, flush. */
    ok = st == STATUS_OK && sc[0] && sc[1];
    uint64_t lba = ok ? (gpt.parts[1].first_lba + 7u) & ~7ULL : 0;
    ok = ok && lba + 8u <= gpt.parts[1].last_lba + 1u;
    if (ok) {
        volatile uint64_t *pat = (volatile uint64_t *)(uintptr_t)(HHDM_BASE + sc[0]);
        for (unsigned i = 0; i < 512; i++) {
            pat[i] = 0x4E564D4500000000ULL | i;
        }
        uint64_t orig = g_disk_frames[lba / 8u];
        ok = nvme_rw(&nc, lba, 8, &sc[0], 1, true) == STATUS_OK &&
             nvme_rw(&nc, lba, 8, &sc[1], 1, false) == STATUS_OK &&
             bytes_equal((const volatile uint8_t *)(uintptr_t)(HHDM_BASE + sc[1]),
                         (const volatile uint8_t *)pat, 4096u) &&
             nvme_rw(&nc, lba, 8, &orig, 1, true) == STATUS_OK &&
             nvme_rw(&nc, lba, 8, &sc[1], 1, false) == STATUS_OK &&
             bytes_equal((const volatile uint8_t *)(uintptr_t)(HHDM_BASE + sc[1]),
                         disk + lba * 512u, 4096u) &&
             nvme_flush(&nc) == STATUS_OK;
    }
    check(ok, "NVMe: write to partition 2 reads back, original restored, flushed");
    check(nc.nsze == 0 || nvme_rw(&nc, nc.nsze, 1, &sc[1], 1, false) == STATUS_ERR_OVERFLOW,
          "NVMe: read past the end of the namespace refused before the doorbell");

    serial_puts("       NVME_GPT blocks=");
    serial_hex(nc.nsze);
    serial_puts(" lba_size=");
    serial_hex(nc.lba_size);
    serial_puts(" partitions=");
    serial_hex(st == STATUS_OK ? gpt.used_count : 0);
    serial_puts("\n");

    /* The same namespace through the block layer: load and run the test program. */
    BlkDev bd;
    bool have_bd = st == STATUS_OK && blk_from_nvme(&bd, &nc) == STATUS_OK;
    check(have_bd, "NVMe: blkdev over namespace 1");
    if (have_bd) {
        run_elf_from(&bd, &gpt, true);
    }

    /* Tear down: delete queues, shut down, unmap, give every frame back. */
    ok = nvme_shutdown(&nc) == STATUS_OK && !nc.ready;
    for (uint64_t i = 0; i < mapped_bar; i++) {
        ok = vmm_unmap_4k(&s, NVME_BAR_VA + i * 4096u, NULL) == STATUS_OK && ok;
    }
    if (buf) {
        ok = pmm_free_contig(&g_pmm, buf, nframes) == STATUS_OK && ok;
    }
    for (unsigned i = 0; i < 3; i++) {
        ok = (sc[i] == 0 || pmm_free(&g_pmm, sc[i]) == STATUS_OK) && ok;
    }
    for (unsigned i = 0; i < NVME_F_COUNT; i++) {
        ok = (nc.frames[i] == 0 || pmm_free(&g_pmm, nc.frames[i]) == STATUS_OK) && ok;
    }
    check(ok && g_pmm.free_count == free0 && g_pmm.bad_frees == 0,
          "NVMe: queues deleted, controller shut down, every frame back in the PMM");
}

/* ---------------- Entry ---------------- */
void kernel_main(uint64_t magic, uint64_t info) {
    serial_init();
    serial_puts("\nMAAT stage-1: long mode reached\n");

    idt_install();

    /* Boot protocol hand-off */
    check(magic == MB1_BOOT_MAGIC || magic == MB2_BOOT_MAGIC, "multiboot magic in RDI");
    serial_puts("       protocol: ");
    serial_puts(magic == MB2_BOOT_MAGIC ? "multiboot2" : "multiboot1");
    serial_puts("  info=");
    serial_hex(info);
    serial_puts("\n");
    check(info != 0 && info < (1ULL << 32), "multiboot info pointer in RSI");
    if (magic == MB1_BOOT_MAGIC && info != 0) {
        const Mb1InfoHead *mbi = (const Mb1InfoHead *)(uintptr_t)info;
        check((mbi->flags & 1u) != 0 && mbi->mem_upper > 0, "multiboot1 memory info readable");
        serial_puts("       mem_upper KiB=");
        serial_hex(mbi->mem_upper);
        serial_puts("\n");
    } else if (magic == MB2_BOOT_MAGIC && info != 0) {
        const uint32_t *mb2 = (const uint32_t *)(uintptr_t)info;
        check(mb2[0] >= 16u && (mb2[0] & 7u) == 0, "multiboot2 info total_size sane");
    }

    /* CPU mode and control registers */
    uint64_t efer = rdmsr(MSR_EFER);
    check((efer & (EFER_LME | EFER_LMA)) == (EFER_LME | EFER_LMA), "EFER.LME and EFER.LMA set");
    check((efer & EFER_NXE) != 0, "EFER.NXE set");
    uint64_t cr0 = read_cr0();
    check((cr0 & CR0_PG) && (cr0 & CR0_WP) && !(cr0 & CR0_EM), "CR0.PG=1 WP=1 EM=0");
    uint64_t cr4 = read_cr4();
    check((cr4 & CR4_PAE) && (cr4 & CR4_OSFXSR), "CR4.PAE=1 OSFXSR=1");
    check(read_mxcsr() == 0x9FC0u, "MXCSR == 0x9FC0");
    check(read_tr() == 0x28u, "task register == 0x28 (TSS loaded)");
    check(tss64.iopb_offset == 104u, "TSS IOPB offset == 104");

    uint64_t rsp_now;
    __asm__ __volatile__("mov %%rsp, %0" : "=r"(rsp_now));
    check(rsp_now < (uint64_t)(uintptr_t)_kernel_end && rsp_now > (uint64_t)(uintptr_t)__text_start,
          "RSP inside the kernel's boot stack");

    /* Compiler-generated SSE code runs (would #UD without CR4.OSFXSR) */
    check(sse_selftest(), "SSE double-precision arithmetic executed");

    /* Higher-half direct map aliases physical memory */
    volatile uint32_t *alias = (volatile uint32_t *)(uintptr_t)(HHDM_BASE + (uint64_t)(uintptr_t)&g_hhdm_sentinel);
    check(*alias == 0xC0FFEE11u, "HHDM read alias matches identity map");
    *alias = 0x5EED5EEDu;
    check(g_hhdm_sentinel == 0x5EED5EEDu, "HHDM write visible through identity map");

    /* W^X and NULL-page enforcement, observed through real page faults */
    uint64_t before = g_pf_count;
    probe_write((volatile uint8_t *)(uintptr_t)kernel_main);
    check(g_pf_count == before + 1 && (g_last_pf_err & (PF_ERR_P | PF_ERR_W)) == (PF_ERR_P | PF_ERR_W) &&
          g_last_pf_cr2 == (uint64_t)(uintptr_t)kernel_main,
          "write to .text faults (W^X, CR0.WP)");

    before = g_pf_count;
    probe_write((volatile uint8_t *)(uintptr_t)__rodata_start);
    check(g_pf_count == before + 1 && (g_last_pf_err & PF_ERR_W) != 0, "write to .rodata faults");

    before = g_pf_count;
    probe_exec(g_exec_probe);
    check(g_pf_count == before + 1 && (g_last_pf_err & (PF_ERR_P | PF_ERR_ID)) == (PF_ERR_P | PF_ERR_ID) &&
          g_last_pf_cr2 == (uint64_t)(uintptr_t)g_exec_probe,
          "execute from .data faults (NX)");

    before = g_pf_count;
    probe_exec((void *)(uintptr_t)(HHDM_BASE + 0x200000u));
    check(g_pf_count == before + 1 && (g_last_pf_err & PF_ERR_ID) != 0, "execute from HHDM 2 MiB page faults (NX)");

    before = g_pf_count;
    probe_read((volatile const uint8_t *)(uintptr_t)0);
    check(g_pf_count == before + 1 && (g_last_pf_err & PF_ERR_P) == 0 && g_last_pf_cr2 == 0,
          "read of NULL page faults (not present)");

    /* storage_and_elf.c runs in-kernel (compiled with SSE allowed) */
    static const uint8_t crc_vec[9] = { '1', '2', '3', '4', '5', '6', '7', '8', '9' };
    check(crc32_ieee(crc_vec, sizeof(crc_vec)) == 0xCBF43926u, "crc32_ieee(\"123456789\") == 0xCBF43926");

    static const int32_t va[3] = { 1 << 16, 2 << 16, -(3 << 16) };
    static const int32_t vb[3] = { 4 << 16, 5 << 16, 6 << 16 };
    int64_t dot = 0;
    StatusCode st = deterministic_dot_q16_16(va, vb, 3, 0, &dot);
    check(st == STATUS_OK && dot == -(4LL << 16), "Q16.16 dot product == -4.0");

    /* Stage 2: capability attenuation and IPC, in-kernel */
    static CapTable root_caps;
    static CapTable driver_caps;
    static IpcRing ring;
    const uint64_t ep_id = 7;
    cap_init_table(&root_caps);
    cap_init_table(&driver_caps);
    ipc_ring_init(&ring, ep_id);
    int rc = cap_install_root(&root_caps, 0, CAP_TYPE_IPC_EP, ep_id, IPC_RING_SLOTS,
                              CAP_RIGHT_IPC_TX | CAP_RIGHT_IPC_RX | CAP_RIGHT_GRANT, COH_WB, 0xA11CE);
    check(rc == IPC_OK, "root IPC endpoint capability installed");
    rc = cap_delegate(&root_caps, 0, &driver_caps, 0, CAP_RIGHT_IPC_TX, COH_WB, 0xD12117E2);
    check(rc == IPC_OK, "delegate TX-only endpoint capability to driver");
    rc = cap_delegate(&driver_caps, 0, &driver_caps, 1, CAP_RIGHT_IPC_TX, COH_WB, 0xBAD);
    check(rc == IPC_ERR_PERM, "re-delegation without GRANT rejected");
    IpcMsg m = { .opcode = 0x52454144u, .arg0 = 2048, .arg1 = 4096, .badge = 0xF0F0 };
    check(ipc_send(&ring, &driver_caps, 0, &m) == IPC_OK, "driver sends on endpoint");
    IpcMsg got = { 0 };
    check(ipc_recv(&ring, &driver_caps, 0, &got) == IPC_ERR_PERM, "driver cannot receive (no RX right)");
    check(ipc_recv(&ring, &root_caps, 0, &got) == IPC_OK && got.badge == 0xD12117E2u &&
          got.opcode == 0x52454144u && got.arg0 == 2048,
          "supervisor receives message stamped with driver badge");

    run_discovery(magic, info);
    run_vmm_checks();
    run_pmm_checks(magic, info);
    run_timer_checks();
    run_ahci_checks(magic, info);
    run_nvme_checks(magic, info);
    run_timer_final_checks();

    serial_puts("       page faults taken (all expected): ");
    serial_hex(g_pf_count);
    serial_puts("\n");

    if (g_failures == 0) {
        serial_puts("MAAT: ALL CHECKS PASSED\n");
        qemu_exit(EXIT_PASS);
    }
    serial_puts("MAAT: CHECKS FAILED\n");
    qemu_exit(EXIT_FAIL);
}
