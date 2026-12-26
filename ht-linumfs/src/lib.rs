//! ht-linumfs: 4 KiB-aligned immutable code/file images checked by FNV-1a 64.
//!
//! Formats (little-endian, magic = "HTLFS.01"):
//!   v1 (HTLFS.01):
//!     block 0      superblock (64 B)
//!     block 1      inode table (64 x 64 B flat entries, max 31 B names)
//!     block 2..    file data, each file starting on a 4 KiB boundary
//!
//!   v2 (HTLFS.02):
//!     block 0             superblock (64 B; v2 fields in trailing 16 B)
//!     block 1..I-1        inode table (`inode_table_blocks` x 4 KiB)
//!     block I..N-1        name pool (`name_pool_bytes` UTF-8 basenames, zero-padded)
//!     block N..           file data, each unique file starting on a 4 KiB boundary

pub mod sha256;

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::mem::size_of;
use std::path::{Path, PathBuf};

pub const BLOCK_SIZE: usize = 4096;
pub const STREAM_BUF_SIZE: usize = 64 * 1024;
pub const MAX_INODES_V1: usize = 64;
pub const MAGIC: &[u8; 8] = b"HTLFS.01";
pub const VERSION_1: u32 = 1;
pub const VERSION_2: u32 = 2;
pub const MAX_NAME_BYTES_V1: usize = 31;
const DATA_START_BLOCK_V1: u64 = 2;
const SUPER_CHECKED_BYTES_V1: usize = 40;

pub const FLAG_ACTIVE: u32 = 1;
pub const FLAG_DEDUP: u32 = 1 << 1;
pub const SUPER_FLAG_CAS: u32 = 1;

pub const INODE_FILE: u32 = 1;
pub const INODE_DIR: u32 = 2;
pub const ROOT_PARENT: u32 = u32::MAX;
const INODES_PER_BLOCK: usize = BLOCK_SIZE / 64;
/// Offset inside Block 0 where HTLFS.02 stores the 32-byte SHA-256 Merkle root.
pub const MERKLE_OFFSET: usize = 64;

fn compute_merkle_v2(entries: &[LinumInodeV2], name_pool: &[u8]) -> [u8; 32] {
    let leaves: Vec<[u8; 32]> = entries
        .iter()
        .map(|e| {
            let noff = e.name_off as usize;
            let nend = noff.saturating_add(e.name_len as usize).min(name_pool.len());
            let mut h = sha256::Sha256::new();
            h.update(&name_pool[noff..nend]);
            h.update(&e.parent_inode.to_le_bytes());
            h.update(&e.kind.to_le_bytes());
            h.update(&e.byte_offset.to_le_bytes());
            h.update(&e.byte_size.to_le_bytes());
            h.update(&e.fnv1a_64.to_le_bytes());
            h.finalize()
        })
        .collect();
    sha256::merkle_root(&leaves)
}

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
    // v2 fields (zero in v1):
    pub inode_table_blocks: u32,
    pub name_pool_start_block: u32,
    pub name_pool_bytes: u32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LinumInodeV1 {
    pub name: [u8; 32],
    pub byte_offset: u64,
    pub byte_size: u64,
    pub fnv1a_64: u64,
    pub flags: u32,
    pub _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LinumInodeV2 {
    pub name_off: u32,
    pub name_len: u32,
    pub parent_inode: u32,
    pub kind: u32,
    pub byte_offset: u64,
    pub byte_size: u64,
    pub fnv1a_64: u64,
    pub mode: u32,
    pub flags: u32,
    pub _reserved: [u8; 16],
}

const _: () = assert!(size_of::<LinumSuper>() == 64);
const _: () = assert!(size_of::<LinumInodeV1>() == 64);
const _: () = assert!(size_of::<LinumInodeV2>() == 64);
const _: () = assert!(MAX_INODES_V1 * size_of::<LinumInodeV1>() <= BLOCK_SIZE);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryReport {
    pub name: String,
    pub kind: u32,
    pub byte_offset: u64,
    pub byte_size: u64,
    pub fnv1a_64: u64,
    pub dedup: bool,
    pub intact: bool,
}

#[derive(Debug)]
pub struct ImageReport {
    pub version: u32,
    pub image_bytes: u64,
    pub total_blocks: u64,
    pub max_inodes: usize,
    pub cas_enabled: bool,
    pub dedup_entries: usize,
    pub entries: Vec<EntryReport>,
}

impl ImageReport {
    pub fn corrupt_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.kind == INODE_FILE && !e.intact)
            .count()
    }
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[inline]
fn fnv1a_update(mut h: u64, data: &[u8]) -> u64 {
    for &b in data {
        h ^= u64::from(b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

pub fn fnv1a_64(data: &[u8]) -> u64 {
    fnv1a_update(FNV_OFFSET, data)
}

fn hash_file_streaming(path: &Path) -> Result<(u64, u64), String> {
    let mut f = File::open(path).map_err(|e| format!("open {}: {}", path.display(), e))?;
    let mut buf = [0u8; STREAM_BUF_SIZE];
    let mut h = FNV_OFFSET;
    let mut total = 0u64;
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("read {}: {}", path.display(), e))?;
        if n == 0 {
            break;
        }
        h = fnv1a_update(h, &buf[..n]);
        total = total.checked_add(n as u64).ok_or("file too large")?;
    }
    Ok((total, h))
}

fn hash_slice_streaming(f: &mut File, start: u64, size: u64) -> Result<u64, String> {
    f.seek(SeekFrom::Start(start))
        .map_err(|e| format!("seek {start}: {e}"))?;
    let mut buf = [0u8; STREAM_BUF_SIZE];
    let mut h = FNV_OFFSET;
    let mut rem = size;
    while rem > 0 {
        let to_read = (rem.min(STREAM_BUF_SIZE as u64)) as usize;
        let n = f
            .read(&mut buf[..to_read])
            .map_err(|e| format!("read at {start}: {e}"))?;
        if n == 0 {
            return Err("unexpected EOF while hashing extent".into());
        }
        h = fnv1a_update(h, &buf[..n]);
        rem -= n as u64;
    }
    Ok(h)
}

fn copy_file_streaming(src: &Path, dst: &mut File) -> Result<u64, String> {
    let mut f = File::open(src).map_err(|e| format!("open {}: {}", src.display(), e))?;
    let mut buf = [0u8; STREAM_BUF_SIZE];
    let mut written = 0u64;
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("read {}: {}", src.display(), e))?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n])
            .map_err(|e| format!("write image: {e}"))?;
        written = written.checked_add(n as u64).ok_or("image too large")?;
    }
    Ok(written)
}

fn write_zero_pad(dst: &mut File, count: u64) -> Result<(), String> {
    let zeros = [0u8; BLOCK_SIZE];
    let mut rem = count;
    while rem > 0 {
        let n = (rem.min(BLOCK_SIZE as u64)) as usize;
        dst.write_all(&zeros[..n])
            .map_err(|e| format!("write pad: {e}"))?;
        rem -= n as u64;
    }
    Ok(())
}

fn align_up_u64(val: u64, align: u64) -> Option<u64> {
    debug_assert!(align.is_power_of_two());
    Some(val.checked_add(align - 1)? & !(align - 1))
}

fn struct_as_bytes<T: Copy>(val: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((val as *const T).cast::<u8>(), size_of::<T>()) }
}

fn read_struct_unaligned<T: Copy>(buf: &[u8], off: usize) -> Option<T> {
    if off.checked_add(size_of::<T>())? > buf.len() {
        return None;
    }
    Some(unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off).cast::<T>()) })
}

fn super_checksum_v1(sb: &LinumSuper) -> u64 {
    fnv1a_64(&struct_as_bytes(sb)[..SUPER_CHECKED_BYTES_V1])
}

fn super_checksum_v2(sb: &LinumSuper) -> u64 {
    let bytes = struct_as_bytes(sb);
    let mut buf = [0u8; 56];
    buf[..40].copy_from_slice(&bytes[..40]);
    buf[40..56].copy_from_slice(&bytes[48..64]);
    fnv1a_64(&buf)
}

fn name_of_v1(raw: &[u8; 32]) -> String {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).into_owned()
}

fn encode_name_v1(name: &str) -> Result<[u8; 32], String> {
    if name.is_empty() {
        return Err("empty file name".into());
    }
    if name.len() > MAX_NAME_BYTES_V1 {
        return Err(format!(
            "name '{}' is {} bytes; the v1 limit is {} bytes",
            name,
            name.len(),
            MAX_NAME_BYTES_V1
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

/// Builds a legacy HTLFS.01 image from whole files using streaming I/O.
pub fn forge_image_v1(out_path: &Path, input_files: &[&Path]) -> Result<(), String> {
    if input_files.is_empty() {
        return Err("no input files".into());
    }
    if input_files.len() > MAX_INODES_V1 {
        return Err(format!(
            "{} files given; the v1 limit is {}",
            input_files.len(),
            MAX_INODES_V1
        ));
    }

    let mut inodes: Vec<LinumInodeV1> = Vec::with_capacity(input_files.len());
    let mut cursor = DATA_START_BLOCK_V1 * BLOCK_SIZE as u64;

    for path in input_files {
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("not a UTF-8 file name: {}", path.display()))?;
        let name = encode_name_v1(fname)?;
        if inodes.iter().any(|i| i.name == name) {
            return Err(format!("two input files are named '{}'", fname));
        }

        let (size, hash) = hash_file_streaming(path)?;
        inodes.push(LinumInodeV1 {
            name,
            byte_offset: cursor,
            byte_size: size,
            fnv1a_64: hash,
            flags: FLAG_ACTIVE,
            _pad: 0,
        });
        let span = align_up_u64(size.max(1), BLOCK_SIZE as u64).ok_or("image too large")?;
        cursor = cursor.checked_add(span).ok_or("image too large")?;
    }

    let mut sb = LinumSuper {
        magic: *MAGIC,
        version: VERSION_1,
        block_size: BLOCK_SIZE as u32,
        max_inodes: MAX_INODES_V1 as u32,
        used_inodes: inodes.len() as u32,
        total_blocks: cursor / BLOCK_SIZE as u64,
        data_start_block: DATA_START_BLOCK_V1,
        checksum: 0,
        inode_table_blocks: 0,
        name_pool_start_block: 0,
        name_pool_bytes: 0,
        flags: 0,
    };
    sb.checksum = super_checksum_v1(&sb);

    let mut out =
        File::create(out_path).map_err(|e| format!("create {}: {}", out_path.display(), e))?;
    out.write_all(struct_as_bytes(&sb))
        .map_err(|e| format!("write superblock: {e}"))?;
    write_zero_pad(&mut out, (BLOCK_SIZE - size_of::<LinumSuper>()) as u64)?;

    for inode in &inodes {
        out.write_all(struct_as_bytes(inode))
            .map_err(|e| format!("write inode: {e}"))?;
    }
    let rem_inode_pad = BLOCK_SIZE - inodes.len() * size_of::<LinumInodeV1>();
    write_zero_pad(&mut out, rem_inode_pad as u64)?;

    for (path, inode) in input_files.iter().zip(&inodes) {
        let written = copy_file_streaming(path, &mut out)?;
        let span = align_up_u64(inode.byte_size.max(1), BLOCK_SIZE as u64).unwrap();
        write_zero_pad(&mut out, span - written)?;
    }

    out.sync_all()
        .map_err(|e| format!("sync {}: {}", out_path.display(), e))
}

struct PendingEntry {
    name: String,
    parent: u32,
    kind: u32,
    path: PathBuf,
}

fn collect_path(
    path: &Path,
    parent: u32,
    out: &mut Vec<PendingEntry>,
    seen: &mut HashSet<(u32, String)>,
) -> Result<(), String> {
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("not a UTF-8 name: {}", path.display()))?
        .to_string();
    if fname.is_empty() || fname.contains('/') || fname.as_bytes().contains(&0) {
        return Err(format!("invalid entry name '{}'", fname.escape_debug()));
    }
    if !seen.insert((parent, fname.clone())) {
        return Err(format!("duplicate entry '{}' in same directory", fname));
    }

    let meta = fs::metadata(path).map_err(|e| format!("stat {}: {}", path.display(), e))?;
    if meta.is_dir() {
        let dir_idx = u32::try_from(out.len()).map_err(|_| "too many entries")?;
        out.push(PendingEntry {
            name: fname,
            parent,
            kind: INODE_DIR,
            path: path.to_path_buf(),
        });
        let mut children: Vec<_> = fs::read_dir(path)
            .map_err(|e| format!("readdir {}: {}", path.display(), e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("readdir {}: {}", path.display(), e))?;
        children.sort_by_key(|e| e.file_name());
        for child in children {
            collect_path(&child.path(), dir_idx, out, seen)?;
        }
    } else {
        out.push(PendingEntry {
            name: fname,
            parent,
            kind: INODE_FILE,
            path: path.to_path_buf(),
        });
    }
    Ok(())
}

/// Builds an HTLFS.02 image with content-addressed extent deduplication (CAS)
/// and streaming I/O (64 KiB buffer).
pub fn forge_image_v2(out_path: &Path, inputs: &[&Path]) -> Result<(), String> {
    if inputs.is_empty() {
        return Err("no input paths".into());
    }

    let mut pending = Vec::new();
    let mut seen = HashSet::new();
    for p in inputs {
        collect_path(p, ROOT_PARENT, &mut pending, &mut seen)?;
    }

    let used_inodes = pending.len();
    let inode_table_blocks = (used_inodes.max(1)).div_ceil(INODES_PER_BLOCK);
    let max_inodes = inode_table_blocks * INODES_PER_BLOCK;

    let mut name_pool = Vec::new();
    let mut name_spans = Vec::with_capacity(used_inodes);
    for e in &pending {
        let name_off = u32::try_from(name_pool.len()).map_err(|_| "name pool too large")?;
        let name_len = u32::try_from(e.name.len()).map_err(|_| "name too large")?;
        name_pool.extend_from_slice(e.name.as_bytes());
        name_spans.push((name_off, name_len));
    }

    let name_pool_start_block = 1 + inode_table_blocks;
    let name_pool_blocks = if name_pool.is_empty() {
        0
    } else {
        name_pool.len().div_ceil(BLOCK_SIZE)
    };
    let data_start_block = name_pool_start_block + name_pool_blocks;
    let mut cursor = (data_start_block as u64)
        .checked_mul(BLOCK_SIZE as u64)
        .ok_or("image too large")?;

    // CAS map: (byte_size, fnv1a_64) -> existing 4 KiB-aligned byte_offset
    let mut cas_extents: HashMap<(u64, u64), u64> = HashMap::new();
    let mut disk_inodes = Vec::with_capacity(used_inodes);
    let mut write_list: Vec<(&Path, u64)> = Vec::new();

    for ((name_off, name_len), e) in name_spans.into_iter().zip(&pending) {
        if e.kind == INODE_DIR {
            disk_inodes.push(LinumInodeV2 {
                name_off,
                name_len,
                parent_inode: e.parent,
                kind: INODE_DIR,
                byte_offset: 0,
                byte_size: 0,
                fnv1a_64: 0,
                mode: 0o755,
                flags: FLAG_ACTIVE,
                _reserved: [0u8; 16],
            });
        } else {
            let (size, hash) = hash_file_streaming(&e.path)?;
            if let Some(&existing_off) = cas_extents.get(&(size, hash)) {
                disk_inodes.push(LinumInodeV2 {
                    name_off,
                    name_len,
                    parent_inode: e.parent,
                    kind: INODE_FILE,
                    byte_offset: existing_off,
                    byte_size: size,
                    fnv1a_64: hash,
                    mode: 0o644,
                    flags: FLAG_ACTIVE | FLAG_DEDUP,
                    _reserved: [0u8; 16],
                });
            } else {
                let off = cursor;
                cas_extents.insert((size, hash), off);
                disk_inodes.push(LinumInodeV2 {
                    name_off,
                    name_len,
                    parent_inode: e.parent,
                    kind: INODE_FILE,
                    byte_offset: off,
                    byte_size: size,
                    fnv1a_64: hash,
                    mode: 0o644,
                    flags: FLAG_ACTIVE,
                    _reserved: [0u8; 16],
                });
                write_list.push((&e.path, size));
                let span = align_up_u64(size.max(1), BLOCK_SIZE as u64).ok_or("image too large")?;
                cursor = cursor.checked_add(span).ok_or("image too large")?;
            }
        }
    }

    let mut sb = LinumSuper {
        magic: *MAGIC,
        version: VERSION_2,
        block_size: BLOCK_SIZE as u32,
        max_inodes: max_inodes as u32,
        used_inodes: used_inodes as u32,
        total_blocks: cursor / BLOCK_SIZE as u64,
        data_start_block: data_start_block as u64,
        checksum: 0,
        inode_table_blocks: inode_table_blocks as u32,
        name_pool_start_block: name_pool_start_block as u32,
        name_pool_bytes: name_pool.len() as u32,
        flags: SUPER_FLAG_CAS,
    };
    sb.checksum = super_checksum_v2(&sb);

    // Stream image directly to disk: superblock -> inode table -> name pool -> unique extents
    let mut out =
        File::create(out_path).map_err(|e| format!("create {}: {}", out_path.display(), e))?;
    let merkle = compute_merkle_v2(&disk_inodes, &name_pool);
    out.write_all(struct_as_bytes(&sb))
        .map_err(|e| format!("write superblock: {e}"))?;
    out.write_all(&merkle)
        .map_err(|e| format!("write merkle root: {e}"))?;
    write_zero_pad(&mut out, (BLOCK_SIZE - size_of::<LinumSuper>() - 32) as u64)?;

    for inode in &disk_inodes {
        out.write_all(struct_as_bytes(inode))
            .map_err(|e| format!("write inode: {e}"))?;
    }
    let inode_pad = inode_table_blocks * BLOCK_SIZE - used_inodes * size_of::<LinumInodeV2>();
    write_zero_pad(&mut out, inode_pad as u64)?;

    if !name_pool.is_empty() {
        out.write_all(&name_pool)
            .map_err(|e| format!("write name pool: {e}"))?;
        let pool_pad = name_pool_blocks * BLOCK_SIZE - name_pool.len();
        write_zero_pad(&mut out, pool_pad as u64)?;
    }

    for (path, size) in write_list {
        let written = copy_file_streaming(path, &mut out)?;
        if written != size {
            return Err(format!("file changed during build: {}", path.display()));
        }
        let span = align_up_u64(size.max(1), BLOCK_SIZE as u64).unwrap();
        write_zero_pad(&mut out, span - written)?;
    }

    out.sync_all()
        .map_err(|e| format!("sync {}: {}", out_path.display(), e))
}

fn read_exact_at(f: &mut File, offset: u64, buf: &mut [u8]) -> Result<(), String> {
    f.seek(SeekFrom::Start(offset))
        .map_err(|e| format!("seek {offset}: {e}"))?;
    f.read_exact(buf)
        .map_err(|e| format!("read at {offset}: {e}"))
}

fn read_image_v1_stream(sb: LinumSuper, f: &mut File, img_len: u64) -> Result<ImageReport, String> {
    if super_checksum_v1(&sb) != sb.checksum {
        return Err("superblock checksum mismatch".into());
    }
    if sb.block_size as usize != BLOCK_SIZE
        || sb.max_inodes as usize != MAX_INODES_V1
        || sb.data_start_block != DATA_START_BLOCK_V1
    {
        return Err("unsupported v1 layout".into());
    }
    let used = sb.used_inodes as usize;
    if used > MAX_INODES_V1 {
        return Err(format!(
            "{} entries claimed; the v1 limit is {}",
            used, MAX_INODES_V1
        ));
    }
    let expected_len = sb.total_blocks.checked_mul(BLOCK_SIZE as u64);
    if expected_len != Some(img_len) {
        return Err(format!(
            "image is {} bytes but the superblock says {} blocks",
            img_len, sb.total_blocks
        ));
    }

    let mut inode_buf = [0u8; BLOCK_SIZE];
    read_exact_at(f, BLOCK_SIZE as u64, &mut inode_buf)?;
    let data_start = DATA_START_BLOCK_V1 * BLOCK_SIZE as u64;
    let mut entries = Vec::with_capacity(used);

    for i in 0..used {
        let inode: LinumInodeV1 =
            read_struct_unaligned(&inode_buf, i * size_of::<LinumInodeV1>())
                .ok_or("truncated inode table")?;
        let end = inode
            .byte_offset
            .checked_add(inode.byte_size)
            .ok_or_else(|| format!("entry {i}: extent overflows"))?;
        if inode.byte_offset < data_start || end > img_len {
            return Err(format!(
                "entry {i}: extent {}..{} lies outside the data area",
                inode.byte_offset, end
            ));
        }
        let name = name_of_v1(&inode.name);
        if entries.iter().any(|e: &EntryReport| e.name == name) {
            return Err(format!("entry {i}: duplicate name '{name}'"));
        }
        let actual_hash = hash_slice_streaming(f, inode.byte_offset, inode.byte_size)?;
        entries.push(EntryReport {
            name,
            kind: INODE_FILE,
            byte_offset: inode.byte_offset,
            byte_size: inode.byte_size,
            fnv1a_64: inode.fnv1a_64,
            dedup: false,
            intact: actual_hash == inode.fnv1a_64,
        });
    }

    Ok(ImageReport {
        version: VERSION_1,
        image_bytes: img_len,
        total_blocks: sb.total_blocks,
        max_inodes: MAX_INODES_V1,
        cas_enabled: false,
        dedup_entries: 0,
        entries,
    })
}

fn read_image_v2_stream(sb: LinumSuper, f: &mut File, img_len: u64) -> Result<ImageReport, String> {
    if super_checksum_v2(&sb) != sb.checksum {
        return Err("superblock checksum mismatch".into());
    }
    if sb.block_size as usize != BLOCK_SIZE || sb.inode_table_blocks == 0 {
        return Err("unsupported v2 layout".into());
    }
    let inode_blocks = sb.inode_table_blocks as usize;
    let max_inodes = inode_blocks
        .checked_mul(INODES_PER_BLOCK)
        .ok_or("inode table overflow")?;
    if sb.max_inodes as usize != max_inodes {
        return Err("max_inodes mismatch in v2 superblock".into());
    }
    let used = sb.used_inodes as usize;
    if used > max_inodes {
        return Err(format!("{} entries claimed; limit is {}", used, max_inodes));
    }
    let pool_start_block = sb.name_pool_start_block as usize;
    if pool_start_block != 1 + inode_blocks {
        return Err("invalid name_pool_start_block".into());
    }
    let pool_bytes = sb.name_pool_bytes as usize;
    let pool_blocks = if pool_bytes == 0 {
        0
    } else {
        pool_bytes.div_ceil(BLOCK_SIZE)
    };
    if sb.data_start_block as usize != pool_start_block + pool_blocks {
        return Err("invalid data_start_block".into());
    }
    let expected_len = sb.total_blocks.checked_mul(BLOCK_SIZE as u64);
    if expected_len != Some(img_len) {
        return Err(format!(
            "image is {} bytes but the superblock says {} blocks",
            img_len, sb.total_blocks
        ));
    }

    let mut inode_table = vec![0u8; inode_blocks * BLOCK_SIZE];
    read_exact_at(f, BLOCK_SIZE as u64, &mut inode_table)?;
    let mut pool_slice = vec![0u8; pool_bytes];
    if pool_bytes > 0 {
        read_exact_at(f, (pool_start_block * BLOCK_SIZE) as u64, &mut pool_slice)?;
    }

    let data_start = sb.data_start_block * BLOCK_SIZE as u64;
    let mut raw_inodes = Vec::with_capacity(used);
    let mut names = Vec::with_capacity(used);
    let mut seen = HashSet::with_capacity(used);
    for i in 0..used {
        let inode: LinumInodeV2 =
            read_struct_unaligned(&inode_table, i * size_of::<LinumInodeV2>())
                .ok_or("truncated inode table")?;
        let noff = inode.name_off as usize;
        let nlen = inode.name_len as usize;
        let nend = noff.checked_add(nlen).ok_or("name offset overflow")?;
        let nbytes = pool_slice.get(noff..nend).ok_or("name out of bounds")?;
        let base = std::str::from_utf8(nbytes)
            .map_err(|_| format!("entry {i}: non-UTF-8 name"))?
            .to_string();
        if base.is_empty() || base.contains('/') || base.as_bytes().contains(&0) {
            return Err(format!("entry {i}: invalid name"));
        }
        if !seen.insert((inode.parent_inode, base.clone())) {
            return Err(format!("entry {i}: duplicate name '{base}'"));
        }
        raw_inodes.push(inode);
        names.push(base);
    }

    let mut stored_merkle = [0u8; 32];
    read_exact_at(f, MERKLE_OFFSET as u64, &mut stored_merkle)?;
    let computed_merkle = compute_merkle_v2(&raw_inodes, &pool_slice);
    if stored_merkle != computed_merkle {
        return Err(format!(
            "Block 0 MERKLE-SHA256 mismatch (stored={}, computed={})",
            sha256::hex32(&stored_merkle),
            sha256::hex32(&computed_merkle)
        ));
    }

    let mut full_paths = Vec::with_capacity(used);
    let mut path_cache: HashMap<usize, String> = HashMap::with_capacity(used);
    for i in 0..used {
        let mut parts = Vec::new();
        let mut cur = i;
        let mut depth = 0usize;
        loop {
            if let Some(cached) = path_cache.get(&cur) {
                parts.push(cached.clone());
                break;
            }
            parts.push(names[cur].clone());
            let parent = raw_inodes[cur].parent_inode;
            if parent == ROOT_PARENT {
                break;
            }
            let pidx = parent as usize;
            if pidx >= used || raw_inodes[pidx].kind != INODE_DIR {
                return Err(format!("entry {i}: invalid parent inode {parent}"));
            }
            depth += 1;
            if depth > used {
                return Err(format!("entry {i}: directory cycle detected"));
            }
            cur = pidx;
        }
        parts.reverse();
        let joined = parts.join("/");
        path_cache.insert(i, joined.clone());
        full_paths.push(joined);
    }

    // Cache verified extent hashes so deduplicated extents are only read once.
    let mut verified_extents: HashMap<(u64, u64), u64> = HashMap::new();
    let mut dedup_entries = 0usize;
    let mut entries = Vec::with_capacity(used);
    for (i, (inode, full_name)) in raw_inodes.into_iter().zip(full_paths).enumerate() {
        match inode.kind {
            INODE_DIR => {
                if inode.byte_offset != 0 || inode.byte_size != 0 {
                    return Err(format!("dir entry {i}: non-zero extent"));
                }
                entries.push(EntryReport {
                    name: full_name,
                    kind: INODE_DIR,
                    byte_offset: 0,
                    byte_size: 0,
                    fnv1a_64: 0,
                    dedup: false,
                    intact: true,
                });
            }
            INODE_FILE => {
                let end = inode
                    .byte_offset
                    .checked_add(inode.byte_size)
                    .ok_or_else(|| format!("entry {i}: extent overflows"))?;
                if inode.byte_offset < data_start
                    || inode.byte_offset % BLOCK_SIZE as u64 != 0
                    || end > img_len
                {
                    return Err(format!(
                        "entry {i}: extent {}..{} lies outside aligned data area",
                        inode.byte_offset, end
                    ));
                }
                let actual_hash =
                    if let Some(&cached) = verified_extents.get(&(inode.byte_offset, inode.byte_size)) {
                        cached
                    } else {
                        let h = hash_slice_streaming(f, inode.byte_offset, inode.byte_size)?;
                        verified_extents.insert((inode.byte_offset, inode.byte_size), h);
                        h
                    };
                let is_dedup = (inode.flags & FLAG_DEDUP) != 0;
                if is_dedup {
                    dedup_entries += 1;
                }
                entries.push(EntryReport {
                    name: full_name,
                    kind: INODE_FILE,
                    byte_offset: inode.byte_offset,
                    byte_size: inode.byte_size,
                    fnv1a_64: inode.fnv1a_64,
                    dedup: is_dedup,
                    intact: actual_hash == inode.fnv1a_64,
                });
            }
            k => return Err(format!("entry {i}: unknown inode kind {k}")),
        }
    }

    Ok(ImageReport {
        version: VERSION_2,
        image_bytes: img_len,
        total_blocks: sb.total_blocks,
        max_inodes,
        cas_enabled: (sb.flags & SUPER_FLAG_CAS) != 0,
        dedup_entries,
        entries,
    })
}

/// Streams and validates either HTLFS.01 (v1) or HTLFS.02 (v2) image from disk.
pub fn read_image_file(img_path: &Path) -> Result<ImageReport, String> {
    let mut f = File::open(img_path).map_err(|e| format!("open {}: {}", img_path.display(), e))?;
    let img_len = f
        .metadata()
        .map_err(|e| format!("stat {}: {}", img_path.display(), e))?
        .len();
    if img_len < size_of::<LinumSuper>() as u64 {
        return Err("truncated superblock".into());
    }
    let mut sb_buf = [0u8; size_of::<LinumSuper>()];
    read_exact_at(&mut f, 0, &mut sb_buf)?;
    let sb: LinumSuper = read_struct_unaligned(&sb_buf, 0).ok_or("truncated superblock")?;
    if &sb.magic != MAGIC {
        return Err("not a HTLFS.01 image (bad magic)".into());
    }
    match sb.version {
        VERSION_1 => read_image_v1_stream(sb, &mut f, img_len),
        VERSION_2 => read_image_v2_stream(sb, &mut f, img_len),
        v => Err(format!("unsupported version {v}")),
    }
}

pub fn print_report(img_path: &Path, r: &ImageReport) {
    println!(
        "HTLFS.0{} :: image={} :: size={} B ({} blocks) :: entries={}/{} :: cas={} (dedup={})",
        r.version,
        img_path.display(),
        r.image_bytes,
        r.total_blocks,
        r.entries.len(),
        r.max_inodes,
        if r.cas_enabled { "on" } else { "off" },
        r.dedup_entries
    );
    let leaves: Vec<[u8; 32]> = r
        .entries
        .iter()
        .map(|e| {
            let mut h = sha256::Sha256::new();
            h.update(e.name.as_bytes());
            h.update(&e.byte_offset.to_le_bytes());
            h.update(&e.byte_size.to_le_bytes());
            h.update(&e.fnv1a_64.to_le_bytes());
            h.finalize()
        })
        .collect();
    let root = sha256::merkle_root(&leaves);
    println!("MERKLE-SHA256 :: {}", sha256::hex32(&root));
    println!(
        "IDX  TYPE NAME                             OFFSET       SIZE       FNV1A-64           CHECK"
    );
    for (i, e) in r.entries.iter().enumerate() {
        let kind = if e.kind == INODE_DIR {
            "dir "
        } else if e.dedup {
            "dup "
        } else {
            "file"
        };
        println!(
            "{:<4} {} {:<32} 0x{:08x}   {:<10} {:016x}   {}",
            i,
            kind,
            e.name.escape_debug(),
            e.byte_offset,
            e.byte_size,
            e.fnv1a_64,
            if e.intact { "ok" } else { "CORRUPT" }
        );
    }
}

pub fn verify_image(img_path: &Path) -> Result<(), String> {
    let report = read_image_file(img_path)?;
    print_report(img_path, &report);
    match report.corrupt_count() {
        0 => Ok(()),
        n => Err(format!("{} file entries are corrupt", n)),
    }
}

/// Streams a single checked file entry out of an image using a 64 KiB buffer.
pub fn extract_file(img_path: &Path, target_name: &str, dest_path: &Path) -> Result<u64, String> {
    let report = read_image_file(img_path)?;
    let entry = report
        .entries
        .iter()
        .find(|e| e.name == target_name)
        .ok_or_else(|| format!("no entry named '{}'", target_name))?;
    if entry.kind == INODE_DIR {
        return Err(format!("'{}' is a directory, not a file", target_name));
    }
    if !entry.intact {
        return Err(format!(
            "entry '{}' is corrupt; nothing written",
            target_name
        ));
    }

    let mut src = File::open(img_path).map_err(|e| format!("open {}: {}", img_path.display(), e))?;
    src.seek(SeekFrom::Start(entry.byte_offset))
        .map_err(|e| format!("seek {}: {e}", entry.byte_offset))?;
    let mut dst =
        File::create(dest_path).map_err(|e| format!("create {}: {}", dest_path.display(), e))?;

    let mut buf = [0u8; STREAM_BUF_SIZE];
    let mut rem = entry.byte_size;
    while rem > 0 {
        let to_read = (rem.min(STREAM_BUF_SIZE as u64)) as usize;
        let n = src
            .read(&mut buf[..to_read])
            .map_err(|e| format!("read {}: {}", img_path.display(), e))?;
        if n == 0 {
            return Err("unexpected EOF during extract".into());
        }
        dst.write_all(&buf[..n])
            .map_err(|e| format!("write {}: {}", dest_path.display(), e))?;
        rem -= n as u64;
    }
    dst.sync_all()
        .map_err(|e| format!("sync {}: {}", dest_path.display(), e))?;
    Ok(entry.byte_size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "ht-linumfs-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
        fn file(&self, rel: &str, body: &[u8]) -> PathBuf {
            let p = self.0.join(rel);
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).unwrap();
            }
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
    fn v1_roundtrip_backward_compat() {
        let s = Scratch::new();
        let a = s.file("a.txt", b"SOVEREIGN_0x42");
        let img = s.path("v1.ll");
        forge_image_v1(&img, &[&a]).unwrap();
        let r = read_image_file(&img).unwrap();
        assert_eq!(r.version, VERSION_1);
        assert_eq!(r.entries.len(), 1);
        assert_eq!(r.entries[0].name, "a.txt");
    }

    #[test]
    fn v2_directory_tree_and_long_names() {
        let s = Scratch::new();
        let root = s.path("repo");
        s.file("repo/src/lib.rs", b"pub fn truth() -> u8 { 0x42 }");
        let long_name = format!("repo/{}.txt", "a".repeat(48));
        s.file(&long_name, b"long name payload");
        let img = s.path("v2.ll");

        forge_image_v2(&img, &[&root]).unwrap();
        verify_image(&img).unwrap();

        let out = s.path("out_lib.rs");
        assert_eq!(
            extract_file(&img, "repo/src/lib.rs", &out).unwrap(),
            b"pub fn truth() -> u8 { 0x42 }".len() as u64
        );
        assert_eq!(fs::read(&out).unwrap(), b"pub fn truth() -> u8 { 0x42 }");
    }

    #[test]
    fn v2_supports_more_than_64_files() {
        let s = Scratch::new();
        let dir = s.path("many");
        for i in 0..80 {
            s.file(&format!("many/f{i}.txt"), format!("body {i}").as_bytes());
        }
        let img = s.path("many.ll");
        forge_image_v2(&img, &[&dir]).unwrap();
        let r = read_image_file(&img).unwrap();
        assert_eq!(r.version, VERSION_2);
        assert_eq!(r.entries.len(), 81);
        assert_eq!(r.corrupt_count(), 0);
    }

    #[test]
    fn v2_cas_deduplicates_identical_files() {
        let s = Scratch::new();
        let dir = s.path("cas");
        let payload = vec![0x42u8; 8192]; // 2 blocks
        s.file("cas/one.bin", &payload);
        s.file("cas/two.bin", &payload);
        s.file("cas/three.bin", &payload);
        let img = s.path("cas.ll");
        forge_image_v2(&img, &[&dir]).unwrap();
        let r = read_image_file(&img).unwrap();
        assert!(r.cas_enabled);
        assert_eq!(r.dedup_entries, 2);
        assert_eq!(r.corrupt_count(), 0);

        let files: Vec<_> = r.entries.iter().filter(|e| e.kind == INODE_FILE).collect();
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].byte_offset, files[1].byte_offset);
        assert_eq!(files[0].byte_offset, files[2].byte_offset);
        // Superblock (1) + inode table (1) + name pool (1) + 1 unique 2-block extent (2) = 5 blocks
        assert_eq!(r.total_blocks, 5);
    }

    #[test]
    fn v2_corrupt_payload_detected() {
        let s = Scratch::new();
        let f = s.file("data.bin", b"integrity");
        let img = s.path("c.ll");
        forge_image_v2(&img, &[&f]).unwrap();
        let mut d = fs::read(&img).unwrap();
        let sb: LinumSuper = read_struct_unaligned(&d, 0).unwrap();
        let data_off = sb.data_start_block as usize * BLOCK_SIZE;
        d[data_off] ^= 0xFF;
        fs::write(&img, &d).unwrap();
        assert!(verify_image(&img).is_err());
    }
}
