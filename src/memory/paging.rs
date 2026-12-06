//! Page-table management for a dedicated higher-half window.
//!
//! The boot trampoline identity-maps the first 4 GiB with 2 MiB pages and the
//! kernel extends that window to 64 GiB.  This module also adds on-demand
//! 4 KiB mappings under `0xFFFF_8000_0000_0000`, which uses PML4 slot 256 and
//! does not disturb the identity map.

use core::arch::asm;

use crate::arch::cpu;
use crate::memory::frames;

pub const PAGE_SIZE: u64 = 4096;
pub const HIGHER_HALF: u64 = 0xFFFF_8000_0000_0000;
const ADDRESS_MASK: u64 = 0x000F_FFFF_FFFF_F000;
const HUGE_PAGE_MASK: u64 = 0x000F_FFFF_FFE0_0000;

const PRESENT: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const HUGE: u64 = 1 << 7;

pub type MapResult = Result<(), &'static str>;

#[repr(C, align(4096))]
struct PageTable {
    entries: [u64; 512],
}

#[derive(Clone, Copy)]
#[repr(align(4096))]
struct HighPageDirectory {
    entries: [u64; 512],
}

// PML4[0] starts with four 1 GiB entries from the boot trampoline.  The next
// 60 directories cover 4..64 GiB, so the frame allocator can hand out frames
// anywhere in a 64 GiB identity-mapped window.
static HIGH_DIRECTORIES: crate::sync::SyncUnsafeCell<[HighPageDirectory; 60]> =
    crate::sync::SyncUnsafeCell::new([HighPageDirectory { entries: [0; 512] }; 60]);

pub fn extend_identity() {
    unsafe {
        let cr3 = cpu::read_cr3() & ADDRESS_MASK;
        let pml4 = cr3 as *mut PageTable;
        let pml4e = (*pml4).entries[0];
        let Some(pdpt) = table_if_present(pml4e) else {
            return;
        };
        let directories = HIGH_DIRECTORIES.get();
        for index in 0..60 {
            let directory = &mut (*directories)[index];
            let base = 4 * 0x4000_0000u64 + index as u64 * 0x4000_0000u64;
            for entry in 0..512 {
                directory.entries[entry] = (base + entry as u64 * 0x20_0000) | PRESENT | WRITABLE;
            }
            (*pdpt).entries[4 + index] =
                (directory as *mut HighPageDirectory as u64) | PRESENT | WRITABLE;
        }
        asm!("mov cr3, {}", in(reg) cr3, options(nostack, preserves_flags));
    }
}

fn pml4_index(address: u64) -> usize {
    ((address >> 39) & 0x1FF) as usize
}

fn pdpt_index(address: u64) -> usize {
    ((address >> 30) & 0x1FF) as usize
}

fn pd_index(address: u64) -> usize {
    ((address >> 21) & 0x1FF) as usize
}

fn pt_index(address: u64) -> usize {
    ((address >> 12) & 0x1FF) as usize
}

unsafe fn zero_frame(frame: u64) {
    core::ptr::write_bytes(frame as *mut u8, 0, PAGE_SIZE as usize);
}

unsafe fn next_table(
    table: *mut PageTable,
    index: usize,
    user: bool,
) -> Result<*mut PageTable, &'static str> {
    let entry = &mut (*table).entries[index];
    if *entry & PRESENT == 0 {
        let frame = frames::alloc_frame().ok_or("out of physical frames")?;
        zero_frame(frame);
        *entry = frame | PRESENT | WRITABLE | if user { USER } else { 0 };
        return Ok(frame as *mut PageTable);
    }
    if *entry & HUGE != 0 {
        return Err("cannot descend through a huge page");
    }
    if user {
        *entry |= USER;
    }
    Ok((*entry & ADDRESS_MASK) as *mut PageTable)
}

unsafe fn table_if_present(entry: u64) -> Option<*mut PageTable> {
    if entry & PRESENT == 0 || entry & HUGE != 0 {
        None
    } else {
        Some((entry & ADDRESS_MASK) as *mut PageTable)
    }
}

/// PML4 entries owned by a user address space rather than shared with the
/// kernel: code/stack, framebuffer, anonymous heap, and the per-thread stack
/// window.
fn user_pml4_index(index: usize) -> bool {
    index == pml4_index(HIGHER_HALF)
        || index == pml4_index(0xFFFF_9000_0000_0000)
        || index == pml4_index(0xFFFF_A000_0000_0000)
        || index == pml4_index(0xFFFF_B000_0000_0000)
}

/// Create a process PML4 that shares every kernel mapping except the
/// user-owned windows.
pub fn create_address_space() -> Option<u64> {
    let root = frames::alloc_frame()?;
    unsafe {
        zero_frame(root);
        let kernel = cpu::read_cr3() & ADDRESS_MASK;
        let source = kernel as *const PageTable;
        let target = root as *mut PageTable;
        for index in 0..512 {
            if user_pml4_index(index) {
                continue;
            }
            let entry = (*source).entries[index];
            if entry & PRESENT != 0 {
                (*target).entries[index] = entry;
            }
        }
    }
    Some(root)
}

fn map_page_flags_in(root: u64, virt: u64, phys: u64, writable: bool, user: bool) -> MapResult {
    if !virt.is_multiple_of(PAGE_SIZE) || !phys.is_multiple_of(PAGE_SIZE) {
        return Err("address is not page aligned");
    }
    if virt < HIGHER_HALF || (virt >> 48) != 0xFFFF {
        return Err("virtual address is outside the higher-half window");
    }
    if root & (PAGE_SIZE - 1) != 0 {
        return Err("page-table root is not aligned");
    }

    unsafe {
        let pml4 = (root & ADDRESS_MASK) as *mut PageTable;
        let pdpt = next_table(pml4, pml4_index(virt), user)?;
        let pd = next_table(pdpt, pdpt_index(virt), user)?;
        let pt = next_table(pd, pd_index(virt), user)?;

        let entry = &mut (*pt).entries[pt_index(virt)];
        if *entry & PRESENT != 0 {
            return Err("page is already mapped");
        }
        *entry = phys | PRESENT | if writable { WRITABLE } else { 0 } | if user { USER } else { 0 };
        if root == (cpu::read_cr3() & ADDRESS_MASK) {
            asm!("invlpg [{}]", in(reg) virt, options(nostack, preserves_flags));
        }
    }
    Ok(())
}

fn map_page_flags(virt: u64, phys: u64, writable: bool, user: bool) -> MapResult {
    map_page_flags_in(cpu::read_cr3() & ADDRESS_MASK, virt, phys, writable, user)
}

/// Map one 4 KiB page into a specific process PML4.
pub fn map_user_page_in(root: u64, virt: u64, phys: u64, writable: bool) -> MapResult {
    map_page_flags_in(root, virt, phys, writable, true)
}

unsafe fn free_table(table: u64, level: u8) {
    let table = (table & ADDRESS_MASK) as *mut PageTable;
    for entry in &mut (*table).entries {
        if *entry & PRESENT == 0 || *entry & HUGE != 0 {
            continue;
        }
        if level > 1 {
            free_table(*entry, level - 1);
        }
    }
    frames::free_frame(table as u64);
}

/// Free a process PML4 and all process-owned page-table frames.  Data frames
/// and the shared kernel identity map are left alone; the caller owns those.
pub fn destroy_address_space(root: u64) {
    if root & (PAGE_SIZE - 1) != 0 || root == (cpu::read_cr3() & ADDRESS_MASK) {
        return;
    }
    unsafe {
        let pml4 = (root & ADDRESS_MASK) as *mut PageTable;
        for index in 0..512 {
            if !user_pml4_index(index) {
                continue;
            }
            let entry = (*pml4).entries[index];
            if entry & PRESENT == 0 || entry & HUGE != 0 {
                continue;
            }
            free_table(entry, 3);
        }
    }
    frames::free_frame(root & ADDRESS_MASK);
}

/// Map one aligned supervisor-only 4 KiB page in the higher-half window.
pub fn map_page(virt: u64, phys: u64, writable: bool) -> MapResult {
    map_page_flags(virt, phys, writable, false)
}

/// Map one aligned 4 KiB page that ring 3 is allowed to access.
pub fn map_user_page(virt: u64, phys: u64, writable: bool) -> MapResult {
    map_page_flags(virt, phys, writable, true)
}

/// Remove a 4 KiB mapping and return the physical frame, without freeing it.
pub fn unmap_page(virt: u64) -> Option<u64> {
    if !virt.is_multiple_of(PAGE_SIZE) || virt < HIGHER_HALF || (virt >> 48) != 0xFFFF {
        return None;
    }

    unsafe {
        let cr3 = cpu::read_cr3() & ADDRESS_MASK;
        let pml4 = cr3 as *mut PageTable;
        let pml4e = (*pml4).entries[pml4_index(virt)];
        let pdpt = table_if_present(pml4e)?;
        let pdpte = (*pdpt).entries[pdpt_index(virt)];
        let pd = table_if_present(pdpte)?;
        let pde = (*pd).entries[pd_index(virt)];
        if pde & HUGE != 0 {
            return None;
        }
        let pt = table_if_present(pde)?;
        let pte = &mut (*pt).entries[pt_index(virt)];
        if *pte & PRESENT == 0 {
            return None;
        }
        let phys = *pte & ADDRESS_MASK;
        *pte = 0;
        asm!("invlpg [{}]", in(reg) virt, options(nostack, preserves_flags));
        Some(phys)
    }
}

/// Remove one 4 KiB user mapping from a specific process PML4 and return its
/// physical frame.  Page-table frames are left in place.
pub fn unmap_page_in(root: u64, virt: u64) -> Option<u64> {
    if !virt.is_multiple_of(PAGE_SIZE) || virt < HIGHER_HALF || (virt >> 48) != 0xFFFF {
        return None;
    }
    unsafe {
        let pml4 = (root & ADDRESS_MASK) as *mut PageTable;
        let pml4e = (*pml4).entries[pml4_index(virt)];
        let pdpt = table_if_present(pml4e)?;
        let pdpte = (*pdpt).entries[pdpt_index(virt)];
        let pd = table_if_present(pdpte)?;
        let pde = (*pd).entries[pd_index(virt)];
        if pde & HUGE != 0 {
            return None;
        }
        let pt = table_if_present(pde)?;
        let pte = &mut (*pt).entries[pt_index(virt)];
        if *pte & PRESENT == 0 {
            return None;
        }
        let phys = *pte & ADDRESS_MASK;
        *pte = 0;
        if root == (cpu::read_cr3() & ADDRESS_MASK) {
            asm!("invlpg [{}]", in(reg) virt, options(nostack, preserves_flags));
        }
        Some(phys)
    }
}

/// Free all mapped data frames in a user virtual range.  The page tables are
/// freed later by `destroy_address_space`.
pub fn free_user_range(root: u64, start: u64, size: u64) {
    let mut virt = start & !(PAGE_SIZE - 1);
    let end = start.saturating_add(size);
    while virt < end {
        if let Some(frame) = unmap_page_in(root, virt) {
            frames::free_frame(frame);
        }
        virt += PAGE_SIZE;
    }
}

/// Translate a virtual address through the current page tables.
pub fn translate(virt: u64) -> Option<u64> {
    if (virt >> 48) != 0 && (virt >> 48) != 0xFFFF {
        return None;
    }

    unsafe {
        let cr3 = cpu::read_cr3() & ADDRESS_MASK;
        let pml4 = cr3 as *mut PageTable;
        let pml4e = (*pml4).entries[pml4_index(virt)];
        let pdpt = table_if_present(pml4e)?;
        let pdpte = (*pdpt).entries[pdpt_index(virt)];
        let pd = table_if_present(pdpte)?;
        let pde = (*pd).entries[pd_index(virt)];
        if pde & PRESENT == 0 {
            return None;
        }
        if pde & HUGE != 0 {
            return Some((pde & HUGE_PAGE_MASK) | (virt & 0x1F_FFFF));
        }
        let pt = table_if_present(pde)?;
        let pte = (*pt).entries[pt_index(virt)];
        if pte & PRESENT == 0 {
            return None;
        }
        Some((pte & ADDRESS_MASK) | (virt & 0xFFF))
    }
}

/// Exercise the higher-half mapping path with a real frame and a TLB flush.
pub fn self_test() -> bool {
    let frame = match frames::alloc_frame() {
        Some(frame) => frame,
        None => return false,
    };
    unsafe {
        zero_frame(frame);
    }

    let virt = HIGHER_HALF;
    let pattern = 0xD15E_A5E5_1234_5678u64;
    if map_page(virt, frame, true).is_err() {
        frames::free_frame(frame);
        return false;
    }

    unsafe {
        core::ptr::write_volatile(virt as *mut u64, pattern);
        if core::ptr::read_volatile(virt as *const u64) != pattern {
            return false;
        }
    }

    let translated = translate(virt) == Some(frame);
    let unmapped = unmap_page(virt) == Some(frame);
    let gone = translate(virt).is_none();
    let identity = translate(0x10_0000) == Some(0x10_0000);
    frames::free_frame(frame);
    translated && unmapped && gone && identity
}
