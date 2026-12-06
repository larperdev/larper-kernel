//! xAPIC access, local-APIC enable, and INIT/SIPI AP startup.

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

const IA32_APIC_BASE: u32 = 0x1B;
const APIC_ID: usize = 0x20;
#[allow(dead_code)]
const APIC_EOI: usize = 0xB0;
const APIC_TPR: usize = 0x80;
const APIC_SVR: usize = 0xF0;
const APIC_ICR_LOW: usize = 0x300;
const APIC_ICR_HIGH: usize = 0x310;
const APIC_LVT_TIMER: usize = 0x320;
const APIC_TIMER_INITIAL: usize = 0x380;
const APIC_TIMER_CURRENT: usize = 0x390;
const APIC_TIMER_DIVIDE: usize = 0x3E0;
const TIMER_VECTOR: u32 = 0x40;
const TIMER_PERIODIC: u32 = 1 << 17;
const TIMER_MASKED: u32 = 1 << 16;

const ICR_DELIVERY_PENDING: u32 = 1 << 12;
const ICR_INIT_ASSERT: u32 = 0x0000_C500;
const ICR_INIT_DEASSERT: u32 = 0x0000_8500;
const ICR_SIPI: u32 = 0x0000_4600;
pub const RESCHEDULE_VECTOR: u8 = 0x41;

static BASE: AtomicU64 = AtomicU64::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);
static TIMER_PERIOD: AtomicU32 = AtomicU32::new(0);

#[inline]
unsafe fn read32(address: usize) -> u32 {
    core::ptr::read_volatile(address as *const u32)
}

#[inline]
unsafe fn write32(address: usize, value: u32) {
    core::ptr::write_volatile(address as *mut u32, value);
}

unsafe fn rdmsr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    asm!(
        "rdmsr",
        in("ecx") msr,
        out("eax") low,
        out("edx") high,
        options(nomem, nostack, preserves_flags)
    );
    ((high as u64) << 32) | low as u64
}

unsafe fn wrmsr(msr: u32, value: u64) {
    asm!(
        "wrmsr",
        in("ecx") msr,
        in("eax") value as u32,
        in("edx") (value >> 32) as u32,
        options(nomem, nostack, preserves_flags)
    );
}

pub fn base() -> Option<usize> {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        None
    } else {
        Some(base as usize)
    }
}

/// Enable the local APIC on the current CPU and select a flat resume vector.
pub fn enable_local() {
    let base = match base() {
        Some(base) => base,
        None => return,
    };
    unsafe {
        write32(base + APIC_TPR, 0);
        write32(base + APIC_SVR, 0x12F);
    }
    ENABLED.store(true, Ordering::Release);
}

pub fn init() -> Option<u8> {
    unsafe {
        let mut value = rdmsr(IA32_APIC_BASE);
        let mut base = (value & 0x000F_FFFF_F000) as usize;
        if base == 0 {
            base = 0xFEE0_0000;
        }
        // Force xAPIC mode, enable the local APIC, and keep the existing base.
        value &= !(1 << 10);
        value = (value & !0x000F_FFFF_F000) | (base as u64 & 0x000F_FFFF_F000) | (1 << 11);
        wrmsr(IA32_APIC_BASE, value);
        BASE.store(base as u64, Ordering::Release);
        enable_local();
        Some(id())
    }
}

pub fn id() -> u8 {
    let base = base().unwrap_or(0xFEE0_0000);
    unsafe { (read32(base + APIC_ID) >> 24) as u8 }
}

#[allow(dead_code)] // used by the APIC timer/scheduler path next
pub fn eoi() {
    if let Some(base) = base() {
        unsafe {
            write32(base + APIC_EOI, 0);
        }
    }
}

fn wait_delivery(base: usize) {
    for _ in 0..2_000_000 {
        if unsafe { read32(base + APIC_ICR_LOW) } & ICR_DELIVERY_PENDING == 0 {
            return;
        }
        core::hint::spin_loop();
    }
}

fn send(base: usize, destination: u8, low: u32) {
    unsafe {
        write32(base + APIC_ICR_HIGH, (destination as u32) << 24);
        write32(base + APIC_ICR_LOW, low);
    }
    wait_delivery(base);
}

/// Assert and de-assert the level-triggered INIT IPI.
pub fn send_init(destination: u8) {
    if let Some(base) = base() {
        send(base, destination, ICR_INIT_ASSERT);
        send(base, destination, ICR_INIT_DEASSERT);
    }
}

pub fn send_sipi(destination: u8, vector: u8) {
    if let Some(base) = base() {
        send(base, destination, ICR_SIPI | vector as u32);
    }
}

/// Fixed-delivery IPI used to wake a parked AP task immediately.
pub fn send_reschedule(destination: u8) {
    if let Some(base) = base() {
        send(base, destination, RESCHEDULE_VECTOR as u32);
    }
}

#[allow(dead_code)]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

/// Calibrate the LAPIC timer against the PIT and remember a 10 ms period.
/// The PIT must be delivering interrupts and the LAPIC must be enabled.
pub fn calibrate_timer() -> bool {
    let Some(base) = base() else {
        return false;
    };
    unsafe {
        write32(base + APIC_TIMER_DIVIDE, 0x3); // divide by 16
        write32(base + APIC_LVT_TIMER, TIMER_MASKED | TIMER_VECTOR);
        write32(base + APIC_TIMER_INITIAL, 0xFFFF_FFFF);
    }
    let start = crate::arch::pit::ticks();
    crate::arch::pit::wait_ticks(5);
    if crate::arch::pit::ticks().wrapping_sub(start) < 5 {
        return false;
    }
    let current = unsafe { read32(base + APIC_TIMER_CURRENT) };
    unsafe {
        write32(base + APIC_TIMER_INITIAL, 0);
    }
    let elapsed = 0xFFFF_FFFFu32.wrapping_sub(current);
    if elapsed < 10_000 {
        return false;
    }
    let period = elapsed / 5;
    TIMER_PERIOD.store(period, Ordering::Release);
    true
}

/// Start a 10 ms periodic LAPIC timer on the current CPU.
pub fn start_periodic_timer() -> bool {
    let Some(base) = base() else {
        return false;
    };
    let period = TIMER_PERIOD.load(Ordering::Acquire);
    if period == 0 {
        return false;
    }
    unsafe {
        write32(base + APIC_TIMER_DIVIDE, 0x3);
        write32(base + APIC_LVT_TIMER, TIMER_PERIODIC | TIMER_VECTOR);
        write32(base + APIC_TIMER_INITIAL, period);
    }
    true
}

pub fn timer_vector() -> u8 {
    TIMER_VECTOR as u8
}
