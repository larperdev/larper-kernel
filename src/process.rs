//! ELF loader for per-process user address spaces.
//!
//! User images are linked at `user::USER_CODE` in the higher-half window.  Each
//! process gets its own PML4 containing only the kernel identity-map entry, so
//! every process can use the same virtual addresses without sharing pages.

use core::ptr;

use crate::memory::{frames, paging};
use crate::user;

const USER_BASE: u64 = user::USER_CODE;
const USER_LIMIT: u64 = USER_BASE + user::USER_SIZE;
const STACK_BASE: u64 = USER_BASE + 0x0020_0000;
const STACK_PAGES: usize = 8;
const MAX_PAGES: usize = 512;

pub struct Image {
    pub root: u64,
    pub entry: u64,
    pub stack_top: u64,
    mappings: [(u64, u64); MAX_PAGES],
    count: usize,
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

fn add_mapping(image: &mut Image, virt: u64, frame: u64) -> bool {
    if image.count >= MAX_PAGES {
        return false;
    }
    image.mappings[image.count] = (virt, frame);
    image.count += 1;
    true
}

fn cleanup(image: &Image) {
    for &(_virt, frame) in image.mappings.iter().take(image.count) {
        frames::free_frame(frame);
    }
    paging::free_user_range(image.root, user::USER_HEAP, user::USER_HEAP_SIZE);
    paging::destroy_address_space(image.root);
}

/// Load an ELF64 image into a fresh address space.  Returns `None` if the image
/// is malformed, out of range, or memory runs out.
pub fn load(image: &[u8]) -> Option<Image> {
    if image.len() < 64 || image.get(0..4)? != b"\x7FELF" || image[4] != 2 {
        return None;
    }
    let entry = read_u64(image, 24)?;
    let phoff = read_u64(image, 32)? as usize;
    let phentsize = read_u16(image, 54)? as usize;
    let phnum = read_u16(image, 56)? as usize;
    let root = paging::create_address_space()?;
    let mut loaded = Image {
        root,
        entry,
        stack_top: STACK_BASE + (STACK_PAGES * paging::PAGE_SIZE as usize) as u64,
        mappings: [(0, 0); MAX_PAGES],
        count: 0,
    };

    for index in 0..phnum {
        let offset = phoff.checked_add(index.checked_mul(phentsize)?)?;
        if read_u32(image, offset)? != 1 {
            continue;
        }
        let file_offset = read_u64(image, offset + 8)? as usize;
        let vaddr = read_u64(image, offset + 16)?;
        let file_size = read_u64(image, offset + 32)? as usize;
        let memory_size = read_u64(image, offset + 40)? as usize;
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
                if source + length > image.len() {
                    cleanup(&loaded);
                    frames::free_frame(frame);
                    return None;
                }
                unsafe {
                    ptr::copy_nonoverlapping(
                        image.as_ptr().add(source),
                        destination as *mut u8,
                        length,
                    );
                }
            }
            if paging::map_user_page_in(root, page_vaddr, frame, true).is_err() {
                cleanup(&loaded);
                frames::free_frame(frame);
                return None;
            }
            if !add_mapping(&mut loaded, page_vaddr, frame) {
                frames::free_frame(frame);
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
        if paging::map_user_page_in(root, virt, frame, true).is_err() {
            cleanup(&loaded);
            frames::free_frame(frame);
            return None;
        }
        if !add_mapping(&mut loaded, virt, frame) {
            frames::free_frame(frame);
            cleanup(&loaded);
            return None;
        }
    }
    Some(loaded)
}

/// Free all data frames and page-table frames owned by a process image.  The
/// image must no longer be the current address space.
pub fn destroy(image: &Image) {
    cleanup(image);
}
