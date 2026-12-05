#![no_std]
#![no_main]

use core::arch::asm;

const SYS_EXIT: u64 = 2;
const SYS_TICKS: u64 = 3;

#[inline]
unsafe fn syscall(number: u64, a: u64, b: u64, c: u64) -> u64 {
    let mut result = number;
    asm!(
        "int $0x80",
        inlateout("rax") result,
        in("rdi") a,
        in("rsi") b,
        in("rdx") c,
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
    result
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let start = unsafe { syscall(SYS_TICKS, 0, 0, 0) };
    loop {
        let now = unsafe { syscall(SYS_TICKS, 0, 0, 0) };
        if now.wrapping_sub(start) >= 1500 {
            unsafe {
                syscall(SYS_EXIT, 7, 0, 0);
            }
        }
        for _ in 0..4000 {
            core::hint::spin_loop();
        }
    }
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    unsafe {
        syscall(SYS_EXIT, 1, 0, 0);
    }
    loop {
        core::hint::spin_loop();
    }
}
