; boot.asm — Freestanding x86_64 entry stub (NASM syntax, assembled as elf64)
;
; Entered by a Multiboot v1 (EAX=0x2BADB002) or Multiboot v2 (EAX=0x36D76289)
; loader in 32-bit protected mode with paging off. Switches to 64-bit long
; mode and calls kernel_main(magic, info_ptr).
;
; Memory model: the kernel is linked and loaded at 1 MiB (see linker.ld), so
; the 32-bit code can use absolute addresses directly.
;
; Page tables built here:
;   * Identity map of 0..4 GiB.
;     - 0..2 MiB uses 4 KiB pages so the kernel image gets W^X permissions:
;       .text        -> present, read-only, executable
;       .rodata      -> present, read-only, NX
;       everything   -> present, writable, NX
;       page 0       -> NOT present (catches NULL dereferences)
;     - 2 MiB..4 GiB uses 2 MiB pages, writable, NX.
;   * Higher-half direct map (HHDM) of the same 4 GiB at 0xFFFF800000000000
;     (PML4[256]); it shares the page directories above, so no page is ever
;     writable and executable through any alias.
; CR0.WP is set, so supervisor writes to read-only pages fault too.

BITS 32
GLOBAL _start
GLOBAL tss64
GLOBAL boot_stack_top
EXTERN kernel_main
EXTERN __text_start
EXTERN __text_end
EXTERN __rodata_start
EXTERN __rodata_end
EXTERN __bss_start
EXTERN __bss_end

MB1_MAGIC      EQU 0x1BADB002
MB1_FLAGS      EQU 0x00000003        ; Align modules on 4KiB + request memory info
MB1_CHECKSUM   EQU -(MB1_MAGIC + MB1_FLAGS)

MB2_MAGIC      EQU 0xE85250D6
MB2_ARCH       EQU 0                 ; i386 protected mode
MB2_LEN        EQU mb2_header_end - mb2_header_start
MB2_CHECKSUM   EQU -(MB2_MAGIC + MB2_ARCH + MB2_LEN)

MB1_BOOT_MAGIC EQU 0x2BADB002
MB2_BOOT_MAGIC EQU 0x36D76289

CR0_PE         EQU (1 << 0)
CR0_MP         EQU (1 << 1)
CR0_EM         EQU (1 << 2)
CR0_NE         EQU (1 << 5)
CR0_WP         EQU (1 << 16)
CR0_PG         EQU (1 << 31)

CR4_PAE        EQU (1 << 5)
CR4_OSFXSR     EQU (1 << 9)
CR4_OSXMMEXCPT EQU (1 << 10)

EFER_MSR       EQU 0xC0000080
EFER_LME       EQU (1 << 8)
EFER_NXE       EQU (1 << 11)

PTE_P          EQU (1 << 0)
PTE_RW         EQU (1 << 1)
PTE_PS         EQU (1 << 7)          ; 2 MiB page in a PD entry
PTE_NX_HI      EQU (1 << 31)         ; NX is bit 63 = bit 31 of the high dword

KERNEL_CS      EQU 0x08
KERNEL_DS      EQU 0x10
TSS_SEL        EQU 0x28
TSS_SIZE       EQU 104

SECTION .multiboot progbits alloc noexec nowrite align=8
ALIGN 4
    dd MB1_MAGIC
    dd MB1_FLAGS
    dd MB1_CHECKSUM

ALIGN 8
mb2_header_start:
    dd MB2_MAGIC
    dd MB2_ARCH
    dd MB2_LEN
    dd MB2_CHECKSUM
    ; End tag (type=0, flags=0, size=8)
    dw 0
    dw 0
    dd 8
mb2_header_end:

SECTION .text
ALIGN 16
_start:
    cli
    cld

    ; Keep the loader's magic (EAX) and info pointer (EBX) in memory: every
    ; general register is needed as scratch below, and the upper halves of
    ; 64-bit registers are undefined after the switch to long mode.
    mov [mb_magic], eax
    mov [mb_info], ebx

    ; Zero .bss (page tables, TSS, stacks). No stack is used before this.
    mov edi, __bss_start
    mov ecx, __bss_end
    sub ecx, edi
    shr ecx, 2
    xor eax, eax
    rep stosd

    ; Validate Multiboot v1 or v2 magic
    mov eax, [mb_magic]
    cmp eax, MB1_BOOT_MAGIC
    je .magic_ok
    cmp eax, MB2_BOOT_MAGIC
    je .magic_ok
    jmp .halt32

.magic_ok:
    ; Enable A20 via fast A20 port 0x92 if bit 1 is clear (bit 0 = reset: keep 0)
    in al, 0x92
    test al, 2
    jnz .a20_ready
    or al, 2
    and al, 0xFE
    out 0x92, al

.a20_ready:
    ; PML4[0] -> pdpt_low (identity), PML4[256] -> pdpt_high (HHDM)
    mov eax, pdpt_low
    or eax, (PTE_P | PTE_RW)
    mov [pml4_table + 0 * 8], eax

    mov eax, pdpt_high
    or eax, (PTE_P | PTE_RW)
    mov [pml4_table + 256 * 8], eax

    ; PDPT[0..3] -> pd_tables[0..3] in both PDPTs (4 x 1 GiB)
    xor ecx, ecx
.wire_pdpts:
    mov edx, ecx
    shl edx, 12                         ; ecx * 4096
    add edx, pd_tables
    or edx, (PTE_P | PTE_RW)
    mov [pdpt_low + ecx * 8], edx
    mov [pdpt_high + ecx * 8], edx
    inc ecx
    cmp ecx, 4
    jb .wire_pdpts

    ; PD entry 0 -> pt_low (4 KiB pages for 0..2 MiB). A non-leaf entry must
    ; not carry NX, or it would make the whole 2 MiB range non-executable.
    mov eax, pt_low
    or eax, (PTE_P | PTE_RW)
    mov [pd_tables], eax

    ; PD entries 1..2047: 2 MiB pages, writable, NX
    mov ecx, 1
.fill_pds:
    mov eax, ecx
    shl eax, 21                         ; low 32 bits of (ecx * 2 MiB)
    or eax, (PTE_P | PTE_RW | PTE_PS)
    mov edx, ecx
    shr edx, 11                         ; high 32 bits of (ecx * 2 MiB)
    or edx, PTE_NX_HI
    mov [pd_tables + ecx * 8], eax
    mov [pd_tables + ecx * 8 + 4], edx
    inc ecx
    cmp ecx, 2048
    jb .fill_pds

    ; PT entries 1..511 (entry 0 stays zero: page 0 is not present)
    mov ecx, 1
.fill_pt:
    mov eax, ecx
    shl eax, 12                         ; physical address = ecx * 4 KiB
    cmp eax, __text_start
    jb .pt_data
    cmp eax, __text_end
    jae .pt_not_text
    or eax, PTE_P                       ; .text: read-only, executable
    xor edx, edx
    jmp .pt_store
.pt_not_text:
    cmp eax, __rodata_start
    jb .pt_data
    cmp eax, __rodata_end
    jae .pt_data
    or eax, PTE_P                       ; .rodata: read-only, NX
    mov edx, PTE_NX_HI
    jmp .pt_store
.pt_data:
    or eax, (PTE_P | PTE_RW)            ; everything else: writable, NX
    mov edx, PTE_NX_HI
.pt_store:
    mov [pt_low + ecx * 8], eax
    mov [pt_low + ecx * 8 + 4], edx
    inc ecx
    cmp ecx, 512
    jb .fill_pt

    mov eax, pml4_table
    mov cr3, eax

    ; Enable PAE in CR4
    mov eax, cr4
    or eax, CR4_PAE
    mov cr4, eax

    ; Enable Long Mode (LME) and NX (NXE) in IA32_EFER
    mov ecx, EFER_MSR
    rdmsr
    or eax, (EFER_LME | EFER_NXE)
    wrmsr

    ; Enable paging; with EFER.LME set this activates long mode (compat mode)
    mov eax, cr0
    or eax, (CR0_PE | CR0_PG)
    mov cr0, eax

    ; Load the 64-bit GDT and far-jump to the 64-bit code segment
    lgdt [gdt64_ptr_32]
    jmp KERNEL_CS:long_mode_entry

.halt32:
    cli
    hlt
    jmp .halt32

BITS 64
long_mode_entry:
    mov ax, KERNEL_DS
    mov ds, ax
    mov es, ax
    mov ss, ax
    xor eax, eax
    mov fs, ax
    mov gs, ax

    ; 16-byte aligned stack (boot_stack_top is at a 16-byte offset in .bss)
    lea rsp, [rel boot_stack_top]

    ; CR0: EM=0 (before any x87/SSE instruction), MP=1, NE=1, WP=1
    mov rax, cr0
    and rax, ~CR0_EM
    or  rax, (CR0_MP | CR0_NE | CR0_WP)
    mov cr0, rax

    ; CR4: OSFXSR=1, OSXMMEXCPT=1
    mov rax, cr4
    or  rax, (CR4_OSFXSR | CR4_OSXMMEXCPT)
    mov cr4, rax

    fninit

    ; MXCSR = 0x9FC0: FTZ + DAZ + all SSE exceptions masked
    sub rsp, 16
    mov dword [rsp], 0x00009FC0
    ldmxcsr [rsp]
    add rsp, 16

    ; Build the 16-byte TSS descriptor at gdt64 + TSS_SEL:
    ;   dword0 = base[15:0] << 16 | limit[15:0]
    ;   dword1 = base[31:24] << 24 | limit[19:16] << 16 | 0x89 << 8 | base[23:16]
    ;   dword2 = base[63:32]
    ;   dword3 = 0
    ; Type 0x89 = present, DPL 0, available 64-bit TSS.
    lea rax, [rel tss64]
    lea rdx, [rel gdt64 + TSS_SEL]
    mov ecx, eax
    shl ecx, 16
    or ecx, (TSS_SIZE - 1)
    mov [rdx], ecx
    mov ecx, eax
    shr ecx, 16
    and ecx, 0xFF
    or ecx, 0x8900
    mov r8d, eax
    and r8d, 0xFF000000
    or ecx, r8d
    mov [rdx + 4], ecx
    mov rcx, rax
    shr rcx, 32
    mov [rdx + 8], ecx
    mov dword [rdx + 12], 0

    ; No I/O permission bitmap: IOPB offset = TSS size
    mov word [rax + 102], TSS_SIZE

    lgdt [rel gdt64_ptr]
    mov ax, TSS_SEL
    ltr ax

    ; kernel_main(magic, info_ptr); 32-bit loads zero-extend into RDI/RSI
    mov edi, [rel mb_magic]
    mov esi, [rel mb_info]
    call kernel_main

.halt64:
    cli
    hlt
    jmp .halt64

; The GDT lives in .data, not .rodata: the CPU writes the TSS busy bit and
; segment accessed bits into it.
SECTION .data
ALIGN 16
gdt64:
    dq 0x0000000000000000               ; 0x00: Null descriptor
    dq 0x00AF9A000000FFFF               ; 0x08: Kernel Code (64-bit, DPL=0, exec/read)
    dq 0x00CF92000000FFFF               ; 0x10: Kernel Data (DPL=0, read/write)
    dq 0x00AFFA000000FFFF               ; 0x18: User Code (64-bit, DPL=3, exec/read)
    dq 0x00CFF2000000FFFF               ; 0x20: User Data (DPL=3, read/write)
    dq 0x0000000000000000               ; 0x28: TSS low 8 bytes (built at boot)
    dq 0x0000000000000000               ; 0x30: TSS high 8 bytes (built at boot)
gdt64_end:

gdt64_ptr_32:
    dw gdt64_end - gdt64 - 1
    dd gdt64

ALIGN 8
gdt64_ptr:
    dw gdt64_end - gdt64 - 1
    dq gdt64

ALIGN 4
mb_magic:
    dd 0
mb_info:
    dd 0

; Alignment comes from the section (4096) plus reservation sizes that are all
; multiples of 16, so no ALIGNB is needed (NASM 3.01's ALIGNB macro trips
; -Wall -Werror with "unknown warning name: push/pop").
SECTION .bss nobits alloc noexec write align=4096
pml4_table:
    resb 4096
pdpt_low:
    resb 4096
pdpt_high:
    resb 4096
pd_tables:
    resb 4096 * 4
pt_low:
    resb 4096

tss64:                                  ; 16-byte aligned (offset 9 * 4096)
    resb TSS_SIZE
    resb 112 - TSS_SIZE                 ; pad to a multiple of 16

boot_stack_bottom:                      ; 16-byte aligned
    resb 16384
boot_stack_top:
