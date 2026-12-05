//! xAPIC access, local-APIC enable, and INIT/SIPI AP startup.

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const IA32_APIC_BASE: u32 = 0x1B;
const APIC_ID: usize = 0x20;
#[allow(dead_code)]
const APIC_EOI: usize = 0xB0;
const APIC_TPR: usize = 0x80;
const APIC_SVR: usize = 0xF0;
const APIC_ICR_LOW: usize = 0x300;
const APIC_ICR_HIGH: usize = 0x310;

const ICR_DELIVERY_PENDING: u32 = 1 << 12;
const ICR_INIT_ASSERT: u32 = 0x0000_C500;
const ICR_INIT_DEASSERT: u32 = 0x0000_8500;
const ICR_SIPI: u32 = 0x0000_4600;

static BASE: AtomicU64 = AtomicU64::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);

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

#[allow(dead_code)]
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}
