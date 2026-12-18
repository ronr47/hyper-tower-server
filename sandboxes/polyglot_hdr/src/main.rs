use std::convert::{TryFrom, TryInto};
use std::env;
use std::fs;
use std::mem::size_of;

pub const PAGE_SIZE: u64 = 0x1000;
pub const FILE_ALIGN: u32 = 0x200;
pub const DEFAULT_BASE_VADDR: u64 = 0x400000;

pub const ELF_MAGIC: [u8; 4] = [0x7f, b'E', b'L', b'F'];
pub const ELFCLASS64: u8 = 2;
pub const ELFDATA2LSB: u8 = 1;
pub const EV_CURRENT: u8 = 1;
pub const ELFOSABI_NONE: u8 = 0;

pub const ET_EXEC: u16 = 2;
pub const EM_X86_64: u16 = 62;
pub const PT_LOAD: u32 = 1;
pub const PF_X: u32 = 1;
pub const PF_R: u32 = 4;

pub const DOS_HDR_LEN: usize = 0x48;
pub const DOS_MAGIC: u16 = 0x5a4d;
pub const PE_SIG: u32 = 0x0000_4550;
pub const FILE_HDR_LEN: usize = 20;
pub const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
pub const IMAGE_FILE_EXECUTABLE_IMAGE: u16 = 0x0002;
pub const IMAGE_FILE_LARGE_ADDRESS_AWARE: u16 = 0x0020;

pub const OPT_HDR64_LEN: usize = 240;
pub const PE32PLUS_MAGIC: u16 = 0x020b;
pub const OPT_CHECKSUM_OFFSET: usize = 0xd8 + 0x40;

pub const IMAGE_SUBSYSTEM_WINDOWS_CUI: u16 = 3;
pub const IMAGE_SUBSYSTEM_EFI_APPLICATION: u16 = 10;

pub const SEC_HDR_LEN: usize = 40;
pub const IMPORT_DESC_LEN: usize = 20;

#[repr(C)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeSubsystem {
    WindowsCui,
    UefiApplication,
}

impl PeSubsystem {
    pub const fn code(self) -> u16 {
        match self {
            PeSubsystem::WindowsCui => IMAGE_SUBSYSTEM_WINDOWS_CUI,
            PeSubsystem::UefiApplication => IMAGE_SUBSYSTEM_EFI_APPLICATION,
        }
    }

    pub fn from_code(code: u16) -> Option<Self> {
        match code {
            IMAGE_SUBSYSTEM_WINDOWS_CUI => Some(PeSubsystem::WindowsCui),
            IMAGE_SUBSYSTEM_EFI_APPLICATION => Some(PeSubsystem::UefiApplication),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum R2Op {
    Nop,
    Exit(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolyglotInfo {
    pub total_len: usize,
    pub elf_entry: u64,
    pub load_align: u64,
    pub e_lfanew: u32,
    pub pe_subsystem: PeSubsystem,
    pub pe_checksum: u32,
    pub checksum_valid: bool,
}

struct CodeStream {
    buf: Vec<u8>,
}

impl CodeStream {
    fn with_capacity(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
        }
    }

    fn len(&self) -> usize {
        self.buf.len()
    }

    fn emit_bytes(&mut self, data: &[u8]) -> Result<(), &'static str> {
        self.buf.extend_from_slice(data);
        Ok(())
    }

    fn emit_u16_le(&mut self, val: u16) -> Result<(), &'static str> {
        self.buf.extend_from_slice(&val.to_le_bytes());
        Ok(())
    }

    fn emit_u32_le(&mut self, val: u32) -> Result<(), &'static str> {
        self.buf.extend_from_slice(&val.to_le_bytes());
        Ok(())
    }

    fn emit_u64_le(&mut self, val: u64) -> Result<(), &'static str> {
        self.buf.extend_from_slice(&val.to_le_bytes());
        Ok(())
    }

    fn into_vec(self) -> Vec<u8> {
        self.buf
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    const H_INIT: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0x00);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut h = H_INIT;
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h_val] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h_val
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h_val = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(h_val);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        for byte in word.to_be_bytes() {
            out.push(nibble_hex(byte >> 4));
            out.push(nibble_hex(byte & 0x0f));
        }
    }
    out
}

fn nibble_hex(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'a' + (n - 10)) as char,
        _ => '0',
    }
}

pub fn parse_r2_source(src: &str) -> Result<Vec<R2Op>, &'static str> {
    let mut ops = Vec::new();
    for raw_line in src.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let mnemonic = parts.next().ok_or("Empty instruction")?;
        match mnemonic {
            "nop" => {
                if parts.next().is_some() {
                    return Err("Unexpected operand for nop");
                }
                ops.push(R2Op::Nop);
            }
            "exit" => {
                let code_str = parts.next().ok_or("Missing exit code")?;
                if parts.next().is_some() {
                    return Err("Unexpected extra operand for exit");
                }
                let code = if let Some(hex) = code_str.strip_prefix("0x").or_else(|| code_str.strip_prefix("0X")) {
                    u32::from_str_radix(hex, 16).map_err(|_| "Invalid hex exit code")?
                } else {
                    code_str.parse::<u32>().map_err(|_| "Invalid decimal exit code")?
                };
                ops.push(R2Op::Exit(code));
            }
            _ => return Err("Unsupported r2 instruction"),
        }
    }
    if ops.is_empty() {
        return Err("Empty r2 program");
    }
    Ok(ops)
}

pub fn lower_r2_ops(ops: &[R2Op]) -> Result<Vec<u8>, &'static str> {
    if ops.is_empty() {
        return Err("Cannot lower empty op list");
    }
    let mut out = Vec::new();
    for op in ops {
        match op {
            R2Op::Nop => out.push(0x90),
            R2Op::Exit(code) => {
                // mov eax, imm32; mov edi, eax; mov eax, 60; syscall
                out.push(0xb8);
                out.extend_from_slice(&code.to_le_bytes());
                out.extend_from_slice(&[0x89, 0xc7]);
                out.extend_from_slice(&[0xb8, 0x3c, 0x00, 0x00, 0x00]);
                out.extend_from_slice(&[0x0f, 0x05]);
            }
        }
    }
    Ok(out)
}

pub fn compute_pe_checksum(buf: &[u8], checksum_offset: usize) -> Result<u32, &'static str> {
    if checksum_offset.checked_add(4).ok_or("Checksum offset overflow")? > buf.len() {
        return Err("Checksum offset out of bounds");
    }
    let mut acc: u64 = 0;
    let mut i = 0usize;
    while i + 1 < buf.len() {
        let word = if i == checksum_offset {
            0u32
        } else if i + 2 == checksum_offset {
            u16::from_le_bytes([buf[i], buf[i + 1]]) as u32
        } else if i == checksum_offset + 2 {
            u16::from_le_bytes([buf[i], buf[i + 1]]) as u32
        } else {
            u16::from_le_bytes([buf[i], buf[i + 1]]) as u32
        };
        acc = acc.wrapping_add(word as u64);
        acc = (acc & 0xffff_ffff).wrapping_add(acc >> 32);
        i += 2;
    }
    if i < buf.len() {
        let byte_val = if i >= checksum_offset && i < checksum_offset + 4 {
            0u64
        } else {
            buf[i] as u64
        };
        acc = acc.wrapping_add(byte_val);
        acc = (acc & 0xffff_ffff).wrapping_add(acc >> 32);
    }
    acc = (acc & 0xffff).wrapping_add(acc >> 16);
    acc = (acc & 0xffff).wrapping_add(acc >> 16);
    Ok((acc as u32).wrapping_add(buf.len() as u32))
}

pub fn inspect_polyglot_image(img: &[u8]) -> Result<PolyglotInfo, &'static str> {
    if img.len() < 0x1f0 {
        return Err("Polyglot image too short");
    }
    if img[0..4] != ELF_MAGIC {
        return Err("Invalid ELF magic");
    }
    let elf_entry = u64::from_le_bytes(img[0x18..0x20].try_into().map_err(|_| "e_entry slice")?);
    let load_align = u64::from_le_bytes(img[0x70..0x78].try_into().map_err(|_| "p_align slice")?);
    let e_lfanew = u32::from_le_bytes(
        img[0x78 + 0x3c..0x78 + 0x40]
            .try_into()
            .map_err(|_| "e_lfanew slice")?,
    );
    let opt_start = (e_lfanew as usize)
        .checked_add(4 + FILE_HDR_LEN)
        .ok_or("opt_start overflow")?;
    if opt_start + OPT_HDR64_LEN > img.len() {
        return Err("Optional header out of bounds");
    }
    let subsys_code = u16::from_le_bytes(
        img[opt_start + 0x44..opt_start + 0x46]
            .try_into()
            .map_err(|_| "subsystem slice")?,
    );
    let pe_subsystem = PeSubsystem::from_code(subsys_code).ok_or("Unknown PE subsystem")?;
    let pe_checksum = u32::from_le_bytes(
        img[OPT_CHECKSUM_OFFSET..OPT_CHECKSUM_OFFSET + 4]
            .try_into()
            .map_err(|_| "checksum slice")?,
    );
    let expected_csum = compute_pe_checksum(img, OPT_CHECKSUM_OFFSET)?;

    Ok(PolyglotInfo {
        total_len: img.len(),
        elf_entry,
        load_align,
        e_lfanew,
        pe_subsystem,
        pe_checksum,
        checksum_valid: pe_checksum == expected_csum,
    })
}

fn build_kernel32_exitprocess_imports(import_base_rva: u32) -> Result<Vec<u8>, &'static str> {
    let desc_table_bytes = (IMPORT_DESC_LEN * 2) as u32;
    let ilt_rva = import_base_rva
        .checked_add(desc_table_bytes)
        .ok_or("ILT RVA overflow")?;
    let iat_rva = ilt_rva.checked_add(16).ok_or("IAT RVA overflow")?;
    let dll_name_rva = iat_rva.checked_add(16).ok_or("DLL name RVA overflow")?;
    let dll_name = b"KERNEL32.dll\0";
    let func_name_rva = dll_name_rva
        .checked_add(dll_name.len() as u32)
        .ok_or("Function name RVA overflow")?;
    let func_entry = b"\x00\x00ExitProcess\0";

    let total_len =
        (desc_table_bytes + 16 + 16 + dll_name.len() as u32 + func_entry.len() as u32) as usize;
    let mut imp = CodeStream::with_capacity(total_len);

    imp.emit_u32_le(ilt_rva)?;
    imp.emit_u32_le(0)?;
    imp.emit_u32_le(0)?;
    imp.emit_u32_le(dll_name_rva)?;
    imp.emit_u32_le(iat_rva)?;

    imp.emit_bytes(&[0u8; IMPORT_DESC_LEN])?;

    imp.emit_u64_le(func_name_rva as u64)?;
    imp.emit_u64_le(0)?;

    imp.emit_u64_le(func_name_rva as u64)?;
    imp.emit_u64_le(0)?;

    imp.emit_bytes(dll_name)?;
    imp.emit_bytes(func_entry)?;

    Ok(imp.into_vec())
}

pub fn build_polyglot_hdr_image(
    code: &[u8],
    base_vaddr: u64,
    subsystem: PeSubsystem,
) -> Result<Vec<u8>, &'static str> {
    if code.is_empty() {
        return Err("Code payload must not be empty");
    }
    if base_vaddr % PAGE_SIZE != 0 {
        return Err("Base virtual address must be 0x1000-aligned");
    }

    let ehdr_len = size_of::<Elf64Ehdr>();
    let phdr_len = size_of::<Elf64Phdr>();
    let pe_block_len = DOS_HDR_LEN + 4 + FILE_HDR_LEN + OPT_HDR64_LEN;
    let headers_before_sec = ehdr_len + phdr_len + pe_block_len;
    let sec_table_len = SEC_HDR_LEN;

    let hdr_raw_end = headers_before_sec
        .checked_add(sec_table_len)
        .ok_or("Header end overflow")?;
    let file_align_usize = FILE_ALIGN as usize;
    let page_size_usize = PAGE_SIZE as usize;
    let sec_raw_ptr_usize = hdr_raw_end.next_multiple_of(file_align_usize);
    let sec_raw_ptr = u32::try_from(sec_raw_ptr_usize).map_err(|_| "sec_raw_ptr u32 overflow")?;
    let sec_va = u32::try_from(page_size_usize).map_err(|_| "sec_va u32 overflow")?;
    let import_rva = sec_va;
    let imports = build_kernel32_exitprocess_imports(import_rva)?;

    let sec_payload_len = imports
        .len()
        .checked_add(code.len())
        .ok_or("Section payload length overflow")?;
    let payload_off = sec_raw_ptr_usize
        .checked_add(imports.len())
        .ok_or("Payload offset overflow")?;
    let total_len = sec_raw_ptr_usize
        .checked_add(sec_payload_len)
        .ok_or("Polyglot image length overflow")?;

    let entry_rva = sec_va
        .checked_add(u32::try_from(imports.len()).map_err(|_| "imports len u32 overflow")?)
        .ok_or("PE entry RVA overflow")?;
    let sec_virtual_size = u32::try_from(sec_payload_len).map_err(|_| "sec_virtual_size overflow")?;
    let sec_raw_size =
        u32::try_from(sec_payload_len.next_multiple_of(file_align_usize))
            .map_err(|_| "sec_raw_size overflow")?;
    let size_of_image = u32::try_from(
        (sec_va as usize)
            .checked_add(sec_virtual_size as usize)
            .ok_or("SizeOfImage overflow")?
            .next_multiple_of(page_size_usize),
    )
    .map_err(|_| "size_of_image u32 overflow")?;

    let entry_vaddr = base_vaddr
        .checked_add(payload_off as u64)
        .ok_or("Entry virtual address overflow")?;

    let p_offset: u64 = 0;
    let p_vaddr = base_vaddr;
    let p_align = PAGE_SIZE;
    if (p_offset % p_align) != (p_vaddr % p_align) {
        return Err("ELF segment alignment invariant violated");
    }

    let mut ident = [0u8; 16];
    ident[0..4].copy_from_slice(&ELF_MAGIC);
    ident[4] = ELFCLASS64;
    ident[5] = ELFDATA2LSB;
    ident[6] = EV_CURRENT;
    ident[7] = ELFOSABI_NONE;

    let mut out = CodeStream::with_capacity(total_len);

    // 1. Elf64_Ehdr (0x00..0x40)
    out.emit_bytes(&ident)?;
    out.emit_u16_le(ET_EXEC)?;
    out.emit_u16_le(EM_X86_64)?;
    out.emit_u32_le(EV_CURRENT as u32)?;
    out.emit_u64_le(entry_vaddr)?;
    out.emit_u64_le(ehdr_len as u64)?;
    out.emit_u64_le(0)?;
    out.emit_u32_le(0)?;
    out.emit_u16_le(ehdr_len as u16)?;
    out.emit_u16_le(phdr_len as u16)?;
    out.emit_u16_le(1)?;
    out.emit_u16_le(0)?;
    out.emit_u16_le(0)?;
    out.emit_u16_le(0)?;

    // 2. Elf64_Phdr (0x40..0x78)
    out.emit_u32_le(PT_LOAD)?;
    out.emit_u32_le(PF_R | PF_X)?;
    out.emit_u64_le(p_offset)?;
    out.emit_u64_le(p_vaddr)?;
    out.emit_u64_le(p_vaddr)?;
    out.emit_u64_le(total_len as u64)?;
    out.emit_u64_le(total_len as u64)?;
    out.emit_u64_le(p_align)?;

    // 3. IMAGE_DOS_HEADER (0x78..0xc0)
    let dos_start = out.len();
    let e_lfanew: u32 = (dos_start + DOS_HDR_LEN) as u32;
    out.emit_u16_le(DOS_MAGIC)?;
    out.emit_bytes(&[0u8; 58])?;
    out.emit_u32_le(e_lfanew)?;
    out.emit_bytes(&[0u8; 8])?;
    if out.len() != dos_start + DOS_HDR_LEN {
        return Err("DOS header size mismatch");
    }

    // 4. PE\0\0 + IMAGE_FILE_HEADER (0xc0..0xd8)
    out.emit_u32_le(PE_SIG)?;
    out.emit_u16_le(IMAGE_FILE_MACHINE_AMD64)?;
    out.emit_u16_le(1)?;
    out.emit_u32_le(0)?;
    out.emit_u32_le(0)?;
    out.emit_u32_le(0)?;
    out.emit_u16_le(OPT_HDR64_LEN as u16)?;
    out.emit_u16_le(IMAGE_FILE_EXECUTABLE_IMAGE | IMAGE_FILE_LARGE_ADDRESS_AWARE)?;

    // 5. IMAGE_OPTIONAL_HEADER64 (0xd8..0x1c8)
    let opt_start = out.len();
    out.emit_u16_le(PE32PLUS_MAGIC)?;
    out.emit_bytes(&[0u8; 2])?;
    out.emit_u32_le(code.len() as u32)?;
    out.emit_u32_le(imports.len() as u32)?;
    out.emit_u32_le(0)?;
    out.emit_u32_le(entry_rva)?;
    out.emit_u32_le(sec_va)?;
    out.emit_u64_le(base_vaddr)?;
    out.emit_u32_le(PAGE_SIZE as u32)?;
    out.emit_u32_le(FILE_ALIGN)?;
    out.emit_u16_le(6)?;
    out.emit_u16_le(0)?;
    out.emit_u16_le(0)?;
    out.emit_u16_le(0)?;
    out.emit_u16_le(6)?;
    out.emit_u16_le(0)?;
    out.emit_u32_le(0)?;
    out.emit_u32_le(size_of_image)?;
    out.emit_u32_le(sec_raw_ptr)?;
    out.emit_u32_le(0)?;
    out.emit_u16_le(subsystem.code())?;
    out.emit_u16_le(0)?;
    out.emit_u64_le(0x10000)?;
    out.emit_u64_le(0x1000)?;
    out.emit_u64_le(0x10000)?;
    out.emit_u64_le(0x1000)?;
    out.emit_u32_le(0)?;
    out.emit_u32_le(16)?;

    out.emit_u32_le(0)?;
    out.emit_u32_le(0)?;
    out.emit_u32_le(import_rva)?;
    out.emit_u32_le(IMPORT_DESC_LEN as u32)?;
    out.emit_bytes(&[0u8; 14 * 8])?;

    if out.len() != opt_start + OPT_HDR64_LEN {
        return Err("Optional header PE32+ size mismatch");
    }

    // 6. IMAGE_SECTION_HEADER ".text" (0x1c8..0x1f0)
    let sec_start = out.len();
    out.emit_bytes(b".text\0\0\0")?;
    out.emit_u32_le(sec_virtual_size)?;
    out.emit_u32_le(sec_va)?;
    out.emit_u32_le(sec_raw_size)?;
    out.emit_u32_le(sec_raw_ptr)?;
    out.emit_u32_le(0)?;
    out.emit_u32_le(0)?;
    out.emit_u16_le(0)?;
    out.emit_u16_le(0)?;
    out.emit_u32_le(0x6000_0020)?;
    if out.len() != sec_start + SEC_HDR_LEN {
        return Err("Section header size mismatch");
    }

    // 7. Pad PE headers to FileAlignment, then emit Imports + executable stub payload
    if out.len() > sec_raw_ptr_usize {
        return Err("Headers exceed FileAlignment offset");
    }
    if out.len() < sec_raw_ptr_usize {
        out.emit_bytes(&vec![0u8; sec_raw_ptr_usize - out.len()])?;
    }
    out.emit_bytes(&imports)?;
    out.emit_bytes(code)?;

    let mut final_img = out.into_vec();
    if final_img.len() != total_len {
        return Err("Final image length mismatch");
    }

    let csum = compute_pe_checksum(&final_img, OPT_CHECKSUM_OFFSET)?;
    final_img[OPT_CHECKSUM_OFFSET..OPT_CHECKSUM_OFFSET + 4].copy_from_slice(&csum.to_le_bytes());

    Ok(final_img)
}

pub fn main() {
    let mut args = env::args().skip(1);
    let mut out_path: Option<String> = None;
    let mut subsystem = PeSubsystem::WindowsCui;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" | "--output" => {
                out_path = args.next();
            }
            "--uefi" => {
                subsystem = PeSubsystem::UefiApplication;
            }
            _ => {}
        }
    }

    let ops = parse_r2_source("nop\nexit 0x42\n").unwrap_or_else(|e| panic!("{}", e));
    let stub = lower_r2_ops(&ops).unwrap_or_else(|e| panic!("{}", e));
    let img = build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR, subsystem)
        .unwrap_or_else(|e| panic!("{}", e));

    if let Some(path) = out_path {
        fs::write(&path, &img).unwrap_or_else(|e| panic!("write failed: {}", e));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vector_and_image_determinism() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let ops = parse_r2_source("nop\nexit 0x42\n").expect("parse r2 source");
        let stub = lower_r2_ops(&ops).expect("lower r2 ops");
        let img_a = build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR, PeSubsystem::WindowsCui)
            .expect("build image A");
        let img_b = build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR, PeSubsystem::WindowsCui)
            .expect("build image B");

        assert_eq!(img_a, img_b);
        assert_eq!(sha256_hex(&img_a), sha256_hex(&img_b));

        let img_uefi =
            build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR, PeSubsystem::UefiApplication)
                .expect("build UEFI image");
        assert_ne!(img_a, img_uefi);
    }

    #[test]
    fn pe_checksum_matches_computed_value_and_updates_when_mutated() {
        let ops = parse_r2_source("nop\nexit 0x42\n").expect("parse r2 source");
        let stub = lower_r2_ops(&ops).expect("lower r2 ops");
        let img = build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR, PeSubsystem::WindowsCui)
            .expect("build image");

        let stored_csum = u32::from_le_bytes(
            img[OPT_CHECKSUM_OFFSET..OPT_CHECKSUM_OFFSET + 4]
                .try_into()
                .expect("checksum slice"),
        );
        let recomputed_csum = compute_pe_checksum(&img, OPT_CHECKSUM_OFFSET).expect("checksum");
        assert_eq!(stored_csum, recomputed_csum);

        let mut mutated = img.clone();
        let last_idx = mutated.len() - 1;
        mutated[last_idx] ^= 0x01;
        let mutated_csum = compute_pe_checksum(&mutated, OPT_CHECKSUM_OFFSET).expect("mutated csum");
        assert_ne!(stored_csum, mutated_csum);
    }

    #[test]
    fn imports_block_contains_kernel32_and_exitprocess_and_honors_rva() {
        let rva_a: u32 = 0x1000;
        let rva_b: u32 = 0x2000;

        let imp_a = build_kernel32_exitprocess_imports(rva_a).expect("imports at 0x1000");
        let imp_b = build_kernel32_exitprocess_imports(rva_b).expect("imports at 0x2000");

        assert_eq!(imp_a.len(), imp_b.len());
        assert!(
            imp_a
                .windows(b"KERNEL32.dll\0".len())
                .any(|w| w == b"KERNEL32.dll\0")
        );
        assert!(
            imp_a
                .windows(b"ExitProcess\0".len())
                .any(|w| w == b"ExitProcess\0")
        );

        let ilt_rva_a = u32::from_le_bytes(imp_a[0..4].try_into().expect("ilt_rva_a"));
        let ilt_rva_b = u32::from_le_bytes(imp_b[0..4].try_into().expect("ilt_rva_b"));
        assert_eq!(ilt_rva_b - ilt_rva_a, rva_b - rva_a);

        let dll_rva_a = u32::from_le_bytes(imp_a[12..16].try_into().expect("dll_rva_a"));
        let dll_rva_b = u32::from_le_bytes(imp_b[12..16].try_into().expect("dll_rva_b"));
        assert_eq!(dll_rva_b - dll_rva_a, rva_b - rva_a);
    }

    #[test]
    fn inspect_polyglot_image_reports_valid_elf_and_pe_metadata() {
        let ops = parse_r2_source("nop\nexit 0x42\n").expect("parse r2 source");
        let stub = lower_r2_ops(&ops).expect("lower r2 ops");
        let img = build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR, PeSubsystem::WindowsCui)
            .expect("build image");

        let info = inspect_polyglot_image(&img).expect("inspect image");
        assert!(info.checksum_valid);
        assert_eq!(info.total_len, img.len());
        assert_eq!(info.pe_subsystem, PeSubsystem::WindowsCui);
        assert!(info.elf_entry >= DEFAULT_BASE_VADDR);
    }

    #[test]
    fn aligned_pe32plus_optional_and_section_headers_match_layout() {
        let ops = parse_r2_source("nop\nexit 0x42\n").expect("parse r2 source");
        let stub = lower_r2_ops(&ops).expect("lower r2 ops");
        let img = build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR, PeSubsystem::WindowsCui)
            .expect("build image");

        let e_lfanew = u32::from_le_bytes(
            img[0x78 + 0x3c..0x78 + 0x40]
                .try_into()
                .expect("e_lfanew slice"),
        ) as usize;
        assert_eq!(e_lfanew, 0xc0);

        let opt_start = e_lfanew + 4 + FILE_HDR_LEN;
        assert_eq!(opt_start, 0xd8);

        let section_alignment = u32::from_le_bytes(
            img[opt_start + 0x20..opt_start + 0x24]
                .try_into()
                .expect("SectionAlignment slice"),
        );
        let file_alignment = u32::from_le_bytes(
            img[opt_start + 0x24..opt_start + 0x28]
                .try_into()
                .expect("FileAlignment slice"),
        );
        let size_of_image = u32::from_le_bytes(
            img[opt_start + 0x38..opt_start + 0x3c]
                .try_into()
                .expect("SizeOfImage slice"),
        );
        let size_of_headers = u32::from_le_bytes(
            img[opt_start + 0x3c..opt_start + 0x40]
                .try_into()
                .expect("SizeOfHeaders slice"),
        );

        assert_eq!(section_alignment, 0x1000);
        assert_eq!(file_alignment, 0x200);
        assert_eq!(size_of_image, 0x2000);
        assert_eq!(size_of_headers, 0x200);

        let sec_start = opt_start + OPT_HDR64_LEN;
        assert_eq!(sec_start, 0x1c8);
        assert_eq!(&img[sec_start..sec_start + 8], b".text\0\0\0");

        let sec_virtual_address = u32::from_le_bytes(
            img[sec_start + 0x0c..sec_start + 0x10]
                .try_into()
                .expect("VirtualAddress slice"),
        );
        assert_eq!(sec_virtual_address, 0x1000);
    }

    #[test]
    fn elf64_header_and_pt_load_segment_match_layout() {
        let ops = parse_r2_source("nop\nexit 0x42\n").expect("parse r2 source");
        let stub = lower_r2_ops(&ops).expect("lower r2 ops");
        let img = build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR, PeSubsystem::WindowsCui)
            .expect("build image");

        let total_len_u64 = img.len() as u64;
        let e_entry = u64::from_le_bytes(img[0x18..0x20].try_into().expect("e_entry slice"));
        assert!(e_entry >= DEFAULT_BASE_VADDR);
        assert_eq!(e_entry, DEFAULT_BASE_VADDR + 0x200 + build_kernel32_exitprocess_imports(0x1000).unwrap().len() as u64);

        let phdr_off = 0x40usize;
        let p_type = u32::from_le_bytes(
            img[phdr_off..phdr_off + 4]
                .try_into()
                .expect("p_type slice"),
        );
        let p_offset = u64::from_le_bytes(
            img[phdr_off + 0x08..phdr_off + 0x10]
                .try_into()
                .expect("p_offset slice"),
        );
        let p_vaddr = u64::from_le_bytes(
            img[phdr_off + 0x10..phdr_off + 0x18]
                .try_into()
                .expect("p_vaddr slice"),
        );
        let p_filesz = u64::from_le_bytes(
            img[phdr_off + 0x20..phdr_off + 0x28]
                .try_into()
                .expect("p_filesz slice"),
        );
        let p_memsz = u64::from_le_bytes(
            img[phdr_off + 0x28..phdr_off + 0x30]
                .try_into()
                .expect("p_memsz slice"),
        );
        let p_align = u64::from_le_bytes(
            img[phdr_off + 0x30..phdr_off + 0x38]
                .try_into()
                .expect("p_align slice"),
        );

        assert_eq!(p_type, PT_LOAD);
        assert_eq!(p_offset, 0);
        assert_eq!(p_vaddr, 0x400000);
        assert_eq!(p_filesz, total_len_u64);
        assert_eq!(p_memsz, total_len_u64);
        assert_eq!(p_filesz, p_memsz);
        assert_eq!(p_align, PAGE_SIZE);
    }

    #[test]
    fn pe_optional_header_subsystem_matches_variant() {
        let ops = parse_r2_source("nop\nexit 0x42\n").expect("parse r2 source");
        let stub = lower_r2_ops(&ops).expect("lower r2 ops");

        let img_cui = build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR, PeSubsystem::WindowsCui)
            .expect("build WindowsCui image");
        let img_uefi =
            build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR, PeSubsystem::UefiApplication)
                .expect("build UefiApplication image");

        let e_lfanew = u32::from_le_bytes(
            img_cui[0x78 + 0x3c..0x78 + 0x40]
                .try_into()
                .expect("e_lfanew slice"),
        ) as usize;
        let opt_start = e_lfanew + 4 + FILE_HDR_LEN;
        let subsys_off = opt_start + 0x44;

        let subsys_cui = u16::from_le_bytes(
            img_cui[subsys_off..subsys_off + 2]
                .try_into()
                .expect("WindowsCui Subsystem slice"),
        );
        let subsys_uefi = u16::from_le_bytes(
            img_uefi[subsys_off..subsys_off + 2]
                .try_into()
                .expect("UefiApplication Subsystem slice"),
        );

        assert_eq!(subsys_cui, IMAGE_SUBSYSTEM_WINDOWS_CUI);
        assert_eq!(subsys_uefi, IMAGE_SUBSYSTEM_EFI_APPLICATION);
        assert_ne!(subsys_cui, subsys_uefi);
    }

    #[test]
    fn build_polyglot_hdr_image_rejects_empty_code_and_unaligned_base_vaddr() {
        let ops = parse_r2_source("nop\nexit 0x42\n").expect("parse r2 source");
        let stub = lower_r2_ops(&ops).expect("lower r2 ops");

        let empty_err =
            build_polyglot_hdr_image(&[], DEFAULT_BASE_VADDR, PeSubsystem::WindowsCui);
        assert!(empty_err.is_err());

        let unaligned_low_err =
            build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR + 1, PeSubsystem::WindowsCui);
        assert!(unaligned_low_err.is_err());

        let unaligned_page_err =
            build_polyglot_hdr_image(&stub, DEFAULT_BASE_VADDR + 0x800, PeSubsystem::WindowsCui);
        assert!(unaligned_page_err.is_err());
    }
}
