use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

pub const FREQUENCY_HZ: u64 = 100;
const PIT_BASE_FREQUENCY: u32 = 1_193_182;

static TICKS: AtomicU64 = AtomicU64::new(0);

#[inline]
unsafe fn outb(port: u16, value: u8) {
    asm!(
        "out dx, al",
        in("dx") port,
        in("al") value,
        options(nomem, nostack, preserves_flags)
    );
}

pub fn init() {
    let divisor = PIT_BASE_FREQUENCY / FREQUENCY_HZ as u32;
    unsafe {
        outb(0x43, 0x36); // channel 0, lobyte/hibyte, mode 3, binary
        outb(0x40, divisor as u8);
        outb(0x40, (divisor >> 8) as u8);
    }
}

static LAST_TICK_MS: AtomicU64 = AtomicU64::new(0);

pub fn on_interrupt() {
    TICKS.fetch_add(1, Ordering::Relaxed);
    LAST_TICK_MS.store(crate::arch::cpu::tsc_ms(), Ordering::Release);
}

pub fn last_tick_ms() -> u64 {
    LAST_TICK_MS.load(Ordering::Acquire)
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

pub fn uptime_ms() -> u64 {
    ticks() * 1000 / FREQUENCY_HZ
}

/// Wait until at least `count` timer interrupts have happened.
/// Returns false if the timer appears stuck.
pub fn wait_ticks(count: u64) -> bool {
    let start = ticks();
    let mut spins = 0u64;
    while ticks().wrapping_sub(start) < count {
        crate::arch::interrupts::halt();
        spins += 1;
        if spins > 100_000_000 {
            return false;
        }
    }
    true
}
