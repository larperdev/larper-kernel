//! ELF loader and launcher for the ring-3 graphical desktop.

use core::ptr;

use crate::memory::{frames, paging};
use crate::println;
use crate::user;

const USER_ELF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/desktop.elf"));
const USER_BASE: u64 = paging::HIGHER_HALF;
const USER_LIMIT: u64 = USER_BASE + user::USER_SIZE;
const STACK_BASE: u64 = USER_BASE + 0x0020_0000;
const STACK_PAGES: usize = 8;
const MAX_PAGES: usize = 512;

struct Loaded {
    entry: u64,
    mappings: [(u64, u64); MAX_PAGES],
    count: usize,
    stack_top: u64,
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let slice = bytes.get(offset..offset + 8)?;
    let mut value = [0u8; 8];
    value.copy_from_slice(slice);
    Some(u64::from_le_bytes(value))
}

fn cleanup(loaded: &Loaded) {
    for &(virt, frame) in loaded.mappings.iter().take(loaded.count) {
        let _ = paging::unmap_page(virt);
        frames::free_frame(frame);
    }
}

fn add_mapping(loaded: &mut Loaded, virt: u64, frame: u64) -> bool {
    if loaded.count >= MAX_PAGES {
        return false;
    }
    loaded.mappings[loaded.count] = (virt, frame);
    loaded.count += 1;
    true
}

fn load() -> Option<Loaded> {
    if USER_ELF.len() < 64 || USER_ELF.get(0..4)? != b"\x7FELF" || USER_ELF[4] != 2 {
        return None;
    }
    let entry = read_u64(USER_ELF, 24)?;
    let phoff = read_u64(USER_ELF, 32)? as usize;
    let phentsize = read_u16(USER_ELF, 54)? as usize;
    let phnum = read_u16(USER_ELF, 56)? as usize;
    let mut loaded = Loaded {
        entry,
        mappings: [(0, 0); MAX_PAGES],
        count: 0,
        stack_top: STACK_BASE + (STACK_PAGES * paging::PAGE_SIZE as usize) as u64,
    };

    for index in 0..phnum {
        let offset = phoff.checked_add(index.checked_mul(phentsize)?)?;
        if read_u32(USER_ELF, offset)? != 1 {
            continue;
        }
        let file_offset = read_u64(USER_ELF, offset + 8)? as usize;
        let vaddr = read_u64(USER_ELF, offset + 16)?;
        let file_size = read_u64(USER_ELF, offset + 32)? as usize;
        let memory_size = read_u64(USER_ELF, offset + 40)? as usize;
        if memory_size == 0 {
            continue;
        }
        if vaddr < USER_BASE
            || vaddr
                .checked_add(memory_size as u64)
                .is_none_or(|end| end > USER_LIMIT)
        {
            cleanup(&loaded);
            return None;
        }
        let pages = memory_size.div_ceil(paging::PAGE_SIZE as usize);
        for page in 0..pages {
            let page_vaddr = (vaddr & !(paging::PAGE_SIZE - 1)) + page as u64 * paging::PAGE_SIZE;
            let frame = match frames::alloc_frame() {
                Some(frame) => frame,
                None => {
                    cleanup(&loaded);
                    return None;
                }
            };
            unsafe {
                ptr::write_bytes(frame as *mut u8, 0, paging::PAGE_SIZE as usize);
            }
            let copy_start = vaddr.max(page_vaddr);
            let copy_end = (vaddr + file_size as u64)
                .min(page_vaddr + paging::PAGE_SIZE)
                .min(vaddr + memory_size as u64);
            if copy_end > copy_start {
                let source = file_offset + (copy_start - vaddr) as usize;
                let destination = frame + (copy_start - page_vaddr);
                let length = (copy_end - copy_start) as usize;
                if source + length > USER_ELF.len() {
                    cleanup(&loaded);
                    frames::free_frame(frame);
                    return None;
                }
                unsafe {
                    ptr::copy_nonoverlapping(
                        USER_ELF.as_ptr().add(source),
                        destination as *mut u8,
                        length,
                    );
                }
            }
            if paging::map_user_page(page_vaddr, frame, true).is_err() {
                cleanup(&loaded);
                frames::free_frame(frame);
                return None;
            }
            if !add_mapping(&mut loaded, page_vaddr, frame) {
                cleanup(&loaded);
                return None;
            }
        }
    }

    for page in 0..STACK_PAGES {
        let frame = match frames::alloc_frame() {
            Some(frame) => frame,
            None => {
                cleanup(&loaded);
                return None;
            }
        };
        unsafe {
            ptr::write_bytes(frame as *mut u8, 0, paging::PAGE_SIZE as usize);
        }
        let virt = STACK_BASE + page as u64 * paging::PAGE_SIZE;
        if paging::map_user_page(virt, frame, true).is_err() {
            cleanup(&loaded);
            frames::free_frame(frame);
            return None;
        }
        if !add_mapping(&mut loaded, virt, frame) {
            cleanup(&loaded);
            return None;
        }
    }
    Some(loaded)
}

pub fn run() -> bool {
    let Some(loaded) = load() else {
        println!("desktop: failed to load user ELF");
        return false;
    };
    println!("desktop: entering ring 3");
    if crate::sched::spawn_user(b"desktop", loaded.entry, loaded.stack_top).is_none() {
        println!("desktop: no free scheduler slot for the user task");
        cleanup(&loaded);
        return false;
    }
    let status = crate::sched::wait_for_user_exit();
    println!("desktop: returned to ring 0 (status {})", status);
    cleanup(&loaded);
    true
}
