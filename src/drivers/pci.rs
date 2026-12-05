//! PCI configuration-space enumeration using the legacy 0xCF8/0xCFC pair.

use core::arch::asm;

const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;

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
unsafe fn inl(port: u16) -> u32 {
    let value: u32;
    asm!(
        "in eax, dx",
        in("dx") port,
        out("eax") value,
        options(nomem, nostack, preserves_flags)
    );
    value
}

#[inline]
fn config_address(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
    0x8000_0000
        | ((bus as u32) << 16)
        | ((device as u32) << 11)
        | ((function as u32) << 8)
        | (offset as u32 & 0xFC)
}

pub fn read_config(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
    unsafe {
        outl(
            CONFIG_ADDRESS,
            config_address(bus, device, function, offset),
        );
        inl(CONFIG_DATA)
    }
}

#[derive(Clone, Copy)]
pub struct Device {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor: u16,
    pub device_id: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
}

pub fn for_each<F>(mut callback: F)
where
    F: FnMut(Device),
{
    for bus in 0..=255u8 {
        for device in 0..32u8 {
            let function_zero = read_config(bus, device, 0, 0);
            if function_zero & 0xFFFF == 0xFFFF {
                continue;
            }
            let header_type = ((read_config(bus, device, 0, 0x0C) >> 16) & 0xFF) as u8;
            let functions = if header_type & 0x80 != 0 { 8 } else { 1 };

            for function in 0..functions {
                let id = read_config(bus, device, function, 0);
                let vendor = (id & 0xFFFF) as u16;
                if vendor == 0xFFFF {
                    continue;
                }
                let class_word = read_config(bus, device, function, 0x08);
                callback(Device {
                    bus,
                    device,
                    function,
                    vendor,
                    device_id: (id >> 16) as u16,
                    class: (class_word >> 24) as u8,
                    subclass: (class_word >> 16) as u8,
                    prog_if: (class_word >> 8) as u8,
                });
            }
        }
    }
}

/// Read a memory-mapped BAR.  Returns the physical base and whether it is
/// 64-bit.  I/O BARs return None.
pub fn memory_bar(device: &Device, index: u8) -> Option<(u64, bool)> {
    let offset = 0x10 + index * 4;
    let low = read_config(device.bus, device.device, device.function, offset);
    if low & 1 != 0 {
        return None;
    }
    let is_64 = low & 4 != 0;
    let mut address = (low & 0xFFFF_FFF0) as u64;
    if is_64 {
        let high = read_config(device.bus, device.device, device.function, offset + 4);
        address |= (high as u64) << 32;
    }
    if address == 0 {
        None
    } else {
        Some((address, is_64))
    }
}

pub fn class_name(class: u8, subclass: u8) -> &'static str {
    match class {
        0x00 => "unclassified",
        0x01 => match subclass {
            0x01 => "IDE controller",
            0x06 => "SATA controller",
            0x08 => "NVMe controller",
            _ => "storage controller",
        },
        0x02 => "network controller",
        0x03 => "display controller",
        0x04 => "multimedia controller",
        0x05 => "memory controller",
        0x06 => "bridge",
        0x07 => "communication controller",
        0x08 => "system peripheral",
        0x09 => "input controller",
        0x0A => "docking station",
        0x0B => "processor",
        0x0C => "serial bus controller",
        0x0D => "wireless controller",
        0x0E => "intelligent I/O controller",
        0x0F => "satellite controller",
        0x10 => "encryption controller",
        0x11 => "signal processing controller",
        _ => "unknown",
    }
}

pub fn has_legacy_ide() -> bool {
    let mut found = false;
    for_each(|device| {
        if device.class == 0x01 && device.subclass == 0x01 {
            found = true;
        }
    });
    found
}

pub fn count() -> usize {
    let mut count = 0usize;
    for_each(|device| {
        if device.vendor != 0 && device.vendor != 0xFFFF {
            count += 1;
        }
    });
    count
}

pub fn self_test() -> bool {
    count() > 0
}
