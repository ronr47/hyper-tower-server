pub use polyglot_header::{
    build_elf64_exec, CodeStream, Elf64Ehdr, Elf64Phdr, StreamError, ELFCLASS64, ELFDATA2LSB,
    ELFMAG, ELF64_EHDR_SIZE, ELF64_PHDR_SIZE, EM_X86_64, ET_EXEC, EV_CURRENT, PAGE_SIZE, PF_R,
    PF_W, PF_X, PT_LOAD,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reexports_elf64_builder() {
        let code: [u8; 12] = [
            0xbf, 0x42, 0x00, 0x00, 0x00,
            0xb8, 0x3c, 0x00, 0x00, 0x00,
            0x0f, 0x05,
        ];
        let bin = build_elf64_exec(0x0040_1000, &code, 0x2000).expect("valid ELF64");
        assert_eq!(&bin[0..4], &ELFMAG);
        assert_eq!(&bin[PAGE_SIZE as usize..PAGE_SIZE as usize + code.len()], &code);
    }
}
