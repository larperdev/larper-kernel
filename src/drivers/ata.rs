//! Polled PIO ATA driver for the legacy primary/secondary IDE channels.
//!
//! The kernel only needs sector reads for diagnostics and the shell's
//! `hexdump` command.  No interrupts, DMA, or partition parsing are used.

use core::arch::asm;

const PRIMARY_BASE: u16 = 0x1F0;
const PRIMARY_CONTROL: u16 = 0x3F6;
const SECONDARY_BASE: u16 = 0x170;
const SECONDARY_CONTROL: u16 = 0x376;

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

#[inline]
unsafe fn inw(port: u16) -> u16 {
    let value: u16;
    asm!(
        "in ax, dx",
        in("dx") port,
        out("ax") value,
        options(nomem, nostack, preserves_flags)
    );
    value
}

#[derive(Clone, Copy)]
pub struct DiskInfo {
    pub base: u16,
    pub control: u16,
    pub drive: u8,
    pub sectors: u64,
    pub model: [u8; 40],
}

fn delay_400ns(control: u16) {
    unsafe {
        for _ in 0..4 {
            let _ = inb(control);
        }
    }
}

fn wait_not_busy(base: u16, control: u16) -> bool {
    for _ in 0..2_000_000 {
        let status = unsafe { inb(base + 7) };
        if status & 0x80 == 0 {
            return true;
        }
        delay_400ns(control);
    }
    false
}

fn wait_drq(base: u16, control: u16) -> bool {
    for _ in 0..2_000_000 {
        let status = unsafe { inb(base + 7) };
        if status & 0x80 == 0 {
            if status & 0x01 != 0 {
                return false;
            }
            if status & 0x08 != 0 {
                return true;
            }
        }
        delay_400ns(control);
    }
    false
}

fn identify(base: u16, control: u16, drive: u8) -> Option<DiskInfo> {
    unsafe {
        outb(base + 6, 0xA0 | (drive << 4));
        delay_400ns(control);
        outb(base + 2, 0);
        outb(base + 3, 0);
        outb(base + 4, 0);
        outb(base + 5, 0);
        outb(base + 7, 0xEC); // IDENTIFY DEVICE
        delay_400ns(control);

        let status = inb(base + 7);
        if status == 0 || !wait_not_busy(base, control) {
            return None;
        }

        let status = inb(base + 7);
        if status & 0x01 != 0 {
            return None;
        }
        let mid = inb(base + 4);
        let high = inb(base + 5);
        if mid != 0 || high != 0 {
            return None; // ATAPI or SATA signature, not plain ATA
        }

        if !wait_drq(base, control) {
            return None;
        }

        let mut words = [0u16; 256];
        for word in &mut words {
            *word = inw(base);
        }

        let mut model = [0u8; 40];
        for index in 0..20 {
            let word = words[27 + index];
            model[index * 2] = (word >> 8) as u8;
            model[index * 2 + 1] = word as u8;
        }

        let lba28 = words[60] as u64 | ((words[61] as u64) << 16);
        let lba48 = words[100] as u64
            | ((words[101] as u64) << 16)
            | ((words[102] as u64) << 32)
            | ((words[103] as u64) << 48);
        let sectors = if lba48 != 0 {
            lba48.min(0x0FFF_FFFF) // this driver uses 28-bit LBA reads
        } else {
            lba28
        };

        Some(DiskInfo {
            base,
            control,
            drive,
            sectors,
            model,
        })
    }
}

fn channels() -> [(u16, u16, u8); 4] {
    [
        (PRIMARY_BASE, PRIMARY_CONTROL, 0),
        (PRIMARY_BASE, PRIMARY_CONTROL, 1),
        (SECONDARY_BASE, SECONDARY_CONTROL, 0),
        (SECONDARY_BASE, SECONDARY_CONTROL, 1),
    ]
}

pub fn probe_all() -> [Option<DiskInfo>; 4] {
    let mut result = [None; 4];
    // Do not touch the legacy I/O ports unless a PCI IDE function exists.
    // On AHCI/RAID laptops those ports are not decoded and probing can hang.
    if !crate::drivers::pci::has_legacy_ide() {
        return result;
    }
    for (slot, (base, control, drive)) in channels().into_iter().enumerate() {
        result[slot] = identify(base, control, drive);
    }
    result
}

pub fn first_disk() -> Option<DiskInfo> {
    probe_all().into_iter().flatten().next()
}

pub fn read_sector(disk: &DiskInfo, lba: u32, buffer: &mut [u8; 512]) -> bool {
    if disk.sectors == 0 || lba as u64 >= disk.sectors {
        return false;
    }

    let base = disk.base;
    let control = disk.control;
    unsafe {
        if !wait_not_busy(base, control) {
            return false;
        }
        outb(
            base + 6,
            0xE0 | (disk.drive << 4) | (((lba >> 24) & 0x0F) as u8),
        );
        delay_400ns(control);
        outb(base + 2, 1);
        outb(base + 3, lba as u8);
        outb(base + 4, (lba >> 8) as u8);
        outb(base + 5, (lba >> 16) as u8);
        outb(base + 7, 0x20); // READ SECTORS, PIO
        delay_400ns(control);
    }

    if !wait_drq(base, control) {
        return false;
    }

    unsafe {
        for index in 0..256 {
            let word = inw(base);
            buffer[index * 2] = word as u8;
            buffer[index * 2 + 1] = (word >> 8) as u8;
        }
    }
    true
}

pub fn model_string(disk: &DiskInfo) -> [u8; 40] {
    let mut text = disk.model;
    for byte in &mut text {
        if *byte == 0 {
            *byte = b' ';
        } else if !(0x20..0x7F).contains(byte) {
            *byte = b'?';
        }
    }
    text
}

pub fn self_test() -> bool {
    let Some(disk) = first_disk() else {
        return true; // no ATA controller in this machine: nothing to test
    };
    let mut sector = [0u8; 512];
    if !read_sector(&disk, 0, &mut sector) {
        return false;
    }
    sector[510] == 0x55 && sector[511] == 0xAA
}
