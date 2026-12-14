use crate::x86::{decode, Kind};
use std::mem::size_of;

#[repr(C)]
#[derive(Clone, Copy)]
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
#[derive(Clone, Copy)]
pub struct Elf64Shdr {
    pub sh_name: u32,
    pub sh_type: u32,
    pub sh_flags: u64,
    pub sh_addr: u64,
    pub sh_offset: u64,
    pub sh_size: u64,
    pub sh_link: u32,
    pub sh_info: u32,
    pub sh_addralign: u64,
    pub sh_entsize: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Elf64Sym {
    pub st_name: u32,
    pub st_info: u8,
    pub st_other: u8,
    pub st_shndx: u16,
    pub st_value: u64,
    pub st_size: u64,
}

// Compile-time ABI layout verification
const _: () = assert!(size_of::<Elf64Ehdr>() == 64);
const _: () = assert!(size_of::<Elf64Shdr>() == 64);
const _: () = assert!(size_of::<Elf64Sym>() == 24);

pub struct SectionInfo {
    pub name: String,
    pub size: u64,
}

pub struct SymbolInfo {
    pub name: String,
    pub size: u64,
    pub address: u64,
}

pub struct SimdStats {
    pub vex: usize,
    pub evex: usize,
    pub density_pct: f64,
}

pub struct ElfReport {
    pub machine: &'static str,
    pub sections: Vec<SectionInfo>,
    pub top_symbols: Vec<SymbolInfo>,
    pub simd: SimdStats,
}

fn read_struct<T: Copy>(data: &[u8], offset: usize) -> Result<T, &'static str> {
    let end = offset
        .checked_add(size_of::<T>())
        .ok_or("offset overflow")?;
    if end > data.len() {
        return Err("truncated ELF header/section");
    }
    Ok(unsafe { std::ptr::read_unaligned(data.as_ptr().add(offset) as *const T) })
}

fn read_cstr(strtab: &[u8], idx: usize) -> String {
    if idx >= strtab.len() {
        return String::new();
    }
    let slice = &strtab[idx..];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    // Names come from the file and end up on a terminal, which would obey control codes.
    String::from_utf8_lossy(&slice[..end])
        .chars()
        .map(|c| {
            if c.is_control() {
                char::REPLACEMENT_CHARACTER
            } else {
                c
            }
        })
        .collect()
}

/// Lightweight zero-dependency Rust legacy symbol demangler (`_ZN...E`).
pub fn demangle_rust(raw: &str) -> String {
    let s = raw.strip_prefix("_ZN").or_else(|| raw.strip_prefix("ZN"));
    let Some(mut rest) = s else {
        return raw.to_string();
    };
    let mut parts = Vec::new();
    while !rest.is_empty() && !rest.starts_with('E') {
        let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits_len == 0 {
            break;
        }
        let Ok(len) = rest[..digits_len].parse::<usize>() else {
            break;
        };
        rest = &rest[digits_len..];
        let Some((seg, tail)) = rest.split_at_checked(len) else {
            break;
        };
        rest = tail;
        // Skip trailing Rust hash disambiguator (e.g. `17h9a8b7c6d5e4f3a2b`)
        if rest.starts_with('E') && seg.starts_with('h') && seg.len() == 17 {
            break;
        }
        parts.push(
            seg.replace("$LT$", "<")
                .replace("$GT$", ">")
                .replace("$u20$", " ")
                .replace("$u7b$", "{")
                .replace("$u7d$", "}")
                .replace("$RF$", "&")
                .replace("$C$", ",")
                .replace("..", "::"),
        );
    }
    if parts.is_empty() {
        raw.to_string()
    } else {
        parts.join("::")
    }
}

/// Walks `.text` one instruction at a time and counts the AVX ones.
fn scan_x86_simd(text: &[u8]) -> SimdStats {
    let (mut vex, mut evex, mut vector_bytes) = (0, 0, 0);
    let mut at = 0;
    while at < text.len() {
        // Something that is not an instruction, such as a table: try the next byte.
        let (len, kind) = decode(&text[at..]).unwrap_or((1, Kind::Other));
        match kind {
            Kind::Vex => vex += 1,
            Kind::Evex => evex += 1,
            Kind::Other => {}
        }
        if kind != Kind::Other {
            vector_bytes += len;
        }
        at += len;
    }
    SimdStats {
        vex,
        evex,
        density_pct: vector_bytes as f64 / text.len().max(1) as f64 * 100.0,
    }
}

/// The part of the file that a section claims, as far as the file really has it.
fn section_bytes<'a>(data: &'a [u8], s: &Elf64Shdr) -> &'a [u8] {
    let start = (s.sh_offset as usize).min(data.len());
    let end = start.saturating_add(s.sh_size as usize).min(data.len());
    &data[start..end]
}

pub fn analyze_elf(data: &[u8]) -> Result<ElfReport, &'static str> {
    let ehdr: Elf64Ehdr = read_struct(data, 0)?;
    if &ehdr.e_ident[0..4] != b"\x7fELF" {
        return Err("not an ELF binary");
    }
    if ehdr.e_ident[4] != 2 {
        return Err("only 64-bit ELF binaries are supported");
    }

    if ehdr.e_ident[5] != 1 {
        return Err("only little-endian ELF binaries are supported");
    }

    let machine = match ehdr.e_machine {
        0x3E => "x86_64",
        0xB7 => "aarch64",
        0xF3 => "riscv64",
        _ => "unknown",
    };

    let shoff = ehdr.e_shoff as usize;
    let shnum = ehdr.e_shnum as usize;
    let shentsize = ehdr.e_shentsize as usize;
    if shoff == 0 || shnum == 0 || shentsize < size_of::<Elf64Shdr>() {
        return Err("ELF has no section headers");
    }

    let mut raw_sections = Vec::with_capacity(shnum);
    for idx in 0..shnum {
        let off = shoff.saturating_add(idx * shentsize);
        raw_sections.push(read_struct::<Elf64Shdr>(data, off)?);
    }

    let shstrtab = if (ehdr.e_shstrndx as usize) < raw_sections.len() {
        section_bytes(data, &raw_sections[ehdr.e_shstrndx as usize])
    } else {
        &[]
    };

    let mut sections = Vec::new();
    let mut text_slice: &[u8] = &[];
    let mut symbols = Vec::new();

    for s in &raw_sections {
        let name = read_cstr(shstrtab, s.sh_name as usize);
        if name == ".text" {
            text_slice = section_bytes(data, s);
        }
        // SHT_SYMTAB = 2, SHT_DYNSYM = 11
        if (s.sh_type == 2 || s.sh_type == 11) && s.sh_entsize as usize >= size_of::<Elf64Sym>() {
            let link = s.sh_link as usize;
            let strtab = if link < raw_sections.len() {
                section_bytes(data, &raw_sections[link])
            } else {
                &[]
            };

            for entry in section_bytes(data, s).chunks_exact(s.sh_entsize as usize) {
                let sym: Elf64Sym = read_struct(entry, 0)?;
                // STT_FUNC = 2
                if (sym.st_info & 0x0f) == 2 && sym.st_size > 0 {
                    let raw_name = read_cstr(strtab, sym.st_name as usize);
                    if !raw_name.is_empty() {
                        symbols.push(SymbolInfo {
                            name: demangle_rust(&raw_name),
                            size: sym.st_size,
                            address: sym.st_value,
                        });
                    }
                }
            }
        }

        // SHT_NOBITS = 8 (.bss): takes memory, but no room in the file.
        if !name.is_empty() && s.sh_size > 0 && s.sh_type != 8 {
            sections.push(SectionInfo {
                name,
                size: s.sh_size,
            });
        }
    }

    sections.sort_by_key(|s| std::cmp::Reverse(s.size));
    // One function can have several names, and be in both symbol tables.
    symbols.sort_by(|a, b| (b.size, a.address).cmp(&(a.size, b.address)));
    symbols.dedup_by_key(|s| s.address);
    symbols.truncate(5);

    let simd = if machine == "x86_64" {
        scan_x86_simd(text_slice)
    } else {
        SimdStats {
            vex: 0,
            evex: 0,
            density_pct: 0.0,
        }
    };

    Ok(ElfReport {
        machine,
        sections,
        top_symbols: symbols,
        simd,
    })
}
