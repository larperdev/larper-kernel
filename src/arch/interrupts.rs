use core::arch::asm;

#[inline]
pub fn are_enabled() -> bool {
    let flags: u64;
    unsafe {
        asm!("pushfq; pop {}", out(reg) flags, options(nomem, nostack, preserves_flags));
    }
    flags & (1 << 9) != 0
}

#[inline]
pub fn enable() {
    unsafe {
        asm!("sti", options(nomem, nostack, preserves_flags));
    }
}

#[inline]
pub fn disable() -> bool {
    let enabled = are_enabled();
    unsafe {
        asm!("cli", options(nomem, nostack, preserves_flags));
    }
    enabled
}

#[inline]
pub fn halt() {
    unsafe {
        asm!("hlt", options(nomem, nostack, preserves_flags));
    }
}

pub fn halt_forever() -> ! {
    unsafe {
        asm!("cli", options(nomem, nostack, preserves_flags));
    }
    loop {
        unsafe {
            asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
}
