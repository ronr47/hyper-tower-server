//! ht-linumfs: a flat, 4 KiB-aligned image of whole files, each checked by FNV-1a 64.
//!
//! Layout (little-endian):
//!   block 0      superblock (64 bytes, rest zero)
//!   block 1      inode table (MAX_INODES x 64 bytes)
//!   block 2..    file data, each file starting on a block boundary
//!
//! The magic is "HTLFS.01". The LINUM.LL images written by poly_forge and
//! linum_substrate in r2_probes use different layouts and are not read here.

use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::mem::size_of;
use std::path::Path;
use std::process::ExitCode;

pub const BLOCK_SIZE: usize = 4096;
pub const MAX_INODES: usize = 64;
pub const MAGIC: &[u8; 8] = b"HTLFS.01";
pub const VERSION: u32 = 1;
/// Longest name stored; one byte of the 32 is kept for the terminating zero.
pub const MAX_NAME_BYTES: usize = 31;
const DATA_START_BLOCK: u64 = 2;
/// Bytes of the superblock covered by its checksum (everything before `checksum`).
const SUPER_CHECKED_BYTES: usize = 40;
const FLAG_ACTIVE: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LinumSuper {
    pub magic: [u8; 8],
    pub version: u32,
    pub block_size: u32,
    pub max_inodes: u32,
    pub used_inodes: u32,
    pub total_blocks: u64,
    pub data_start_block: u64,
    pub checksum: u64,
    pub _pad: [u8; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LinumInode {
    pub name: [u8; 32],
    pub byte_offset: u64,
    pub byte_size: u64,
    pub fnv1a_64: u64,
    pub flags: u32,
    pub _pad: u32,
}

// The on-disk format depends on these sizes; fail the build if they drift.
const _: () = assert!(size_of::<LinumSuper>() == 64);
const _: () = assert!(size_of::<LinumInode>() == 64);
const _: () = assert!(MAX_INODES * size_of::<LinumInode>() <= BLOCK_SIZE);

/// One checked entry of an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryReport {
    pub name: String,
    pub byte_offset: u64,
    pub byte_size: u64,
    pub fnv1a_64: u64,
    pub intact: bool,
}

/// The result of reading an image whose superblock and extents are sound.
#[derive(Debug)]
pub struct ImageReport {
    pub image_bytes: usize,
    pub total_blocks: u64,
    pub entries: Vec<EntryReport>,
}

impl ImageReport {
    pub fn corrupt_count(&self) -> usize {
        self.entries.iter().filter(|e| !e.intact).count()
    }
}

fn fnv1a_64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn align_up(val: usize, align: usize) -> Option<usize> {
    debug_assert!(align.is_power_of_two());
    Some(val.checked_add(align - 1)? & !(align - 1))
}

fn struct_as_bytes<T: Copy>(val: &T) -> &[u8] {
    // SAFETY: T is a #[repr(C)] plain-data struct with no padding holes
    // (checked by the size asserts above), so every byte is initialised.
    unsafe { std::slice::from_raw_parts((val as *const T).cast::<u8>(), size_of::<T>()) }
}

fn read_struct_unaligned<T: Copy>(buf: &[u8], off: usize) -> Option<T> {
    if off.checked_add(size_of::<T>())? > buf.len() {
        return None;
    }
    // SAFETY: bounds checked above; T is plain data valid for any bit pattern.
    Some(unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off).cast::<T>()) })
}

fn super_checksum(sb: &LinumSuper) -> u64 {
    fnv1a_64(&struct_as_bytes(sb)[..SUPER_CHECKED_BYTES])
}

fn name_of(raw: &[u8; 32]) -> String {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).into_owned()
}

/// Checks a name before it is stored, so every stored name can be extracted by itself.
fn encode_name(name: &str) -> Result<[u8; 32], String> {
    if name.is_empty() {
        return Err("empty file name".into());
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(format!(
            "name '{}' is {} bytes; the limit is {} bytes",
            name,
            name.len(),
            MAX_NAME_BYTES
        ));
    }
    if name.as_bytes().contains(&0) {
        return Err(format!(
            "name '{}' contains a zero byte",
            name.escape_debug()
        ));
    }
    let mut buf = [0u8; 32];
    buf[..name.len()].copy_from_slice(name.as_bytes());
    Ok(buf)
}

/// Builds an image from whole files and writes it to `out_path`.
pub fn forge_image(out_path: &Path, input_files: &[&Path]) -> Result<(), String> {
    if input_files.is_empty() {
        return Err("no input files".into());
    }
    if input_files.len() > MAX_INODES {
        return Err(format!(
            "{} files given; the limit is {}",
            input_files.len(),
            MAX_INODES
        ));
    }

    let mut inodes: Vec<LinumInode> = Vec::with_capacity(input_files.len());
    let mut payloads: Vec<Vec<u8>> = Vec::with_capacity(input_files.len());
    let mut cursor = DATA_START_BLOCK as usize * BLOCK_SIZE;

    for path in input_files {
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("not a UTF-8 file name: {}", path.display()))?;
        let name = encode_name(fname)?;
        if inodes.iter().any(|i| i.name == name) {
            return Err(format!("two input files are named '{}'", fname));
        }

        let bytes = fs::read(path).map_err(|e| format!("read {}: {}", path.display(), e))?;
        inodes.push(LinumInode {
            name,
            byte_offset: cursor as u64,
            byte_size: bytes.len() as u64,
            fnv1a_64: fnv1a_64(&bytes),
            flags: FLAG_ACTIVE,
            _pad: 0,
        });
        // An empty file still takes one block, so every entry has its own extent.
        let span = align_up(bytes.len().max(1), BLOCK_SIZE).ok_or("image too large")?;
        cursor = cursor.checked_add(span).ok_or("image too large")?;
        payloads.push(bytes);
    }

    let mut sb = LinumSuper {
        magic: *MAGIC,
        version: VERSION,
        block_size: BLOCK_SIZE as u32,
        max_inodes: MAX_INODES as u32,
        used_inodes: inodes.len() as u32,
        total_blocks: (cursor / BLOCK_SIZE) as u64,
        data_start_block: DATA_START_BLOCK,
        checksum: 0,
        _pad: [0u8; 16],
    };
    sb.checksum = super_checksum(&sb);

    let mut image = vec![0u8; cursor];
    image[..size_of::<LinumSuper>()].copy_from_slice(struct_as_bytes(&sb));
    for (i, inode) in inodes.iter().enumerate() {
        let off = BLOCK_SIZE + i * size_of::<LinumInode>();
        image[off..off + size_of::<LinumInode>()].copy_from_slice(struct_as_bytes(inode));
    }
    for (inode, data) in inodes.iter().zip(&payloads) {
        let off = inode.byte_offset as usize;
        image[off..off + data.len()].copy_from_slice(data);
    }

    let mut out =
        File::create(out_path).map_err(|e| format!("create {}: {}", out_path.display(), e))?;
    out.write_all(&image)
        .and_then(|()| out.sync_all())
        .map_err(|e| format!("write {}: {}", out_path.display(), e))?;
    Ok(())
}

/// Reads an image from bytes. Fails if the superblock or any extent is unsound;
/// a sound extent whose checksum does not match is reported with `intact: false`.
pub fn read_image(data: &[u8]) -> Result<ImageReport, String> {
    let sb: LinumSuper = read_struct_unaligned(data, 0).ok_or("truncated superblock")?;
    if &sb.magic != MAGIC {
        return Err("not a HTLFS.01 image (bad magic)".into());
    }
    if super_checksum(&sb) != sb.checksum {
        return Err("superblock checksum mismatch".into());
    }
    if sb.version != VERSION
        || sb.block_size as usize != BLOCK_SIZE
        || sb.max_inodes as usize != MAX_INODES
        || sb.data_start_block != DATA_START_BLOCK
    {
        return Err(format!(
            "unsupported layout (version {}, block size {}, max inodes {}, data start {})",
            sb.version, sb.block_size, sb.max_inodes, sb.data_start_block
        ));
    }
    let used = sb.used_inodes as usize;
    if used > MAX_INODES {
        return Err(format!(
            "{} entries claimed; the limit is {}",
            used, MAX_INODES
        ));
    }
    let expected_len = (sb.total_blocks as usize).checked_mul(BLOCK_SIZE);
    if expected_len != Some(data.len()) {
        return Err(format!(
            "image is {} bytes but the superblock says {} blocks",
            data.len(),
            sb.total_blocks
        ));
    }

    let data_start = DATA_START_BLOCK as usize * BLOCK_SIZE;
    let mut entries: Vec<EntryReport> = Vec::with_capacity(used);
    for i in 0..used {
        let inode: LinumInode =
            read_struct_unaligned(data, BLOCK_SIZE + i * size_of::<LinumInode>())
                .ok_or("truncated inode table")?;
        let start = usize::try_from(inode.byte_offset)
            .map_err(|_| format!("entry {i}: offset too large"))?;
        let size =
            usize::try_from(inode.byte_size).map_err(|_| format!("entry {i}: size too large"))?;
        let end = start
            .checked_add(size)
            .ok_or_else(|| format!("entry {i}: extent overflows"))?;
        if start < data_start || end > data.len() {
            return Err(format!(
                "entry {i}: extent {start}..{end} lies outside the data area"
            ));
        }
        let name = name_of(&inode.name);
        if entries.iter().any(|e| e.name == name) {
            return Err(format!("entry {i}: duplicate name '{name}'"));
        }
        entries.push(EntryReport {
            intact: fnv1a_64(&data[start..end]) == inode.fnv1a_64,
            name,
            byte_offset: inode.byte_offset,
            byte_size: inode.byte_size,
            fnv1a_64: inode.fnv1a_64,
        });
    }
    Ok(ImageReport {
        image_bytes: data.len(),
        total_blocks: sb.total_blocks,
        entries,
    })
}

fn print_report(img_path: &Path, r: &ImageReport) {
    println!(
        "HTLFS.01 :: image={} :: size={} B ({} blocks) :: entries={}/{}",
        img_path.display(),
        r.image_bytes,
        r.total_blocks,
        r.entries.len(),
        MAX_INODES
    );
    println!(
        "IDX  NAME                             OFFSET       SIZE       FNV1A-64           CHECK"
    );
    for (i, e) in r.entries.iter().enumerate() {
        println!(
            "{:<4} {:<32} 0x{:08x}   {:<10} {:016x}   {}",
            i,
            e.name.escape_debug(),
            e.byte_offset,
            e.byte_size,
            e.fnv1a_64,
            if e.intact { "ok" } else { "CORRUPT" }
        );
    }
}

/// Reads, prints and checks an image. Any corrupt entry is an error.
pub fn verify_image(img_path: &Path) -> Result<(), String> {
    let data = fs::read(img_path).map_err(|e| format!("read {}: {}", img_path.display(), e))?;
    let report = read_image(&data)?;
    print_report(img_path, &report);
    match report.corrupt_count() {
        0 => Ok(()),
        n => Err(format!(
            "{} of {} entries are corrupt",
            n,
            report.entries.len()
        )),
    }
}

/// Copies one entry out of an image after checking its checksum.
pub fn extract_file(img_path: &Path, target_name: &str, dest_path: &Path) -> Result<usize, String> {
    let data = fs::read(img_path).map_err(|e| format!("read {}: {}", img_path.display(), e))?;
    let report = read_image(&data)?;
    let entry = report
        .entries
        .iter()
        .find(|e| e.name == target_name)
        .ok_or_else(|| format!("no entry named '{}'", target_name))?;
    if !entry.intact {
        return Err(format!(
            "entry '{}' is corrupt; nothing written",
            target_name
        ));
    }
    // read_image proved this range lies inside `data`.
    let start = entry.byte_offset as usize;
    let slice = &data[start..start + entry.byte_size as usize];
    fs::write(dest_path, slice).map_err(|e| format!("write {}: {}", dest_path.display(), e))?;
    Ok(slice.len())
}

const USAGE: &str = "\
ht-linumfs: flat 4 KiB-aligned image of whole files, each checked by FNV-1a 64

  ht-linumfs mkfs <image> <file>...                 build an image (up to 64 files, names up to 31 bytes)
  ht-linumfs verify <image>                         list entries; exit 1 if any is corrupt
  ht-linumfs ls <image>                             same as verify
  ht-linumfs extract <image> <entry> <output>       copy one checked entry out";

fn finish(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ht-linumfs: {e}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("mkfs") if args.len() >= 4 => {
            let out = Path::new(&args[2]);
            let files: Vec<&Path> = args[3..].iter().map(Path::new).collect();
            finish(forge_image(out, &files).and_then(|()| verify_image(out)))
        }
        Some("verify" | "ls") if args.len() == 3 => finish(verify_image(Path::new(&args[2]))),
        Some("extract") if args.len() == 5 => {
            let (img, name, dst) = (Path::new(&args[2]), &args[3], Path::new(&args[4]));
            finish(extract_file(img, name, dst).map(|n| {
                println!(
                    "HTLFS.01 EXTRACT :: {} -> {} ({} B checked)",
                    name,
                    dst.display(),
                    n
                );
            }))
        }
        Some("help" | "-h" | "--help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A private directory per test, removed on drop, so parallel runs never collide.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = env::temp_dir().join(format!(
                "ht-linumfs-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
        fn file(&self, name: &str, body: &[u8]) -> PathBuf {
            let p = self.0.join(name);
            fs::write(&p, body).unwrap();
            p
        }
        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn roundtrip_forge_verify_and_extract() {
        let s = Scratch::new();
        let a = s.file("a.txt", b"SOVEREIGN_SUBSTRATE_0x42");
        let empty = s.file("empty", b"");
        let img = s.path("img.ll");
        forge_image(&img, &[&a, &empty]).unwrap();
        verify_image(&img).unwrap();

        let out = s.path("out");
        assert_eq!(extract_file(&img, "a.txt", &out).unwrap(), 24);
        assert_eq!(fs::read(&out).unwrap(), b"SOVEREIGN_SUBSTRATE_0x42");
        assert_eq!(extract_file(&img, "empty", &out).unwrap(), 0);
        assert_eq!(fs::read(&out).unwrap(), b"");
    }

    #[test]
    fn corrupt_payload_fails_verify_and_extract() {
        let s = Scratch::new();
        let a = s.file("a.txt", b"payload");
        let img = s.path("img.ll");
        forge_image(&img, &[&a]).unwrap();
        let mut d = fs::read(&img).unwrap();
        d[2 * BLOCK_SIZE] ^= 0x01;
        fs::write(&img, &d).unwrap();

        let err = verify_image(&img).unwrap_err();
        assert!(err.contains("1 of 1 entries are corrupt"), "{err}");
        let out = s.path("out");
        assert!(extract_file(&img, "a.txt", &out)
            .unwrap_err()
            .contains("corrupt"));
        assert!(!out.exists(), "a corrupt entry must not be written out");
    }

    #[test]
    fn huge_extent_is_rejected_not_panicking() {
        let s = Scratch::new();
        let a = s.file("a.txt", b"x");
        let img = s.path("img.ll");
        forge_image(&img, &[&a]).unwrap();
        let mut d = fs::read(&img).unwrap();
        let size_field = BLOCK_SIZE + 40; // inode 0: byte_size
        d[size_field..size_field + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(read_image(&d).unwrap_err().contains("entry 0"));
    }

    #[test]
    fn long_names_are_refused_instead_of_cut() {
        let s = Scratch::new();
        // 20 two-byte characters: 40 bytes, which a 31-byte cut would split mid-character.
        let long = s.file(&"é".repeat(20), b"x");
        let err = forge_image(&s.path("img.ll"), &[&long]).unwrap_err();
        assert!(err.contains("the limit is 31 bytes"), "{err}");

        let fits = s.file(&"n".repeat(MAX_NAME_BYTES), b"y");
        let img = s.path("ok.ll");
        forge_image(&img, &[&fits]).unwrap();
        assert!(extract_file(&img, &"n".repeat(MAX_NAME_BYTES), &s.path("o")).is_ok());
    }

    #[test]
    fn duplicate_names_are_refused() {
        let s = Scratch::new();
        let a = s.file("same", b"one");
        fs::create_dir_all(s.path("sub")).unwrap();
        let b = s.path("sub").join("same");
        fs::write(&b, b"two").unwrap();
        let err = forge_image(&s.path("img.ll"), &[&a, &b]).unwrap_err();
        assert!(err.contains("two input files are named 'same'"), "{err}");
    }

    #[test]
    fn bad_superblock_and_size_are_rejected() {
        let s = Scratch::new();
        let a = s.file("a", b"x");
        let img = s.path("img.ll");
        forge_image(&img, &[&a]).unwrap();
        let good = fs::read(&img).unwrap();

        let mut bad_magic = good.clone();
        bad_magic[0] = b'X';
        assert!(read_image(&bad_magic).unwrap_err().contains("bad magic"));

        let mut bad_count = good.clone();
        bad_count[20] = 2; // used_inodes, without fixing the checksum
        assert!(read_image(&bad_count).unwrap_err().contains("checksum"));

        let mut truncated = good.clone();
        truncated.truncate(good.len() - BLOCK_SIZE);
        assert!(read_image(&truncated)
            .unwrap_err()
            .contains("superblock says"));

        assert!(read_image(&good[..10]).unwrap_err().contains("truncated"));
    }

    #[test]
    fn empty_and_oversized_inputs_are_refused() {
        let s = Scratch::new();
        assert!(forge_image(&s.path("img.ll"), &[])
            .unwrap_err()
            .contains("no input"));
        let files: Vec<PathBuf> = (0..=MAX_INODES)
            .map(|i| s.file(&format!("f{i}"), b"z"))
            .collect();
        let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
        assert!(forge_image(&s.path("img.ll"), &refs)
            .unwrap_err()
            .contains("the limit is 64"));
    }

    #[test]
    fn layout_matches_the_documented_offsets() {
        let s = Scratch::new();
        let a = s.file("a", &[7u8; 5000]);
        let b = s.file("b", b"bb");
        let img = s.path("img.ll");
        forge_image(&img, &[&a, &b]).unwrap();
        let r = read_image(&fs::read(&img).unwrap()).unwrap();
        assert_eq!(r.entries[0].byte_offset, 2 * BLOCK_SIZE as u64);
        assert_eq!(r.entries[1].byte_offset, 4 * BLOCK_SIZE as u64); // 5000 B spans 2 blocks
        assert_eq!(r.total_blocks, 5);
        assert_eq!(r.image_bytes, 5 * BLOCK_SIZE);
    }
}
