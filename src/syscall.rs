//! Minimal ring-3 syscall interface: `int 0x80` with the call number in RAX.

use core::slice;

use crate::arch::idt::InterruptFrame;
use crate::arch::pit;
use crate::console;
use crate::user;

const SYS_WRITE: u64 = 1;
const SYS_EXIT: u64 = 2;
const SYS_TICKS: u64 = 3;

pub fn dispatch(frame: *mut InterruptFrame) {
    let frame = unsafe { &mut *frame };
    frame.rax = match frame.rax {
        SYS_WRITE => sys_write(frame.rdi, frame.rsi as usize),
        SYS_EXIT => user::exit_to_kernel(),
        SYS_TICKS => pit::ticks(),
        _ => u64::MAX,
    };
}

fn sys_write(pointer: u64, length: usize) -> u64 {
    if length > 4096
        || pointer < user::USER_CODE
        || pointer
            .checked_add(length as u64)
            .is_none_or(|end| end > user::USER_CODE + user::USER_SIZE)
    {
        return u64::MAX;
    }

    let bytes = unsafe { slice::from_raw_parts(pointer as *const u8, length) };
    console::write_bytes(bytes);
    length as u64
}
