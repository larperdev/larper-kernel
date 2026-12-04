//! Minimal ring-3 syscall interface: `int 0x80` with the call number in RAX.

use core::slice;

use crate::arch::idt::InterruptFrame;
use crate::arch::pit;
use crate::console;
use crate::ramfs;
use crate::user;

const SYS_WRITE: u64 = 1;
const SYS_EXIT: u64 = 2;
const SYS_TICKS: u64 = 3;
const SYS_READ_FILE: u64 = 4;

pub fn dispatch(frame: *mut InterruptFrame) {
    let frame = unsafe { &mut *frame };
    frame.rax = match frame.rax {
        SYS_WRITE => sys_write(frame.rdi, frame.rsi as usize),
        SYS_EXIT => user::exit_to_kernel(),
        SYS_TICKS => pit::ticks(),
        SYS_READ_FILE => {
            sys_read_file(frame.rdi, frame.rsi as usize, frame.rdx, frame.rcx as usize)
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
