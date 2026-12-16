use std::fmt;

pub const PAGE_SIZE: u64 = 0x1000;
pub const ELF64_EHDR_SIZE: usize = 64;
pub const ELF64_PHDR_SIZE: usize = 56;

pub const ELFMAG: [u8; 4] = [0x7f, b'E', b'L', b'F'];
pub const ELFCLASS64: u8 = 2;
pub const ELFDATA2LSB: u8 = 1;
pub const EV_CURRENT: u8 = 1;
pub const ET_EXEC: u16 = 2;
pub const EM_X86_64: u16 = 62;
pub const PT_LOAD: u32 = 1;
pub const PF_R: u32 = 4;
pub const PF_W: u32 = 2;
pub const PF_X: u32 = 1;

pub const DOS_HEADER_SIZE: usize = 64;
pub const PE_SIGNATURE_SIZE: usize = 4;
pub const PE_FILE_HEADER_SIZE: usize = 20;
pub const PE_OPTIONAL_HEADER64_SIZE: usize = 240;
pub const PE_SECTION_HEADER_SIZE: usize = 40;
pub const PE_NUM_DATA_DIRECTORIES: usize = 16;

pub const DOS_MAGIC_MZ: u16 = 0x5a4d;
pub const PE_SIGNATURE_BYTES: [u8; 4] = [b'P', b'E', 0x00, 0x00];
pub const PE_MACHINE_AMD64: u16 = 0x8664;
pub const PE32_PLUS_MAGIC: u16 = 0x020b;
pub const PE_DEFAULT_SECTION_ALIGN: u32 = 0x1000;
pub const PE_DEFAULT_FILE_ALIGN: u32 = 0x0200;
pub const PE_SUBSYSTEM_WINDOWS_CUI: u16 = 3;
pub const PE_SUBSYSTEM_EFI_APPLICATION: u16 = 10;

pub const IMAGE_SCN_CNT_CODE: u32 = 0x0000_0020;
pub const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;
pub const IMAGE_SCN_MEM_READ: u32 = 0x4000_0000;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elf64Ehdr {
    pub e_ident: [u8; 16],
    pub e_type: u16,
    pub e_machine: u16,
    pub e_version: u32,
    pub e_entry: u64,
    pub e_phoff: u64,
    pub e_shoff: u64,
    pub e_flags: u32,
    pub e_ehsize: u16,
    pub e_phentsize: u16,
    pub e_phnum: u16,
    pub e_shentsize: u16,
    pub e_shnum: u16,
    pub e_shstrndx: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Elf64Phdr {
    pub p_type: u32,
    pub p_flags: u32,
    pub p_offset: u64,
    pub p_vaddr: u64,
    pub p_paddr: u64,
    pub p_filesz: u64,
    pub p_memsz: u64,
    pub p_align: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DosHeader {
    pub e_magic: u16,
    pub e_cblp: u16,
    pub e_cp: u16,
    pub e_crlc: u16,
    pub e_cparhdr: u16,
    pub e_minalloc: u16,
    pub e_maxalloc: u16,
    pub e_ss: u16,
    pub e_sp: u16,
    pub e_csum: u16,
    pub e_ip: u16,
    pub e_cs: u16,
    pub e_lfarlc: u16,
    pub e_ovno: u16,
    pub e_res: [u16; 4],
    pub e_oemid: u16,
    pub e_oeminfo: u16,
    pub e_res2: [u16; 10],
    pub e_lfanew: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeFileHeader {
    pub machine: u16,
    pub number_of_sections: u16,
    pub time_date_stamp: u32,
    pub pointer_to_symbol_table: u32,
    pub number_of_symbols: u32,
    pub size_of_optional_header: u16,
    pub characteristics: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeDataDirectory {
    pub virtual_address: u32,
    pub size: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeOptionalHeader64 {
    pub magic: u16,
    pub major_linker_version: u8,
    pub minor_linker_version: u8,
    pub size_of_code: u32,
    pub size_of_initialized_data: u32,
    pub size_of_uninitialized_data: u32,
    pub address_of_entry_point: u32,
    pub base_of_code: u32,
    pub image_base: u64,
    pub section_alignment: u32,
    pub file_alignment: u32,
    pub major_operating_system_version: u16,
    pub minor_operating_system_version: u16,
    pub major_image_version: u16,
    pub minor_image_version: u16,
    pub major_subsystem_version: u16,
    pub minor_subsystem_version: u16,
    pub win32_version_value: u32,
    pub size_of_image: u32,
    pub size_of_headers: u32,
    pub check_sum: u32,
    pub subsystem: u16,
    pub dll_characteristics: u16,
    pub size_of_stack_reserve: u64,
    pub size_of_stack_commit: u64,
    pub size_of_heap_reserve: u64,
    pub size_of_heap_commit: u64,
    pub loader_flags: u32,
    pub number_of_rva_and_sizes: u32,
    pub data_directories: [PeDataDirectory; PE_NUM_DATA_DIRECTORIES],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeSectionHeader {
    pub name: [u8; 8],
    pub virtual_size: u32,
    pub virtual_address: u32,
    pub size_of_raw_data: u32,
    pub pointer_to_raw_data: u32,
    pub pointer_to_relocations: u32,
    pub pointer_to_linenumbers: u32,
    pub number_of_relocations: u16,
    pub number_of_linenumbers: u16,
    pub characteristics: u32,
}

const _: () = assert!(size_of::<Elf64Ehdr>() == ELF64_EHDR_SIZE);
const _: () = assert!(size_of::<Elf64Phdr>() == ELF64_PHDR_SIZE);
const _: () = assert!(align_of::<Elf64Ehdr>() == 8);
const _: () = assert!(align_of::<Elf64Phdr>() == 8);
const _: () = assert!(size_of::<DosHeader>() == DOS_HEADER_SIZE);
const _: () = assert!(size_of::<PeFileHeader>() == PE_FILE_HEADER_SIZE);
const _: () = assert!(size_of::<PeDataDirectory>() == 8);
const _: () = assert!(size_of::<PeOptionalHeader64>() == PE_OPTIONAL_HEADER64_SIZE);
const _: () = assert!(size_of::<PeSectionHeader>() == PE_SECTION_HEADER_SIZE);

#[derive(Debug, PartialEq, Eq)]
pub enum StreamError {
    CapacityExceeded { needed: usize, cap: usize },
    AlignmentInvariant { offset: u64, vaddr: u64, align: u64 },
    InvalidAlignment(usize),
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CapacityExceeded { needed, cap } => {
                write!(f, "stream capacity exceeded: needed {needed}, cap {cap}")
            }
            Self::AlignmentInvariant { offset, vaddr, align } => {
                write!(
                    f,
                    "segment alignment mismatch: offset={offset:#x}, vaddr={vaddr:#x}, align={align:#x}"
                )
            }
            Self::InvalidAlignment(align) => {
                write!(f, "alignment must be a non-zero power of two, got {align:#x}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeStream {
    buf: Vec<u8>,
    max_len: usize,
}

impl CodeStream {
    pub fn with_capacity(max_len: usize) -> Self {
        Self {
            buf: Vec::with_capacity(max_len.min(65536)),
            max_len,
        }
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }

    fn reserve_exact(&mut self, add: usize) -> Result<(), StreamError> {
        let needed = self.buf.len().saturating_add(add);
        if needed > self.max_len {
            return Err(StreamError::CapacityExceeded {
                needed,
                cap: self.max_len,
            });
        }
        Ok(())
    }

    pub fn write_u8(&mut self, v: u8) -> Result<(), StreamError> {
        self.reserve_exact(1)?;
        self.buf.push(v);
        Ok(())
    }

    pub fn write_u16_le(&mut self, v: u16) -> Result<(), StreamError> {
        self.reserve_exact(2)?;
        self.buf.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }

    pub fn write_u32_le(&mut self, v: u32) -> Result<(), StreamError> {
        self.reserve_exact(4)?;
        self.buf.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }

    pub fn write_u64_le(&mut self, v: u64) -> Result<(), StreamError> {
        self.reserve_exact(8)?;
        self.buf.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), StreamError> {
        self.reserve_exact(bytes.len())?;
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    pub fn align_to(&mut self, align: usize, pad_byte: u8) -> Result<(), StreamError> {
        if align == 0 || !align.is_power_of_two() {
            return Err(StreamError::InvalidAlignment(align));
        }
        let cur = self.buf.len();
        let aligned = cur.checked_add(align - 1).ok_or(StreamError::CapacityExceeded {
            needed: usize::MAX,
            cap: self.max_len,
        })? & !(align - 1);
        let pad = aligned - cur;
        self.reserve_exact(pad)?;
        self.buf.resize(aligned, pad_byte);
        Ok(())
    }

    pub fn write_ehdr(&mut self, ehdr: &Elf64Ehdr) -> Result<(), StreamError> {
        self.write_bytes(&ehdr.e_ident)?;
        self.write_u16_le(ehdr.e_type)?;
        self.write_u16_le(ehdr.e_machine)?;
        self.write_u32_le(ehdr.e_version)?;
        self.write_u64_le(ehdr.e_entry)?;
        self.write_u64_le(ehdr.e_phoff)?;
        self.write_u64_le(ehdr.e_shoff)?;
        self.write_u32_le(ehdr.e_flags)?;
        self.write_u16_le(ehdr.e_ehsize)?;
        self.write_u16_le(ehdr.e_phentsize)?;
        self.write_u16_le(ehdr.e_phnum)?;
        self.write_u16_le(ehdr.e_shentsize)?;
        self.write_u16_le(ehdr.e_shnum)?;
        self.write_u16_le(ehdr.e_shstrndx)?;
        Ok(())
    }

    pub fn write_phdr(&mut self, phdr: &Elf64Phdr) -> Result<(), StreamError> {
        if phdr.p_align != 0
            && (phdr.p_offset % phdr.p_align) != (phdr.p_vaddr % phdr.p_align)
        {
            return Err(StreamError::AlignmentInvariant {
                offset: phdr.p_offset,
                vaddr: phdr.p_vaddr,
                align: phdr.p_align,
            });
        }
        self.write_u32_le(phdr.p_type)?;
        self.write_u32_le(phdr.p_flags)?;
        self.write_u64_le(phdr.p_offset)?;
        self.write_u64_le(phdr.p_vaddr)?;
        self.write_u64_le(phdr.p_paddr)?;
        self.write_u64_le(phdr.p_filesz)?;
        self.write_u64_le(phdr.p_memsz)?;
        self.write_u64_le(phdr.p_align)?;
        Ok(())
    }

    pub fn write_dos_header(&mut self, hdr: &DosHeader) -> Result<(), StreamError> {
        self.write_u16_le(hdr.e_magic)?;
        self.write_u16_le(hdr.e_cblp)?;
        self.write_u16_le(hdr.e_cp)?;
        self.write_u16_le(hdr.e_crlc)?;
        self.write_u16_le(hdr.e_cparhdr)?;
        self.write_u16_le(hdr.e_minalloc)?;
        self.write_u16_le(hdr.e_maxalloc)?;
        self.write_u16_le(hdr.e_ss)?;
        self.write_u16_le(hdr.e_sp)?;
        self.write_u16_le(hdr.e_csum)?;
        self.write_u16_le(hdr.e_ip)?;
        self.write_u16_le(hdr.e_cs)?;
        self.write_u16_le(hdr.e_lfarlc)?;
        self.write_u16_le(hdr.e_ovno)?;
        for w in hdr.e_res {
            self.write_u16_le(w)?;
        }
        self.write_u16_le(hdr.e_oemid)?;
        self.write_u16_le(hdr.e_oeminfo)?;
        for w in hdr.e_res2 {
            self.write_u16_le(w)?;
        }
        self.write_u32_le(hdr.e_lfanew as u32)?;
        Ok(())
    }

    pub fn write_pe_file_header(&mut self, hdr: &PeFileHeader) -> Result<(), StreamError> {
        self.write_bytes(&PE_SIGNATURE_BYTES)?;
        self.write_u16_le(hdr.machine)?;
        self.write_u16_le(hdr.number_of_sections)?;
        self.write_u32_le(hdr.time_date_stamp)?;
        self.write_u32_le(hdr.pointer_to_symbol_table)?;
        self.write_u32_le(hdr.number_of_symbols)?;
        self.write_u16_le(hdr.size_of_optional_header)?;
        self.write_u16_le(hdr.characteristics)?;
        Ok(())
    }

    pub fn write_pe_optional_header64(
        &mut self,
        hdr: &PeOptionalHeader64,
    ) -> Result<(), StreamError> {
        if hdr.section_alignment == 0 || !hdr.section_alignment.is_power_of_two() {
            return Err(StreamError::InvalidAlignment(hdr.section_alignment as usize));
        }
        if hdr.file_alignment == 0 || !hdr.file_alignment.is_power_of_two() {
            return Err(StreamError::InvalidAlignment(hdr.file_alignment as usize));
        }
        self.write_u16_le(hdr.magic)?;
        self.write_u8(hdr.major_linker_version)?;
        self.write_u8(hdr.minor_linker_version)?;
        self.write_u32_le(hdr.size_of_code)?;
        self.write_u32_le(hdr.size_of_initialized_data)?;
        self.write_u32_le(hdr.size_of_uninitialized_data)?;
        self.write_u32_le(hdr.address_of_entry_point)?;
        self.write_u32_le(hdr.base_of_code)?;
        self.write_u64_le(hdr.image_base)?;
        self.write_u32_le(hdr.section_alignment)?;
        self.write_u32_le(hdr.file_alignment)?;
        self.write_u16_le(hdr.major_operating_system_version)?;
        self.write_u16_le(hdr.minor_operating_system_version)?;
        self.write_u16_le(hdr.major_image_version)?;
        self.write_u16_le(hdr.minor_image_version)?;
        self.write_u16_le(hdr.major_subsystem_version)?;
        self.write_u16_le(hdr.minor_subsystem_version)?;
        self.write_u32_le(hdr.win32_version_value)?;
        self.write_u32_le(hdr.size_of_image)?;
        self.write_u32_le(hdr.size_of_headers)?;
        self.write_u32_le(hdr.check_sum)?;
        self.write_u16_le(hdr.subsystem)?;
        self.write_u16_le(hdr.dll_characteristics)?;
        self.write_u64_le(hdr.size_of_stack_reserve)?;
        self.write_u64_le(hdr.size_of_stack_commit)?;
        self.write_u64_le(hdr.size_of_heap_reserve)?;
        self.write_u64_le(hdr.size_of_heap_commit)?;
        self.write_u32_le(hdr.loader_flags)?;
        self.write_u32_le(hdr.number_of_rva_and_sizes)?;
        for dir in hdr.data_directories {
            self.write_u32_le(dir.virtual_address)?;
            self.write_u32_le(dir.size)?;
        }
        Ok(())
    }

    pub fn write_pe_section_header(
        &mut self,
        sec: &PeSectionHeader,
        section_alignment: u32,
        file_alignment: u32,
    ) -> Result<(), StreamError> {
        if section_alignment == 0 || !section_alignment.is_power_of_two() {
            return Err(StreamError::InvalidAlignment(section_alignment as usize));
        }
        if file_alignment == 0 || !file_alignment.is_power_of_two() {
            return Err(StreamError::InvalidAlignment(file_alignment as usize));
        }
        if !sec.pointer_to_raw_data.is_multiple_of(file_alignment) {
            return Err(StreamError::AlignmentInvariant {
                offset: u64::from(sec.pointer_to_raw_data),
                vaddr: u64::from(sec.virtual_address),
                align: u64::from(file_alignment),
            });
        }
        if !sec.virtual_address.is_multiple_of(section_alignment) {
            return Err(StreamError::AlignmentInvariant {
                offset: u64::from(sec.pointer_to_raw_data),
                vaddr: u64::from(sec.virtual_address),
                align: u64::from(section_alignment),
            });
        }
        self.write_bytes(&sec.name)?;
        self.write_u32_le(sec.virtual_size)?;
        self.write_u32_le(sec.virtual_address)?;
        self.write_u32_le(sec.size_of_raw_data)?;
        self.write_u32_le(sec.pointer_to_raw_data)?;
        self.write_u32_le(sec.pointer_to_relocations)?;
        self.write_u32_le(sec.pointer_to_linenumbers)?;
        self.write_u16_le(sec.number_of_relocations)?;
        self.write_u16_le(sec.number_of_linenumbers)?;
        self.write_u32_le(sec.characteristics)?;
        Ok(())
    }
}

pub fn build_elf64_exec(entry_vaddr: u64, code: &[u8], max_len: usize) -> Result<Vec<u8>, StreamError> {
    let mut e_ident = [0u8; 16];
    e_ident[0..4].copy_from_slice(&ELFMAG);
    e_ident[4] = ELFCLASS64;
    e_ident[5] = ELFDATA2LSB;
    e_ident[6] = EV_CURRENT;

    let ehdr = Elf64Ehdr {
        e_ident,
        e_type: ET_EXEC,
        e_machine: EM_X86_64,
        e_version: u32::from(EV_CURRENT),
        e_entry: entry_vaddr,
        e_phoff: ELF64_EHDR_SIZE as u64,
        e_shoff: 0,
        e_flags: 0,
        e_ehsize: ELF64_EHDR_SIZE as u16,
        e_phentsize: ELF64_PHDR_SIZE as u16,
        e_phnum: 1,
        e_shentsize: 0,
        e_shnum: 0,
        e_shstrndx: 0,
    };

    let code_offset = PAGE_SIZE;
    let total_size = code_offset as usize + code.len();
    let phdr = Elf64Phdr {
        p_type: PT_LOAD,
        p_flags: PF_R | PF_X,
        p_offset: code_offset,
        p_vaddr: entry_vaddr,
        p_paddr: entry_vaddr,
        p_filesz: code.len() as u64,
        p_memsz: code.len() as u64,
        p_align: PAGE_SIZE,
    };

    let mut stream = CodeStream::with_capacity(max_len);
    stream.write_ehdr(&ehdr)?;
    stream.write_phdr(&phdr)?;
    stream.align_to(PAGE_SIZE as usize, 0x00)?;
    stream.write_bytes(code)?;
    debug_assert_eq!(stream.len(), total_size);
    Ok(stream.buf)
}

pub fn build_pe32_plus_stub(
    image_base: u64,
    code: &[u8],
    max_len: usize,
) -> Result<Vec<u8>, StreamError> {
    let raw_data_offset: u32 = PE_DEFAULT_FILE_ALIGN;
    let raw_size: u32 = ((code.len() as u32)
        .checked_add(PE_DEFAULT_FILE_ALIGN - 1)
        .ok_or(StreamError::CapacityExceeded {
            needed: usize::MAX,
            cap: max_len,
        })?)
        & !(PE_DEFAULT_FILE_ALIGN - 1);
    let text_rva: u32 = PE_DEFAULT_SECTION_ALIGN;
    let size_of_image: u32 = text_rva
        .checked_add(
            ((code.len() as u32)
                .checked_add(PE_DEFAULT_SECTION_ALIGN - 1)
                .ok_or(StreamError::CapacityExceeded {
                    needed: usize::MAX,
                    cap: max_len,
                })?)
                & !(PE_DEFAULT_SECTION_ALIGN - 1),
        )
        .ok_or(StreamError::CapacityExceeded {
            needed: usize::MAX,
            cap: max_len,
        })?;

    let dos = DosHeader {
        e_magic: DOS_MAGIC_MZ,
        e_cblp: 0,
        e_cp: 0,
        e_crlc: 0,
        e_cparhdr: 4,
        e_minalloc: 0,
        e_maxalloc: 0,
        e_ss: 0,
        e_sp: 0,
        e_csum: 0,
        e_ip: 0,
        e_cs: 0,
        e_lfarlc: DOS_HEADER_SIZE as u16,
        e_ovno: 0,
        e_res: [0; 4],
        e_oemid: 0,
        e_oeminfo: 0,
        e_res2: [0; 10],
        e_lfanew: DOS_HEADER_SIZE as i32,
    };

    let coff = PeFileHeader {
        machine: PE_MACHINE_AMD64,
        number_of_sections: 1,
        time_date_stamp: 0,
        pointer_to_symbol_table: 0,
        number_of_symbols: 0,
        size_of_optional_header: PE_OPTIONAL_HEADER64_SIZE as u16,
        characteristics: 0x0022,
    };

    let opt = PeOptionalHeader64 {
        magic: PE32_PLUS_MAGIC,
        major_linker_version: 1,
        minor_linker_version: 0,
        size_of_code: raw_size,
        size_of_initialized_data: 0,
        size_of_uninitialized_data: 0,
        address_of_entry_point: text_rva,
        base_of_code: text_rva,
        image_base,
        section_alignment: PE_DEFAULT_SECTION_ALIGN,
        file_alignment: PE_DEFAULT_FILE_ALIGN,
        major_operating_system_version: 6,
        minor_operating_system_version: 0,
        major_image_version: 1,
        minor_image_version: 0,
        major_subsystem_version: 6,
        minor_subsystem_version: 0,
        win32_version_value: 0,
        size_of_image,
        size_of_headers: PE_DEFAULT_FILE_ALIGN,
        check_sum: 0,
        subsystem: PE_SUBSYSTEM_WINDOWS_CUI,
        dll_characteristics: 0,
        size_of_stack_reserve: 0x10_0000,
        size_of_stack_commit: 0x1000,
        size_of_heap_reserve: 0x10_0000,
        size_of_heap_commit: 0x1000,
        loader_flags: 0,
        number_of_rva_and_sizes: PE_NUM_DATA_DIRECTORIES as u32,
        data_directories: [PeDataDirectory {
            virtual_address: 0,
            size: 0,
        }; PE_NUM_DATA_DIRECTORIES],
    };

    let mut name = [0u8; 8];
    name[..5].copy_from_slice(b".text");
    let sec = PeSectionHeader {
        name,
        virtual_size: code.len() as u32,
        virtual_address: text_rva,
        size_of_raw_data: raw_size,
        pointer_to_raw_data: raw_data_offset,
        pointer_to_relocations: 0,
        pointer_to_linenumbers: 0,
        number_of_relocations: 0,
        number_of_linenumbers: 0,
        characteristics: IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ,
    };

    let mut s = CodeStream::with_capacity(max_len);
    s.write_dos_header(&dos)?;
    s.write_pe_file_header(&coff)?;
    s.write_pe_optional_header64(&opt)?;
    s.write_pe_section_header(&sec, PE_DEFAULT_SECTION_ALIGN, PE_DEFAULT_FILE_ALIGN)?;
    s.align_to(PE_DEFAULT_FILE_ALIGN as usize, 0x00)?;
    s.write_bytes(code)?;
    s.align_to(PE_DEFAULT_FILE_ALIGN as usize, 0x00)?;
    Ok(s.buf)
}

pub fn build_elf64_pe32_plus_polyglot(
    pe_image_base: u64,
    elf_entry_vaddr: u64,
    code: &[u8],
    max_len: usize,
) -> Result<Vec<u8>, StreamError> {
    if !elf_entry_vaddr.is_multiple_of(PAGE_SIZE) {
        return Err(StreamError::AlignmentInvariant {
            offset: PAGE_SIZE,
            vaddr: elf_entry_vaddr,
            align: PAGE_SIZE,
        });
    }

    let raw_size: u32 = ((code.len() as u32)
        .checked_add(PE_DEFAULT_FILE_ALIGN - 1)
        .ok_or(StreamError::CapacityExceeded {
            needed: usize::MAX,
            cap: max_len,
        })?)
        & !(PE_DEFAULT_FILE_ALIGN - 1);

    let text_rva: u32 = PE_DEFAULT_SECTION_ALIGN;
    let size_of_image: u32 = text_rva
        .checked_add(
            ((code.len() as u32)
                .checked_add(PE_DEFAULT_SECTION_ALIGN - 1)
                .ok_or(StreamError::CapacityExceeded {
                    needed: usize::MAX,
                    cap: max_len,
                })?)
                & !(PE_DEFAULT_SECTION_ALIGN - 1),
        )
        .ok_or(StreamError::CapacityExceeded {
            needed: usize::MAX,
            cap: max_len,
        })?;

    let dos = DosHeader {
        e_magic: DOS_MAGIC_MZ,
        e_cblp: 0,
        e_cp: 0,
        e_crlc: 0,
        e_cparhdr: 4,
        e_minalloc: 0,
        e_maxalloc: 0,
        e_ss: 0,
        e_sp: 0,
        e_csum: 0,
        e_ip: 0,
        e_cs: 0,
        e_lfarlc: DOS_HEADER_SIZE as u16,
        e_ovno: 0,
        e_res: [0; 4],
        e_oemid: 0,
        e_oeminfo: 0,
        e_res2: [0; 10],
        e_lfanew: DOS_HEADER_SIZE as i32,
    };

    let coff = PeFileHeader {
        machine: PE_MACHINE_AMD64,
        number_of_sections: 1,
        time_date_stamp: 0,
        pointer_to_symbol_table: 0,
        number_of_symbols: 0,
        size_of_optional_header: PE_OPTIONAL_HEADER64_SIZE as u16,
        characteristics: 0x0022,
    };

    let opt = PeOptionalHeader64 {
        magic: PE32_PLUS_MAGIC,
        major_linker_version: 1,
        minor_linker_version: 0,
        size_of_code: raw_size,
        size_of_initialized_data: 0,
        size_of_uninitialized_data: 0,
        address_of_entry_point: text_rva,
        base_of_code: text_rva,
        image_base: pe_image_base,
        section_alignment: PE_DEFAULT_SECTION_ALIGN,
        file_alignment: PE_DEFAULT_FILE_ALIGN,
        major_operating_system_version: 6,
        minor_operating_system_version: 0,
        major_image_version: 1,
        minor_image_version: 0,
        major_subsystem_version: 6,
        minor_subsystem_version: 0,
        win32_version_value: 0,
        size_of_image,
        size_of_headers: PE_DEFAULT_FILE_ALIGN,
        check_sum: 0,
        subsystem: PE_SUBSYSTEM_WINDOWS_CUI,
        dll_characteristics: 0,
        size_of_stack_reserve: 0x10_0000,
        size_of_stack_commit: 0x1000,
        size_of_heap_reserve: 0x10_0000,
        size_of_heap_commit: 0x1000,
        loader_flags: 0,
        number_of_rva_and_sizes: PE_NUM_DATA_DIRECTORIES as u32,
        data_directories: [PeDataDirectory {
            virtual_address: 0,
            size: 0,
        }; PE_NUM_DATA_DIRECTORIES],
    };

    let mut sec_name = [0u8; 8];
    sec_name[..5].copy_from_slice(b".text");
    let sec = PeSectionHeader {
        name: sec_name,
        virtual_size: code.len() as u32,
        virtual_address: text_rva,
        size_of_raw_data: raw_size,
        pointer_to_raw_data: PAGE_SIZE as u32,
        pointer_to_relocations: 0,
        pointer_to_linenumbers: 0,
        number_of_relocations: 0,
        number_of_linenumbers: 0,
        characteristics: IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ,
    };

    let mut e_ident = [0u8; 16];
    e_ident[0..4].copy_from_slice(&ELFMAG);
    e_ident[4] = ELFCLASS64;
    e_ident[5] = ELFDATA2LSB;
    e_ident[6] = EV_CURRENT;

    let elf_phoff: u64 = (PE_DEFAULT_FILE_ALIGN as u64) + (ELF64_EHDR_SIZE as u64);
    let ehdr = Elf64Ehdr {
        e_ident,
        e_type: ET_EXEC,
        e_machine: EM_X86_64,
        e_version: u32::from(EV_CURRENT),
        e_entry: elf_entry_vaddr,
        e_phoff: elf_phoff,
        e_shoff: 0,
        e_flags: 0,
        e_ehsize: ELF64_EHDR_SIZE as u16,
        e_phentsize: ELF64_PHDR_SIZE as u16,
        e_phnum: 1,
        e_shentsize: 0,
        e_shnum: 0,
        e_shstrndx: 0,
    };

    let phdr = Elf64Phdr {
        p_type: PT_LOAD,
        p_flags: PF_R | PF_X,
        p_offset: PAGE_SIZE,
        p_vaddr: elf_entry_vaddr,
        p_paddr: elf_entry_vaddr,
        p_filesz: code.len() as u64,
        p_memsz: code.len() as u64,
        p_align: PAGE_SIZE,
    };

    let mut s = CodeStream::with_capacity(max_len);
    s.write_dos_header(&dos)?;
    s.write_pe_file_header(&coff)?;
    s.write_pe_optional_header64(&opt)?;
    s.write_pe_section_header(&sec, PE_DEFAULT_SECTION_ALIGN, PE_DEFAULT_FILE_ALIGN)?;
    s.align_to(PE_DEFAULT_FILE_ALIGN as usize, 0x00)?;
    s.write_ehdr(&ehdr)?;
    s.write_phdr(&phdr)?;
    s.align_to(PAGE_SIZE as usize, 0x00)?;
    s.write_bytes(code)?;
    Ok(s.buf)
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    UnexpectedEof { offset: usize, needed: usize, len: usize },
    InvalidMagic { offset: usize },
    InvalidHeaderSize { field: &'static str, expected: usize, actual: usize },
    InvalidAlignment { offset: u64, vaddr: u64, align: u64 },
    OutOfBoundsSegment { start: u64, end: u64, len: usize },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof { offset, needed, len } => {
                write!(f, "unexpected EOF at offset {offset:#x}: needed {needed}, len {len}")
            }
            Self::InvalidMagic { offset } => {
                write!(f, "invalid header magic at offset {offset:#x}")
            }
            Self::InvalidHeaderSize { field, expected, actual } => {
                write!(f, "invalid {field}: expected {expected}, got {actual}")
            }
            Self::InvalidAlignment { offset, vaddr, align } => {
                write!(
                    f,
                    "alignment check failed: offset={offset:#x}, vaddr={vaddr:#x}, align={align:#x}"
                )
            }
            Self::OutOfBoundsSegment { start, end, len } => {
                write!(f, "segment [{start:#x}..{end:#x}) exceeds buffer len {len:#x}")
            }
        }
    }
}

fn read_slice(buf: &[u8], off: usize, n: usize) -> Result<&[u8], ParseError> {
    let end = off.checked_add(n).ok_or(ParseError::UnexpectedEof {
        offset: off,
        needed: n,
        len: buf.len(),
    })?;
    if end > buf.len() {
        return Err(ParseError::UnexpectedEof {
            offset: off,
            needed: n,
            len: buf.len(),
        });
    }
    Ok(&buf[off..end])
}

fn read_u8_at(buf: &[u8], off: usize) -> Result<u8, ParseError> {
    Ok(read_slice(buf, off, 1)?[0])
}

fn read_u16_le_at(buf: &[u8], off: usize) -> Result<u16, ParseError> {
    let s = read_slice(buf, off, 2)?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32_le_at(buf: &[u8], off: usize) -> Result<u32, ParseError> {
    let s = read_slice(buf, off, 4)?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64_le_at(buf: &[u8], off: usize) -> Result<u64, ParseError> {
    let s = read_slice(buf, off, 8)?;
    Ok(u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
}

pub fn parse_elf64_ehdr(buf: &[u8], off: usize) -> Result<Elf64Ehdr, ParseError> {
    let raw_ident = read_slice(buf, off, 16)?;
    let mut e_ident = [0u8; 16];
    e_ident.copy_from_slice(raw_ident);
    if e_ident[0..4] != ELFMAG {
        return Err(ParseError::InvalidMagic { offset: off });
    }

    let ehdr = Elf64Ehdr {
        e_ident,
        e_type: read_u16_le_at(buf, off + 16)?,
        e_machine: read_u16_le_at(buf, off + 18)?,
        e_version: read_u32_le_at(buf, off + 20)?,
        e_entry: read_u64_le_at(buf, off + 24)?,
        e_phoff: read_u64_le_at(buf, off + 32)?,
        e_shoff: read_u64_le_at(buf, off + 40)?,
        e_flags: read_u32_le_at(buf, off + 48)?,
        e_ehsize: read_u16_le_at(buf, off + 52)?,
        e_phentsize: read_u16_le_at(buf, off + 54)?,
        e_phnum: read_u16_le_at(buf, off + 56)?,
        e_shentsize: read_u16_le_at(buf, off + 58)?,
        e_shnum: read_u16_le_at(buf, off + 60)?,
        e_shstrndx: read_u16_le_at(buf, off + 62)?,
    };

    if ehdr.e_ehsize as usize != ELF64_EHDR_SIZE {
        return Err(ParseError::InvalidHeaderSize {
            field: "e_ehsize",
            expected: ELF64_EHDR_SIZE,
            actual: ehdr.e_ehsize as usize,
        });
    }
    Ok(ehdr)
}

pub fn parse_elf64_phdr(buf: &[u8], off: usize) -> Result<Elf64Phdr, ParseError> {
    let _ = read_slice(buf, off, ELF64_PHDR_SIZE)?;
    let phdr = Elf64Phdr {
        p_type: read_u32_le_at(buf, off)?,
        p_flags: read_u32_le_at(buf, off + 4)?,
        p_offset: read_u64_le_at(buf, off + 8)?,
        p_vaddr: read_u64_le_at(buf, off + 16)?,
        p_paddr: read_u64_le_at(buf, off + 24)?,
        p_filesz: read_u64_le_at(buf, off + 32)?,
        p_memsz: read_u64_le_at(buf, off + 40)?,
        p_align: read_u64_le_at(buf, off + 48)?,
    };
    if phdr.p_align != 0 && (phdr.p_offset % phdr.p_align) != (phdr.p_vaddr % phdr.p_align) {
        return Err(ParseError::InvalidAlignment {
            offset: phdr.p_offset,
            vaddr: phdr.p_vaddr,
            align: phdr.p_align,
        });
    }
    Ok(phdr)
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParsedPe32Plus {
    pub dos: DosHeader,
    pub coff: PeFileHeader,
    pub opt: PeOptionalHeader64,
}

pub fn parse_pe32_plus_headers(buf: &[u8]) -> Result<ParsedPe32Plus, ParseError> {
    let _ = read_slice(buf, 0, DOS_HEADER_SIZE)?;
    let e_magic = read_u16_le_at(buf, 0)?;
    if e_magic != DOS_MAGIC_MZ {
        return Err(ParseError::InvalidMagic { offset: 0 });
    }

    let mut e_res = [0u16; 4];
    for (i, slot) in e_res.iter_mut().enumerate() {
        *slot = read_u16_le_at(buf, 28 + i * 2)?;
    }
    let mut e_res2 = [0u16; 10];
    for (i, slot) in e_res2.iter_mut().enumerate() {
        *slot = read_u16_le_at(buf, 40 + i * 2)?;
    }

    let dos = DosHeader {
        e_magic,
        e_cblp: read_u16_le_at(buf, 2)?,
        e_cp: read_u16_le_at(buf, 4)?,
        e_crlc: read_u16_le_at(buf, 6)?,
        e_cparhdr: read_u16_le_at(buf, 8)?,
        e_minalloc: read_u16_le_at(buf, 10)?,
        e_maxalloc: read_u16_le_at(buf, 12)?,
        e_ss: read_u16_le_at(buf, 14)?,
        e_sp: read_u16_le_at(buf, 16)?,
        e_csum: read_u16_le_at(buf, 18)?,
        e_ip: read_u16_le_at(buf, 20)?,
        e_cs: read_u16_le_at(buf, 22)?,
        e_lfarlc: read_u16_le_at(buf, 24)?,
        e_ovno: read_u16_le_at(buf, 26)?,
        e_res,
        e_oemid: read_u16_le_at(buf, 36)?,
        e_oeminfo: read_u16_le_at(buf, 38)?,
        e_res2,
        e_lfanew: read_u32_le_at(buf, 60)? as i32,
    };

    if dos.e_lfanew < 0 {
        return Err(ParseError::InvalidMagic { offset: 60 });
    }
    let pe_off = dos.e_lfanew as usize;
    let sig = read_slice(buf, pe_off, PE_SIGNATURE_SIZE)?;
    if sig != PE_SIGNATURE_BYTES {
        return Err(ParseError::InvalidMagic { offset: pe_off });
    }

    let coff_off = pe_off + PE_SIGNATURE_SIZE;
    let coff = PeFileHeader {
        machine: read_u16_le_at(buf, coff_off)?,
        number_of_sections: read_u16_le_at(buf, coff_off + 2)?,
        time_date_stamp: read_u32_le_at(buf, coff_off + 4)?,
        pointer_to_symbol_table: read_u32_le_at(buf, coff_off + 8)?,
        number_of_symbols: read_u32_le_at(buf, coff_off + 12)?,
        size_of_optional_header: read_u16_le_at(buf, coff_off + 16)?,
        characteristics: read_u16_le_at(buf, coff_off + 18)?,
    };

    if coff.size_of_optional_header as usize != PE_OPTIONAL_HEADER64_SIZE {
        return Err(ParseError::InvalidHeaderSize {
            field: "size_of_optional_header",
            expected: PE_OPTIONAL_HEADER64_SIZE,
            actual: coff.size_of_optional_header as usize,
        });
    }

    let opt_off = coff_off + PE_FILE_HEADER_SIZE;
    let _ = read_slice(buf, opt_off, PE_OPTIONAL_HEADER64_SIZE)?;
    let magic = read_u16_le_at(buf, opt_off)?;
    if magic != PE32_PLUS_MAGIC {
        return Err(ParseError::InvalidMagic { offset: opt_off });
    }

    let section_alignment = read_u32_le_at(buf, opt_off + 32)?;
    let file_alignment = read_u32_le_at(buf, opt_off + 36)?;
    if section_alignment == 0
        || !section_alignment.is_power_of_two()
        || file_alignment == 0
        || !file_alignment.is_power_of_two()
    {
        return Err(ParseError::InvalidAlignment {
            offset: u64::from(file_alignment),
            vaddr: u64::from(section_alignment),
            align: PAGE_SIZE,
        });
    }

    let mut data_directories = [PeDataDirectory {
        virtual_address: 0,
        size: 0,
    }; PE_NUM_DATA_DIRECTORIES];
    let dd_base = opt_off + 112;
    for (i, slot) in data_directories.iter_mut().enumerate() {
        let entry_off = dd_base + i * 8;
        *slot = PeDataDirectory {
            virtual_address: read_u32_le_at(buf, entry_off)?,
            size: read_u32_le_at(buf, entry_off + 4)?,
        };
    }

    let opt = PeOptionalHeader64 {
        magic,
        major_linker_version: read_u8_at(buf, opt_off + 2)?,
        minor_linker_version: read_u8_at(buf, opt_off + 3)?,
        size_of_code: read_u32_le_at(buf, opt_off + 4)?,
        size_of_initialized_data: read_u32_le_at(buf, opt_off + 8)?,
        size_of_uninitialized_data: read_u32_le_at(buf, opt_off + 12)?,
        address_of_entry_point: read_u32_le_at(buf, opt_off + 16)?,
        base_of_code: read_u32_le_at(buf, opt_off + 20)?,
        image_base: read_u64_le_at(buf, opt_off + 24)?,
        section_alignment,
        file_alignment,
        major_operating_system_version: read_u16_le_at(buf, opt_off + 40)?,
        minor_operating_system_version: read_u16_le_at(buf, opt_off + 42)?,
        major_image_version: read_u16_le_at(buf, opt_off + 44)?,
        minor_image_version: read_u16_le_at(buf, opt_off + 46)?,
        major_subsystem_version: read_u16_le_at(buf, opt_off + 48)?,
        minor_subsystem_version: read_u16_le_at(buf, opt_off + 50)?,
        win32_version_value: read_u32_le_at(buf, opt_off + 52)?,
        size_of_image: read_u32_le_at(buf, opt_off + 56)?,
        size_of_headers: read_u32_le_at(buf, opt_off + 60)?,
        check_sum: read_u32_le_at(buf, opt_off + 64)?,
        subsystem: read_u16_le_at(buf, opt_off + 68)?,
        dll_characteristics: read_u16_le_at(buf, opt_off + 70)?,
        size_of_stack_reserve: read_u64_le_at(buf, opt_off + 72)?,
        size_of_stack_commit: read_u64_le_at(buf, opt_off + 80)?,
        size_of_heap_reserve: read_u64_le_at(buf, opt_off + 88)?,
        size_of_heap_commit: read_u64_le_at(buf, opt_off + 96)?,
        loader_flags: read_u32_le_at(buf, opt_off + 104)?,
        number_of_rva_and_sizes: read_u32_le_at(buf, opt_off + 108)?,
        data_directories,
    };

    Ok(ParsedPe32Plus { dos, coff, opt })
}

pub fn validate_polyglot_layout(
    buf: &[u8],
) -> Result<(ParsedPe32Plus, Elf64Ehdr, Elf64Phdr), ParseError> {
    let pe = parse_pe32_plus_headers(buf)?;
    let elf_off = PE_DEFAULT_FILE_ALIGN as usize;
    let ehdr = parse_elf64_ehdr(buf, elf_off)?;

    if (ehdr.e_phentsize as usize) != ELF64_PHDR_SIZE || ehdr.e_phnum == 0 {
        return Err(ParseError::InvalidHeaderSize {
            field: "e_phentsize",
            expected: ELF64_PHDR_SIZE,
            actual: ehdr.e_phentsize as usize,
        });
    }

    let phdr = parse_elf64_phdr(buf, ehdr.e_phoff as usize)?;
    let seg_end = phdr.p_offset.saturating_add(phdr.p_filesz);
    if seg_end > buf.len() as u64 {
        return Err(ParseError::OutOfBoundsSegment {
            start: phdr.p_offset,
            end: seg_end,
            len: buf.len(),
        });
    }
    Ok((pe, ehdr, phdr))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum R2Op {
    MovImm32 { reg: u8, imm: u32 },
    AddImm32 { reg: u8, imm: u32 },
    Syscall,
    Ret,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct R2LoweringStream {
    pub code: CodeStream,
}

impl R2LoweringStream {
    pub fn with_capacity(max_len: usize) -> Self {
        Self {
            code: CodeStream::with_capacity(max_len),
        }
    }

    pub fn emit_op(&mut self, op: R2Op) -> Result<(), StreamError> {
        match op {
            R2Op::MovImm32 { reg, imm } => {
                self.code.write_u8(0xb8 | (reg & 0x07))?;
                self.code.write_u32_le(imm)?;
            }
            R2Op::AddImm32 { reg, imm } => {
                self.code.write_u8(0x48)?;
                self.code.write_u8(0x81)?;
                self.code.write_u8(0xc0 | (reg & 0x07))?;
                self.code.write_u32_le(imm)?;
            }
            R2Op::Syscall => {
                self.code.write_u8(0x0f)?;
                self.code.write_u8(0x05)?;
            }
            R2Op::Ret => {
                self.code.write_u8(0xc3)?;
            }
        }
        Ok(())
    }

    pub fn emit_ops(&mut self, ops: &[R2Op]) -> Result<(), StreamError> {
        for op in ops {
            self.emit_op(*op)?;
        }
        Ok(())
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.code.buf
    }
}

pub fn lower_r2_to_stream(ops: &[R2Op], max_len: usize) -> Result<Vec<u8>, StreamError> {
    let mut lowerer = R2LoweringStream::with_capacity(max_len);
    lowerer.emit_ops(ops)?;
    Ok(lowerer.into_bytes())
}

pub fn build_polyglot_from_r2(
    pe_image_base: u64,
    elf_entry_vaddr: u64,
    ops: &[R2Op],
    max_len: usize,
) -> Result<Vec<u8>, StreamError> {
    let code = lower_r2_to_stream(ops, max_len)?;
    build_elf64_pe32_plus_polyglot(pe_image_base, elf_entry_vaddr, &code, max_len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_valid_elf64_and_enforces_bounds() {
        let exit_0x42: [u8; 12] = [
            0xbf, 0x42, 0x00, 0x00, 0x00,
            0xb8, 0x3c, 0x00, 0x00, 0x00,
            0x0f, 0x05,
        ];
        let img = build_elf64_exec(0x0040_1000, &exit_0x42, 0x2000).expect("valid image");
        assert_eq!(&img[0..4], &ELFMAG);
        assert_eq!(img.len(), (PAGE_SIZE as usize) + exit_0x42.len());
        assert_eq!(&img[0x1000..0x100c], &exit_0x42);

        let err = build_elf64_exec(0x0040_1000, &exit_0x42, 0x1005).expect_err("must cap");
        assert!(matches!(err, StreamError::CapacityExceeded { .. }));
    }

    #[test]
    fn rejects_misaligned_phdr() {
        let mut s = CodeStream::with_capacity(256);
        let bad = Elf64Phdr {
            p_type: PT_LOAD,
            p_flags: PF_R,
            p_offset: 0x1000,
            p_vaddr: 0x40_1004,
            p_paddr: 0x40_1004,
            p_filesz: 4,
            p_memsz: 4,
            p_align: PAGE_SIZE,
        };
        assert!(matches!(
            s.write_phdr(&bad),
            Err(StreamError::AlignmentInvariant { .. })
        ));
    }

    #[test]
    fn lowers_r2_ops_into_valid_polyglot_binary() {
        let ops = [
            R2Op::MovImm32 { reg: 7, imm: 0x42 },
            R2Op::MovImm32 { reg: 0, imm: 60 },
            R2Op::Syscall,
        ];
        let img = build_polyglot_from_r2(0x0000_0001_4000_0000, 0x0040_1000, &ops, 0x2000)
            .expect("polyglot image built from .r2 stream");

        let (pe, ehdr, phdr) =
            validate_polyglot_layout(&img).expect("built polyglot passes layout validation");
        assert_eq!(pe.dos.e_magic, DOS_MAGIC_MZ);
        assert_eq!(pe.opt.magic, PE32_PLUS_MAGIC);
        assert_eq!(ehdr.e_entry, 0x0040_1000);
        assert_eq!(phdr.p_offset, PAGE_SIZE);
        assert_eq!(phdr.p_filesz, 12);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rel32Fixup {
    pub rel32_offset: usize,
    pub next_insn_offset: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct R2LabelLoweringStream {
    pub stream: R2LoweringStream,
    labels: Vec<(String, usize)>,
    pending: Vec<(String, Rel32Fixup)>,
}

impl R2LabelLoweringStream {
    pub fn with_capacity(max_len: usize) -> Self {
        Self {
            stream: R2LoweringStream::with_capacity(max_len),
            labels: Vec::new(),
            pending: Vec::new(),
        }
    }

    pub fn offset(&self) -> usize {
        self.stream.code.len()
    }

    pub fn emit_op(&mut self, op: R2Op) -> Result<(), StreamError> {
        self.stream.emit_op(op)
    }

    pub fn bind_label(&mut self, name: &str) -> Result<(), StreamError> {
        if self.labels.iter().any(|(k, _)| k == name) {
            return Err(StreamError::InvalidAlignment(self.offset()));
        }
        self.labels.push((name.to_string(), self.offset()));
        Ok(())
    }

    pub fn emit_jmp_rel32(&mut self, label: &str) -> Result<(), StreamError> {
        self.stream.code.write_u8(0xe9)?;
        let rel32_offset = self.offset();
        self.stream.code.write_u32_le(0)?;
        let next_insn_offset = self.offset();
        self.pending.push((
            label.to_string(),
            Rel32Fixup {
                rel32_offset,
                next_insn_offset,
            },
        ));
        Ok(())
    }

    pub fn emit_jcc_rel32(&mut self, cc: u8, label: &str) -> Result<(), StreamError> {
        self.stream.code.write_u8(0x0f)?;
        self.stream.code.write_u8(cc)?;
        let rel32_offset = self.offset();
        self.stream.code.write_u32_le(0)?;
        let next_insn_offset = self.offset();
        self.pending.push((
            label.to_string(),
            Rel32Fixup {
                rel32_offset,
                next_insn_offset,
            },
        ));
        Ok(())
    }

    pub fn resolve_fixups(&mut self) -> Result<(), StreamError> {
        for (label, fixup) in &self.pending {
            let target = self
                .labels
                .iter()
                .find_map(|(k, off)| if k == label { Some(*off) } else { None })
                .ok_or(StreamError::InvalidAlignment(fixup.rel32_offset))?;

            let delta: isize = (target as isize) - (fixup.next_insn_offset as isize);
            let rel32 = i32::try_from(delta).map_err(|_| StreamError::CapacityExceeded {
                needed: delta.unsigned_abs(),
                cap: i32::MAX as usize,
            })?;

            let cap = self.stream.code.len();
            let end = fixup
                .rel32_offset
                .checked_add(4)
                .ok_or(StreamError::CapacityExceeded {
                    needed: usize::MAX,
                    cap,
                })?;
            let slot = self
                .stream
                .code
                .buf
                .get_mut(fixup.rel32_offset..end)
                .ok_or(StreamError::CapacityExceeded { needed: end, cap })?;
            slot.copy_from_slice(&rel32.to_le_bytes());
        }
        self.pending.clear();
        Ok(())
    }

    pub fn finish(mut self) -> Result<Vec<u8>, StreamError> {
        self.resolve_fixups()?;
        Ok(self.stream.into_bytes())
    }
}

#[cfg(test)]
mod r2_label_jump_tests {
    use super::*;

    #[test]
    fn resolves_forward_and_backward_rel32_jumps() {
        let mut asm = R2LabelLoweringStream::with_capacity(64);
        asm.bind_label("loop_top").expect("bind loop_top");
        asm.emit_op(R2Op::AddImm32 { reg: 0, imm: 1 })
            .expect("emit add rax, 1");
        asm.emit_jmp_rel32("loop_top").expect("emit back jmp");
        asm.emit_jcc_rel32(0x84, "exit").expect("emit je exit");
        asm.bind_label("exit").expect("bind exit");
        asm.emit_op(R2Op::Ret).expect("emit ret");

        let bytes = asm.finish().expect("resolve fixups");
        assert_eq!(bytes.len(), 19);
        assert_eq!(bytes[7], 0xe9);
        assert_eq!(
            i32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            -12
        );
        assert_eq!(&bytes[12..14], &[0x0f, 0x84]);
        assert_eq!(
            i32::from_le_bytes(bytes[14..18].try_into().unwrap()),
            0
        );
        assert_eq!(bytes[18], 0xc3);
    }

    #[test]
    fn rejects_unbound_and_duplicate_labels() {
        let mut unbound = R2LabelLoweringStream::with_capacity(32);
        unbound
            .emit_jmp_rel32("missing_target")
            .expect("emit jmp rel32");
        assert!(matches!(
            unbound.finish(),
            Err(StreamError::InvalidAlignment(_))
        ));

        let mut dup = R2LabelLoweringStream::with_capacity(32);
        dup.bind_label("here").expect("first bind");
        assert!(matches!(
            dup.bind_label("here"),
            Err(StreamError::InvalidAlignment(_))
        ));
    }
}
