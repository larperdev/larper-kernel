use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::println;

static TSC_PER_MS: AtomicU64 = AtomicU64::new(0);

/// Read the time-stamp counter.  This source keeps advancing with interrupts
/// disabled, unlike the PIT tick counter.
#[inline]
pub fn rdtsc() -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        asm!("rdtsc", out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags));
    }
    ((high as u64) << 32) | low as u64
}

/// Calibrate the TSC against the 100 Hz PIT.  Must run with interrupts enabled.
pub fn calibrate_tsc() -> bool {
    let start_tsc = rdtsc();
    let start_ticks = crate::arch::pit::ticks();
    if !crate::arch::pit::wait_ticks(10) {
        return false;
    }
    let elapsed_ticks = crate::arch::pit::ticks().wrapping_sub(start_ticks);
    let elapsed_tsc = rdtsc().wrapping_sub(start_tsc);
    if elapsed_ticks == 0 || elapsed_tsc < 10_000 {
        return false;
    }
    let per_ms = elapsed_tsc / (elapsed_ticks * 10);
    if per_ms == 0 {
        return false;
    }
    TSC_PER_MS.store(per_ms, Ordering::Release);
    true
}

/// Milliseconds from a source that works with interrupts masked.  Falls back
/// to the PIT if calibration was unavailable.
#[inline]
pub fn tsc_ms() -> u64 {
    match core::num::NonZeroU64::new(TSC_PER_MS.load(Ordering::Acquire)) {
        Some(per_ms) => rdtsc() / per_ms.get(),
        None => crate::arch::pit::uptime_ms(),
    }
}

#[inline]
unsafe fn outb(port: u16, value: u8) {
    asm!(
        "out dx, al",
        in("dx") port,
        in("al") value,
        options(nomem, nostack, preserves_flags)
    );
}

#[inline]
unsafe fn outw(port: u16, value: u16) {
    asm!(
        "out dx, ax",
        in("dx") port,
        in("ax") value,
        options(nomem, nostack, preserves_flags)
    );
}

#[inline]
unsafe fn outl(port: u16, value: u32) {
    asm!(
        "out dx, eax",
        in("dx") port,
        in("eax") value,
        options(nomem, nostack, preserves_flags)
    );
}

#[inline]
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    asm!(
        "in al, dx",
        in("dx") port,
        out("al") value,
        options(nomem, nostack, preserves_flags)
    );
    value
}

#[derive(Clone, Copy)]
struct CpuidResult {
    eax: u32,
    ebx: u32,
    ecx: u32,
    edx: u32,
}

fn cpuid(leaf: u32, subleaf: u32) -> CpuidResult {
    let mut eax = leaf;
    let mut ecx = subleaf;
    let mut edx = 0u32;
    let ebx: u64;
    unsafe {
        asm!(
            "xchg {tmp}, rbx",
            "cpuid",
            "xchg {tmp}, rbx",
            tmp = lateout(reg) ebx,
            inout("eax") eax,
            inout("ecx") ecx,
            out("edx") edx,
            options(nomem, nostack)
        );
    }
    CpuidResult {
        eax,
        ebx: ebx as u32,
        ecx,
        edx,
    }
}

pub fn read_cr2() -> u64 {
    let value: u64;
    unsafe {
        asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}

pub fn read_cr3() -> u64 {
    let value: u64;
    unsafe {
        asm!("mov {}, cr3", out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}

#[inline]
pub fn write_cr3(value: u64) {
    unsafe {
        asm!("mov cr3, {}", in(reg) value, options(nostack, preserves_flags));
    }
}

pub fn halt_forever() -> ! {
    loop {
        unsafe {
            asm!("cli; hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

pub fn reboot() -> ! {
    unsafe {
        // Flush the keyboard controller and pulse its reset line.
        for _ in 0..100_000 {
            if inb(0x64) & 0x02 == 0 {
                break;
            }
        }
        outb(0x64, 0xFE);
    }
    halt_forever()
}

pub fn shutdown() -> ! {
    // QEMU's isa-debug-exit device, used by the automated boot test.
    unsafe {
        outl(0xF4, 1);
    }

    // ACPI power-off on QEMU q35 and older i440fx machines.
    unsafe {
        outw(0x604, 0x2000);
        outw(0xB004, 0x2000);
        outw(0x4004, 0x3400);
    }
    halt_forever()
}

pub fn qemu_exit(code: u32) -> ! {
    unsafe {
        outl(0xF4, (code << 1) | 1);
    }
    halt_forever()
}

pub fn vendor() -> [u8; 12] {
    let leaf0 = cpuid(0, 0);
    let mut vendor = [0u8; 12];
    vendor[0..4].copy_from_slice(&leaf0.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&leaf0.edx.to_le_bytes());
    vendor[8..12].copy_from_slice(&leaf0.ecx.to_le_bytes());
    vendor
}

pub fn brand() -> Option<[u8; 48]> {
    let max_extended = cpuid(0x8000_0000, 0).eax;
    if max_extended < 0x8000_0004 {
        return None;
    }
    let mut brand = [0u8; 48];
    for (i, leaf) in (0x8000_0002..=0x8000_0004).enumerate() {
        let result = cpuid(leaf, 0);
        brand[i * 16..i * 16 + 4].copy_from_slice(&result.eax.to_le_bytes());
        brand[i * 16 + 4..i * 16 + 8].copy_from_slice(&result.ebx.to_le_bytes());
        brand[i * 16 + 8..i * 16 + 12].copy_from_slice(&result.ecx.to_le_bytes());
        brand[i * 16 + 12..i * 16 + 16].copy_from_slice(&result.edx.to_le_bytes());
    }
    Some(brand)
}

pub fn print_info() {
    let vendor_bytes = vendor();
    let vendor = core::str::from_utf8(&vendor_bytes).unwrap_or("unknown");

    let leaf1 = cpuid(1, 0);
    let stepping = leaf1.eax & 0xF;
    let mut model = (leaf1.eax >> 4) & 0xF;
    let mut family = (leaf1.eax >> 8) & 0xF;
    if family == 0xF {
        family += (leaf1.eax >> 20) & 0xFF;
    }
    if family == 6 || family == 0xF {
        model += ((leaf1.eax >> 16) & 0xF) << 4;
    }

    println!("CPU vendor: {}", vendor);
    println!(
        "CPU family {} model {} stepping {}",
        family, model, stepping
    );
    println!(
        "Features:{}",
        if leaf1.edx & (1 << 4) != 0 {
            " TSC"
        } else {
            ""
        }
    );
    let _ = leaf1.ecx;

    if let Some(brand) = brand() {
        let end = brand.iter().position(|&b| b == 0).unwrap_or(brand.len());
        let name = core::str::from_utf8(&brand[..end])
            .unwrap_or("unknown")
            .trim();
        println!("CPU brand: {}", name);
    }

    let ext1 = cpuid(0x8000_0001, 0);
    println!(
        "Extended:{}",
        if ext1.edx & (1 << 20) != 0 { " NX" } else { "" }
    );
}

/// Confirm that CPUID leaves we rely on produce plausible data.
pub fn self_test() -> bool {
    let leaf0 = cpuid(0, 0);
    leaf0.eax >= 1 && cpuid(1, 0).eax != 0 && cpuid(0x8000_0000, 0).eax >= 0x8000_0000
}
