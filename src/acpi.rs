//! ACPI RSDP/RSDT/XSDT discovery and MADT parsing.
//!
//! Tables are accessed through their physical addresses; the kernel identity
//! map covers the low 64 GiB where firmware places them.

use core::ptr;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::multiboot::BootInfo;
use crate::sync::SpinLock;

pub const MAX_CPUS: usize = 64;

#[derive(Clone, Copy)]
pub struct Cpu {
    pub apic_id: u8,
    pub acpi_id: u8,
    pub enabled: bool,
}

impl Cpu {
    const fn empty() -> Self {
        Self {
            apic_id: 0,
            acpi_id: 0,
            enabled: false,
        }
    }
}

#[derive(Clone, Copy)]
pub struct IoApic {
    pub id: u8,
    pub address: u64,
    pub gsi_base: u32,
}

#[derive(Clone, Copy)]
pub struct Info {
    pub local_apic: u64,
    pub cpu_count: usize,
    pub cpus: [Cpu; MAX_CPUS],
    pub ioapic: Option<IoApic>,
    pub rsdp: u64,
}

static INFO: SpinLock<Option<Info>> = SpinLock::new(None);
static INITIALIZED: AtomicBool = AtomicBool::new(false);

unsafe fn read8(address: u64) -> u8 {
    ptr::read_volatile(address as *const u8)
}

unsafe fn read16(address: u64) -> u16 {
    ptr::read_unaligned(address as *const u16)
}

unsafe fn read32(address: u64) -> u32 {
    ptr::read_unaligned(address as *const u32)
}

unsafe fn read64(address: u64) -> u64 {
    ptr::read_unaligned(address as *const u64)
}

fn checksum(address: u64, length: usize) -> bool {
    let mut sum = 0u8;
    for offset in 0..length {
        sum = sum.wrapping_add(unsafe { read8(address + offset as u64) });
    }
    sum == 0
}

fn rsdp_valid(address: u64) -> bool {
    if address == 0 || address >= 0x10_0000_0000 {
        return false;
    }
    let signature = unsafe { read64(address) };
    if signature != u64::from_le_bytes(*b"RSD PTR ") {
        return false;
    }
    if !checksum(address, 20) {
        return false;
    }
    let revision = unsafe { read8(address + 15) };
    if revision >= 2 {
        let length = unsafe { read32(address + 20) } as usize;
        if !(36..=4096).contains(&length) {
            return false;
        }
        let extended = unsafe { read32(address + 24) };
        if extended != 0 && !checksum(address, length) {
            return false;
        }
    }
    true
}

fn scan_for_rsdp(start: u64, end: u64) -> Option<u64> {
    let mut address = start & !0xF;
    while address + 20 <= end {
        if unsafe { read64(address) } == u64::from_le_bytes(*b"RSD PTR ") && rsdp_valid(address) {
            return Some(address);
        }
        address += 16;
    }
    None
}

fn find_rsdp(boot_info: &BootInfo) -> Option<u64> {
    if let Some(address) = boot_info.acpi_rsdp {
        if rsdp_valid(address) {
            return Some(address);
        }
    }
    let ebda = (unsafe { read16(0x40E) } as u64) << 4;
    if (0x400..0x10_0000).contains(&ebda) {
        if let Some(address) = scan_for_rsdp(ebda, (ebda + 1024).min(0x10_0000)) {
            return Some(address);
        }
    }
    scan_for_rsdp(0xE_0000, 0x10_0000)
}

fn table_checksum(address: u64) -> bool {
    let length = unsafe { read32(address + 4) } as usize;
    (36..=1024 * 1024).contains(&length) && checksum(address, length)
}

fn find_madt(rsdp: u64) -> Option<u64> {
    let revision = unsafe { read8(rsdp + 15) };
    let (root, entry_size) = if revision >= 2 {
        let xsdt = unsafe { read64(rsdp + 24) };
        if xsdt != 0 {
            (xsdt, 8usize)
        } else {
            (unsafe { read32(rsdp + 16) } as u64, 4)
        }
    } else {
        (unsafe { read32(rsdp + 16) } as u64, 4)
    };
    if root == 0 || !table_checksum(root) {
        return None;
    }
    let length = unsafe { read32(root + 4) } as usize;
    let mut offset = 36usize;
    while offset + entry_size <= length {
        let entry = unsafe {
            if entry_size == 8 {
                read64(root + offset as u64)
            } else {
                read32(root + offset as u64) as u64
            }
        };
        if entry != 0
            && table_checksum(entry)
            && unsafe { read32(entry) } == u32::from_le_bytes(*b"APIC")
        {
            return Some(entry);
        }
        offset += entry_size;
    }
    None
}

fn parse_madt(madt: u64, rsdp: u64) -> Option<Info> {
    let length = unsafe { read32(madt + 4) } as usize;
    if !(44..=1024 * 1024).contains(&length) {
        return None;
    }
    let mut info = Info {
        local_apic: unsafe { read32(madt + 36) } as u64,
        cpu_count: 0,
        cpus: [Cpu::empty(); MAX_CPUS],
        ioapic: None,
        rsdp,
    };
    if info.local_apic == 0 {
        info.local_apic = 0xFEE0_0000;
    }
    let mut offset = 44usize;
    while offset + 2 <= length {
        let kind = unsafe { read8(madt + offset as u64) };
        let entry_length = unsafe { read8(madt + offset as u64 + 1) } as usize;
        if entry_length < 2 || offset + entry_length > length {
            break;
        }
        match kind {
            0 if entry_length >= 8 => {
                let flags = unsafe { read32(madt + offset as u64 + 4) };
                if flags & 1 != 0 && info.cpu_count < MAX_CPUS {
                    info.cpus[info.cpu_count] = Cpu {
                        acpi_id: unsafe { read8(madt + offset as u64 + 2) },
                        apic_id: unsafe { read8(madt + offset as u64 + 3) },
                        enabled: true,
                    };
                    info.cpu_count += 1;
                }
            }
            1 if entry_length >= 12 => {
                let ioapic = IoApic {
                    id: unsafe { read8(madt + offset as u64 + 2) },
                    address: unsafe { read32(madt + offset as u64 + 4) } as u64,
                    gsi_base: unsafe { read32(madt + offset as u64 + 8) },
                };
                if info.ioapic.is_none() {
                    info.ioapic = Some(ioapic);
                }
            }
            5 if entry_length >= 12 => {
                info.local_apic = unsafe { read64(madt + offset as u64 + 4) };
            }
            9 if entry_length >= 16 => {
                let flags = unsafe { read32(madt + offset as u64 + 8) };
                let apic_id = unsafe { read32(madt + offset as u64 + 4) };
                if flags & 1 != 0 && apic_id < 256 && info.cpu_count < MAX_CPUS {
                    info.cpus[info.cpu_count] = Cpu {
                        acpi_id: (unsafe { read32(madt + offset as u64 + 12) } & 0xFF) as u8,
                        apic_id: apic_id as u8,
                        enabled: true,
                    };
                    info.cpu_count += 1;
                }
            }
            _ => {}
        }
        offset += entry_length;
    }
    Some(info)
}

pub fn init(boot_info: &BootInfo) -> Option<Info> {
    if INITIALIZED.load(Ordering::Acquire) {
        return *INFO.lock();
    }
    let rsdp = find_rsdp(boot_info)?;
    let madt = find_madt(rsdp)?;
    let info = parse_madt(madt, rsdp)?;
    *INFO.lock() = Some(info);
    INITIALIZED.store(true, Ordering::Release);
    Some(info)
}

pub fn info() -> Option<Info> {
    *INFO.lock()
}
