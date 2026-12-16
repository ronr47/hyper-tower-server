// MODE: Deterministic Memory Safety.
#![allow(dead_code)]

use std::ptr::read_volatile;
use std::ptr::write_volatile;

pub const DB_MMAP_BASE: u64 = 0x7000_0000;
pub const DB_MMAP_SIZE: u64 = 64 * 1024 * 1024; 
pub const DB_MMAP_END: u64  = DB_MMAP_BASE + DB_MMAP_SIZE;

pub const SCRAPE_RING_BASE: u64 = 0x7800_0000;
pub const SCRAPE_RING_SIZE: u64 = 1024 * 1024; 
pub const SCRAPE_RING_END: u64  = SCRAPE_RING_BASE + SCRAPE_RING_SIZE;

pub const DB_PAGE_SIZE: u32 = 4096; 
pub const RING_ENTRY_STRIDE: u64 = 32; 
pub const MAX_SCRAPE_ENTRIES: u32 = (SCRAPE_RING_SIZE / RING_ENTRY_STRIDE) as u32; 

#[derive(Copy, Clone, Debug)]
#[repr(C, align(8))]
pub struct ScrapedRecordDescriptor {
    pub record_id: u64,
    pub absolute_data_offset: u64,
    pub data_len: u64,
    pub valid_flag: u64, 
}

pub struct ScraperControlRing {
    pub head: u32,
    pub tail: u32,
}

/// Copies the cells of one page that hold `target_magic_marker` into the output ring.
///
/// # Safety
///
/// The function reads and writes fixed addresses, not memory it was given. The caller must make
/// sure that, for the whole call:
/// - `DB_MMAP_BASE..DB_MMAP_END` is mapped and readable;
/// - `SCRAPE_RING_BASE..SCRAPE_RING_END` is mapped and writable;
/// - nothing else reads or writes the ring slots it fills, and no Rust reference points into
///   either range.
///
/// The bounds of both ranges are checked here; their mapping is not.
pub unsafe fn scrape_database_page_block(
    control_ring: &mut ScraperControlRing,
    file_page_index: u32,
    target_magic_marker: u8
) -> Result<u32, &'static str> {
    let page_idx_u64 = file_page_index as u64;
    let page_byte_offset = page_idx_u64.checked_mul(DB_PAGE_SIZE as u64)
        .ok_or("FAIL: Database page block offset multiplication overflowed")?;
    let absolute_page_addr = DB_MMAP_BASE.checked_add(page_byte_offset)
        .ok_or("FAIL: Target database physical base calculation overflowed")?;
    let page_end_addr = absolute_page_addr.checked_add(DB_PAGE_SIZE as u64)
        .ok_or("FAIL: Page boundary definition structure computation overflowed")?;

    if absolute_page_addr < DB_MMAP_BASE || page_end_addr > DB_MMAP_END {
        return Err("FAIL: Targeted DB Page allocation exceeds current memory-mapped file bounds");
    }
    // Outside the ring, the head would index past its end, and a tail could never be caught up
    // with, so unread entries would be overwritten.
    if control_ring.head >= MAX_SCRAPE_ENTRIES || control_ring.tail >= MAX_SCRAPE_ENTRIES {
        return Err("FAIL: Output ring head or tail lies outside the ring");
    }

    let mut extraction_count: u32 = 0;
    let mut byte_cursor: u64 = absolute_page_addr;

    while byte_cursor < page_end_addr {
        assert!(byte_cursor < DB_MMAP_END, "FAIL: Scraping cursor wandered out of raw file partition");

        let cell_ptr = byte_cursor as *const u8;
        let current_cell_value: u8 = read_volatile(cell_ptr);

        if current_cell_value == target_magic_marker {
            let ring_head_u64 = control_ring.head as u64;
            let next_head = (control_ring.head + 1) % MAX_SCRAPE_ENTRIES;
            if next_head == control_ring.tail {
                return Err("FAIL: Output Extraction Ring Buffer is entirely saturated (Head caught Tail)");
            }
            
            let ring_slot_offset = ring_head_u64 * RING_ENTRY_STRIDE;
            let output_descriptor_addr = SCRAPE_RING_BASE.checked_add(ring_slot_offset)
                .ok_or("FAIL: Output ring slot allocation pointer offset address calculation overflowed")?;

            assert!(output_descriptor_addr + RING_ENTRY_STRIDE <= SCRAPE_RING_END, "FAIL: Scraping Output Ring has saturated allocation memory");
            assert!(output_descriptor_addr % std::mem::align_of::<ScrapedRecordDescriptor>() as u64 == 0, "FAIL: Target write descriptor pointer is misaligned");

            let target_desc_ptr = output_descriptor_addr as *mut ScrapedRecordDescriptor;
            let record_id = (extraction_count as u64)
                .checked_add(page_idx_u64.checked_mul(10000).ok_or("FAIL: Record tracking key arithmetic overflowed")?)
                .ok_or("FAIL: Identifier assignment calculation sequence wrapped parameters")?;

            let extracted_record = ScrapedRecordDescriptor {
                record_id,
                absolute_data_offset: byte_cursor,
                data_len: 128, 
                valid_flag: 1,
            };

            write_volatile(target_desc_ptr, extracted_record);
            control_ring.head = next_head;
            extraction_count += 1;
        }
        byte_cursor += 16; 
    }
    Ok(extraction_count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard, OnceLock};

    /// Both fixed regions, mapped once for the whole test binary. MAP_FIXED_NOREPLACE fails
    /// instead of replacing a mapping that is already there, so this can never clobber memory.
    fn regions() -> MutexGuard<'static, ()> {
        static MAPPED: OnceLock<()> = OnceLock::new();
        static LOCK: Mutex<()> = Mutex::new(());
        MAPPED.get_or_init(|| {
            for (base, size) in [(DB_MMAP_BASE, DB_MMAP_SIZE), (SCRAPE_RING_BASE, SCRAPE_RING_SIZE)] {
                // SAFETY: anonymous memory at an address that is checked to be free.
                let got = unsafe {
                    libc::mmap(
                        base as *mut libc::c_void,
                        size as usize,
                        libc::PROT_READ | libc::PROT_WRITE,
                        libc::MAP_PRIVATE
                            | libc::MAP_ANONYMOUS
                            | libc::MAP_NORESERVE
                            | libc::MAP_FIXED_NOREPLACE,
                        -1,
                        0,
                    )
                };
                assert_eq!(
                    got as u64,
                    base,
                    "cannot map {base:#x}: {}",
                    std::io::Error::last_os_error()
                );
            }
        });
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: both regions are mapped above and only touched while the lock is held.
        unsafe {
            std::ptr::write_bytes(DB_MMAP_BASE as *mut u8, 0, DB_PAGE_SIZE as usize * 2);
            std::ptr::write_bytes(SCRAPE_RING_BASE as *mut u8, 0, SCRAPE_RING_SIZE as usize);
            let last = DB_MMAP_END - DB_PAGE_SIZE as u64;
            std::ptr::write_bytes(last as *mut u8, 0, DB_PAGE_SIZE as usize);
        }
        guard
    }

    fn poke(page: u32, cell: u64, value: u8) {
        let addr = DB_MMAP_BASE + page as u64 * DB_PAGE_SIZE as u64 + cell;
        // SAFETY: inside the mapped DB region; callers hold the lock from regions().
        unsafe { (addr as *mut u8).write(value) };
    }

    fn slot(i: u32) -> ScrapedRecordDescriptor {
        let addr = SCRAPE_RING_BASE + i as u64 * RING_ENTRY_STRIDE;
        // SAFETY: inside the mapped ring; callers hold the lock from regions().
        unsafe { (addr as *const ScrapedRecordDescriptor).read() }
    }

    fn scrape(ring: &mut ScraperControlRing, page: u32, marker: u8) -> Result<u32, &'static str> {
        // SAFETY: regions() is held by every caller, so both ranges are mapped and private.
        unsafe { scrape_database_page_block(ring, page, marker) }
    }

    const LAST_PAGE: u32 = (DB_MMAP_SIZE / DB_PAGE_SIZE as u64) as u32 - 1;

    #[test]
    fn markers_on_16_byte_cells_become_ring_entries() {
        let _g = regions();
        for cell in [0, 16, 4080] {
            poke(1, cell, 0xAB);
        }
        poke(1, 1, 0xAB); // not at the start of a cell: ignored
        let mut ring = ScraperControlRing { head: 0, tail: 0 };
        assert_eq!(scrape(&mut ring, 1, 0xAB), Ok(3));
        assert_eq!(ring.head, 3);
        let base = DB_MMAP_BASE + DB_PAGE_SIZE as u64;
        for (i, cell) in [0u64, 16, 4080].into_iter().enumerate() {
            let d = slot(i as u32);
            assert_eq!(
                (d.record_id, d.absolute_data_offset, d.data_len, d.valid_flag),
                (10_000 + i as u64, base + cell, 128, 1)
            );
        }
    }

    #[test]
    fn the_last_page_is_read_and_the_one_after_it_refused() {
        let _g = regions();
        poke(LAST_PAGE, 4080, 7);
        let mut ring = ScraperControlRing { head: 0, tail: 0 };
        assert_eq!(scrape(&mut ring, LAST_PAGE, 7), Ok(1));
        for page in [LAST_PAGE + 1, u32::MAX] {
            assert!(scrape(&mut ring, page, 7).is_err(), "page {page}");
        }
        assert_eq!(ring.head, 1);
    }

    #[test]
    fn a_full_ring_is_an_error_and_keeps_one_slot_free() {
        let _g = regions();
        for cell in [0, 16, 32] {
            poke(0, cell, 9);
        }
        let mut ring = ScraperControlRing { head: MAX_SCRAPE_ENTRIES - 2, tail: 0 };
        assert!(scrape(&mut ring, 0, 9).is_err());
        assert_eq!(ring.head, MAX_SCRAPE_ENTRIES - 1);
    }

    #[test]
    fn a_head_outside_the_ring_is_an_error_not_a_panic() {
        for head in [MAX_SCRAPE_ENTRIES, MAX_SCRAPE_ENTRIES + 7, u32::MAX] {
            let _g = regions();
            poke(0, 0, 5);
            let mut ring = ScraperControlRing { head, tail: 0 };
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scrape(&mut ring, 0, 5)));
            assert!(matches!(r, Ok(Err(_))), "head {head}: {r:?}");
        }
    }

    #[test]
    fn a_tail_outside_the_ring_is_an_error_instead_of_overwriting_unread_entries() {
        let _g = regions();
        poke(0, 0, 5);
        let mut ring = ScraperControlRing { head: 0, tail: MAX_SCRAPE_ENTRIES + 1 };
        assert!(scrape(&mut ring, 0, 5).is_err());
        assert_eq!(ring.head, 0, "nothing may be written");
    }
}
