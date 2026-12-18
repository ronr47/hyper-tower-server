/* linker.ld — load the kernel at 1 MiB, one PT_LOAD segment per permission
 * set, each 4 KiB aligned so boot.asm can map them with W^X permissions. */
ENTRY(_start)

PHDRS
{
    boot   PT_LOAD FLAGS(4);   /* R   : multiboot headers */
    text   PT_LOAD FLAGS(5);   /* R X */
    rodata PT_LOAD FLAGS(4);   /* R   */
    data   PT_LOAD FLAGS(6);   /* R W : .data + .bss */
}

SECTIONS
{
    . = 1M;
    _kernel_start = .;

    .multiboot : { KEEP(*(.multiboot)) } :boot

    . = ALIGN(4K);
    __text_start = .;
    .text : { *(.text .text.*) } :text
    . = ALIGN(4K);
    __text_end = .;

    __rodata_start = .;
    .rodata : { *(.rodata .rodata.*) } :rodata
    . = ALIGN(4K);
    __rodata_end = .;

    .data : { *(.data .data.*) } :data
    .bss ALIGN(16) : {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(16);
        __bss_end = .;
    } :data

    . = ALIGN(4K);
    _kernel_end = .;

    /DISCARD/ : {
        *(.comment)
        *(.note .note.*)
        *(.eh_frame .eh_frame_hdr)
    }
}
