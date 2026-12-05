//! Minimal ring-3 syscall interface: `int 0x80` with the call number in RAX.

use core::slice;

use crate::arch::idt::InterruptFrame;
use crate::arch::{mouse, pit};
use crate::console;
use crate::memory::paging;
use crate::ramfs;
use crate::user;

const SYS_WRITE: u64 = 1;
const SYS_EXIT: u64 = 2;
const SYS_TICKS: u64 = 3;
const SYS_READ_FILE: u64 = 4;
const SYS_FB_INFO: u64 = 5;
const SYS_KEY: u64 = 6;
const SYS_MOUSE: u64 = 7;
const SYS_YIELD: u64 = 8;
const SYS_MMAP: u64 = 10;
const FB_USER_BASE: u64 = 0xFFFF_9000_0000_0000;

#[repr(C)]
struct UserFbInfo {
    base: u64,
    width: u32,
    height: u32,
    pitch: u32,
    bpp: u32,
}

#[repr(C)]
struct UserMouseInfo {
    dx: i32,
    dy: i32,
    buttons: u32,
    press_dx: i32,
    press_dy: i32,
    pressed: u32,
}

pub fn dispatch(frame: *mut InterruptFrame) {
    let frame = unsafe { &mut *frame };
    frame.rax = match frame.rax {
        SYS_WRITE => sys_write(frame.rdi, frame.rsi as usize),
        SYS_EXIT => {
            if crate::sched::current_is_user() {
                crate::sched::exit_current_user(frame.rdi)
            } else {
                user::exit_to_kernel()
            }
        }
        SYS_TICKS => pit::ticks(),
        SYS_READ_FILE => {
            sys_read_file(frame.rdi, frame.rsi as usize, frame.rdx, frame.rcx as usize)
        }
        SYS_FB_INFO => sys_fb_info(frame.rdi),
        SYS_KEY => crate::input::read_byte()
            .map(|byte| byte as u64)
            .unwrap_or(u64::MAX),
        SYS_MOUSE => sys_mouse(frame.rdi),
        SYS_MMAP => crate::sched::mmap(frame.rdi),
        SYS_YIELD => {
            let switched = if crate::sched::started() {
                crate::sched::yield_now()
            } else {
                false
            };
            if !switched {
                unsafe {
                    core::arch::asm!("sti; hlt; cli", options(nomem, nostack, preserves_flags));
                }
            }
            0
        }
        _ => u64::MAX,
    };
}

fn user_range(pointer: u64, length: usize) -> Option<&'static [u8]> {
    if length > 4096
        || pointer < user::USER_CODE
        || pointer
            .checked_add(length as u64)
            .is_none_or(|end| end > user::USER_CODE + user::USER_SIZE)
    {
        return None;
    }
    Some(unsafe { slice::from_raw_parts(pointer as *const u8, length) })
}

fn sys_fb_info(info_pointer: u64) -> u64 {
    let Some((physical, pitch, width, height, bpp)) =
        console::with_framebuffer(|fb| fb.physical_info()).flatten()
    else {
        return u64::MAX;
    };
    if !matches!(bpp, 16 | 24 | 32)
        || info_pointer < user::USER_CODE
        || info_pointer
            .checked_add(core::mem::size_of::<UserFbInfo>() as u64)
            .is_none_or(|end| end > user::USER_CODE + user::USER_SIZE)
    {
        return u64::MAX;
    }
    let byte_size = pitch as u64 * height as u64;
    let pages = byte_size.div_ceil(paging::PAGE_SIZE);
    let page_base = physical & !(paging::PAGE_SIZE - 1);
    for page in 0..pages {
        let virt = FB_USER_BASE + page * paging::PAGE_SIZE;
        let _ = paging::unmap_page(virt);
        if paging::map_user_page(virt, page_base + page * paging::PAGE_SIZE, true).is_err() {
            return u64::MAX;
        }
    }
    let info = UserFbInfo {
        base: FB_USER_BASE + (physical & (paging::PAGE_SIZE - 1)),
        width,
        height,
        pitch,
        bpp: bpp as u32,
    };
    unsafe {
        (info_pointer as *mut UserFbInfo).write_volatile(info);
    }
    0
}

fn sys_mouse(pointer: u64) -> u64 {
    if pointer < user::USER_CODE
        || pointer
            .checked_add(core::mem::size_of::<UserMouseInfo>() as u64)
            .is_none_or(|end| end > user::USER_CODE + user::USER_SIZE)
    {
        return u64::MAX;
    }
    let (dx, dy) = mouse::take_delta();
    let (press_dx, press_dy, pressed) = mouse::take_press();
    let info = UserMouseInfo {
        dx,
        dy,
        buttons: mouse::buttons() as u32,
        press_dx,
        press_dy,
        pressed: pressed as u32,
    };
    unsafe {
        (pointer as *mut UserMouseInfo).write_volatile(info);
    }
    0
}

fn sys_write(pointer: u64, length: usize) -> u64 {
    let Some(bytes) = user_range(pointer, length) else {
        return u64::MAX;
    };
    console::write_bytes(bytes);
    length as u64
}

fn sys_read_file(path_pointer: u64, path_length: usize, buffer: u64, capacity: usize) -> u64 {
    if path_length == 0 || path_length > 128 || capacity == 0 || capacity > 4096 {
        return u64::MAX;
    }
    let Some(path_bytes) = user_range(path_pointer, path_length) else {
        return u64::MAX;
    };
    let Ok(path) = core::str::from_utf8(path_bytes) else {
        return u64::MAX;
    };
    if buffer < user::USER_CODE
        || buffer
            .checked_add(capacity as u64)
            .is_none_or(|end| end > user::USER_CODE + user::USER_SIZE)
    {
        return u64::MAX;
    }
    let destination = unsafe { slice::from_raw_parts_mut(buffer as *mut u8, capacity) };
    match ramfs::read(path, destination) {
        Some(length) => length as u64,
        None => u64::MAX,
    }
}
