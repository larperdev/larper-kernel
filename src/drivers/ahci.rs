//! Polled AHCI SATA driver for the first attached disk.
//!
//! AHCI MMIO is mapped through a dedicated high-half window per address space;
//! DMA uses alignas(1024) static buffers in the kernel's identity-mapped BSS.

use core::ptr;

use crate::drivers::pci;
use crate::memory::paging;
use crate::sync::{SpinLock, SyncUnsafeCell};

// Keep MMIO out of USER_THREAD_STACKS (0xFFFF_B000_0000_0000).
const MMIO_BASE: u64 = 0xFFFF_E000_0000_0000;
const MMIO_SIZE: usize = 0x2000;
const CAP: usize = 0x00;
const GHC: usize = 0x04;
const PI: usize = 0x0C;
const PORT_BASE: usize = 0x100;
const PORT_STRIDE: usize = 0x80;

const PX_CLB: usize = 0x00;
const PX_CLBU: usize = 0x04;
const PX_FB: usize = 0x08;
const PX_FBU: usize = 0x0C;
const PX_IS: usize = 0x10;
const PX_CMD: usize = 0x18;
const PX_SIG: usize = 0x24;
const PX_SSTS: usize = 0x28;
const PX_SERR: usize = 0x30;
const PX_CI: usize = 0x38;

const CMD_ST: u32 = 1 << 0;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;
const GHC_AE: u32 = 1 << 31;
const GHC_HR: u32 = 1 << 0;
const IS_TFES: u32 = 1 << 30;
const IS_FES: u32 = 1 << 31;

#[repr(align(1024))]
struct Dma {
    command_list: [u8; 1024],
    fis: [u8; 256],
    table: [u8; 1024],
    data: [u8; 65536],
}

static DMA: SyncUnsafeCell<Dma> = SyncUnsafeCell::new(Dma {
    command_list: [0; 1024],
    fis: [0; 256],
    table: [0; 1024],
    data: [0; 65536],
});

#[derive(Clone, Copy)]
pub struct DiskInfo {
    pub model: [u8; 40],
    pub sectors: u64,
}

#[derive(Clone, Copy)]
struct Controller {
    abar_phys: u64,
    abar: usize,
    port: usize,
    sectors: u64,
    model: [u8; 40],
}

static CONTROLLER: SpinLock<Option<Controller>> = SpinLock::new(None);

#[inline]
unsafe fn read32(address: usize) -> u32 {
    ptr::read_volatile(address as *const u32)
}

#[inline]
unsafe fn write32(address: usize, value: u32) {
    ptr::write_volatile(address as *mut u32, value);
}

fn ensure_mmio(abar_phys: u64) -> Option<usize> {
    let mut offset = 0usize;
    while offset < MMIO_SIZE {
        let virt = MMIO_BASE + offset as u64;
        let phys = abar_phys + offset as u64;
        if paging::translate(virt) != Some(phys) {
            paging::map_page(virt, phys, true).ok()?;
        }
        offset += paging::PAGE_SIZE as usize;
    }
    if paging::translate(MMIO_BASE) == Some(abar_phys) {
        Some(MMIO_BASE as usize)
    } else {
        None
    }
}

fn dma_field<T>(field: fn(&Dma) -> *const T) -> usize {
    unsafe { field(&*DMA.get()) as usize }
}

fn command_list_address() -> usize {
    dma_field(|dma| dma.command_list.as_ptr())
}

fn fis_address() -> usize {
    dma_field(|dma| dma.fis.as_ptr())
}

fn table_address() -> usize {
    dma_field(|dma| dma.table.as_ptr())
}

fn data_address() -> usize {
    dma_field(|dma| dma.data.as_ptr())
}

fn port_register(port_base: usize, port: usize, offset: usize) -> usize {
    port_base + port * PORT_STRIDE + offset
}

fn wait_clear(address: usize, mask: u32) -> bool {
    for _ in 0..2_000_000 {
        if unsafe { read32(address) } & mask == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

unsafe fn stop_port(port_base: usize, port: usize) {
    let cmd = port_register(port_base, port, PX_CMD);
    let value = read32(cmd);
    write32(cmd, value & !CMD_ST);
    wait_clear(cmd, CMD_CR);
    let value = read32(cmd);
    write32(cmd, value & !CMD_FRE);
    wait_clear(cmd, CMD_FR);
}

unsafe fn start_port(port_base: usize, port: usize) {
    let dma = command_list_address();
    let cmd = port_register(port_base, port, PX_CMD);
    write32(port_register(port_base, port, PX_CLB), dma as u32);
    write32(port_register(port_base, port, PX_CLBU), (dma >> 32) as u32);
    let fis = fis_address();
    write32(port_register(port_base, port, PX_FB), fis as u32);
    write32(port_register(port_base, port, PX_FBU), (fis >> 32) as u32);
    write32(port_register(port_base, port, PX_IS), 0xFFFF_FFFF);
    write32(port_register(port_base, port, PX_SERR), 0xFFFF_FFFF);
    let value = read32(cmd);
    write32(cmd, value | CMD_FRE);
    wait_clear(cmd, CMD_FR);
    let value = read32(cmd);
    write32(cmd, value | CMD_ST);
    wait_clear(cmd, CMD_CR);
}

unsafe fn issue(
    port_base: usize,
    port: usize,
    command: u8,
    lba: u64,
    count: u16,
    write: bool,
    bytes: usize,
) -> bool {
    let list = command_list_address();
    let table = table_address();
    let data = data_address();
    let slot = 0usize;
    let slot_base = list + slot * 32;
    let header = slot_base as *mut u32;
    let cfis = table as *mut u8;
    ptr::write_bytes(cfis, 0, 64);

    cfis.write(0x27);
    cfis.add(1).write(0x80);
    cfis.add(2).write(command);
    cfis.add(4).write(lba as u8);
    cfis.add(5).write((lba >> 8) as u8);
    cfis.add(6).write((lba >> 16) as u8);
    cfis.add(7).write(0x40);
    cfis.add(8).write((lba >> 24) as u8);
    cfis.add(9).write((lba >> 32) as u8);
    cfis.add(10).write((lba >> 40) as u8);
    cfis.add(12).write(count as u8);
    cfis.add(13).write((count >> 8) as u8);

    let slots = if bytes == 0 { 0 } else { 1 };
    if slots != 0 {
        let prdt = (table + 0x80) as *mut u32;
        prdt.write(data as u32);
        prdt.add(1).write((data >> 32) as u32);
        let byte_count = bytes.clamp(1, 65536) - 1;
        prdt.add(3).write((byte_count as u32) & 0x3F_FFFF);
    }

    header.write(
        slots
            | if slots != 0 { 1 << 16 } else { 0 }
            | if write && slots != 0 { 1 << 6 } else { 0 }
            | (1 << 7),
    );
    header.add(1).write(0);
    header.add(2).write(table as u32);
    header.add(3).write((table >> 32) as u32);

    let ci = port_register(port_base, port, PX_CI);
    write32(ci, 1 << slot);
    for _ in 0..4_000_000 {
        if read32(ci) & (1 << slot) == 0 {
            let is = port_register(port_base, port, PX_IS);
            let status = read32(is);
            write32(is, status);
            return status & (IS_TFES | IS_FES) == 0;
        }
        core::hint::spin_loop();
    }
    false
}

unsafe fn identify(port_base: usize, port: usize) -> Option<(u64, [u8; 40])> {
    let data = data_address();
    ptr::write_bytes(data as *mut u8, 0, 512);
    if !issue(port_base, port, 0xEC, 0, 0, false, 512) {
        return None;
    }
    let word = |index: usize| -> u16 { ptr::read_unaligned((data + index * 2) as *const u16) };
    let mut model = [0u8; 40];
    for index in 0..20 {
        let value = word(27 + index);
        model[index * 2] = (value >> 8) as u8;
        model[index * 2 + 1] = value as u8;
    }
    let lba28 = word(60) as u64 | ((word(61) as u64) << 16);
    let lba48 = word(100) as u64
        | ((word(101) as u64) << 16)
        | ((word(102) as u64) << 32)
        | ((word(103) as u64) << 48);
    Some((if lba48 != 0 { lba48 } else { lba28 }, model))
}

fn probe_inner() -> Option<Controller> {
    let mut target = None;
    pci::for_each(|device| {
        if target.is_none()
            && device.class == 0x01
            && device.subclass == 0x06
            && device.prog_if == 0x01
        {
            target = Some(device);
        }
    });
    let device = target?;
    let (abar_phys, _) = pci::memory_bar(&device, 5)?;
    if abar_phys == 0 || abar_phys >= 0x10_0000_0000 {
        return None;
    }
    let abar = ensure_mmio(abar_phys)?;
    unsafe {
        let cap = read32(abar + CAP);
        if cap == 0 || cap == 0xFFFF_FFFF {
            return None;
        }
        let mut ghc = read32(abar + GHC);
        write32(abar + GHC, ghc | GHC_AE);
        if ghc & GHC_HR != 0 {
            write32(abar + GHC, ghc | GHC_HR);
            if !wait_clear(abar + GHC, GHC_HR) {
                return None;
            }
            ghc = read32(abar + GHC);
            write32(abar + GHC, ghc | GHC_AE);
        }
        let implemented = read32(abar + PI);
        let port_base = abar + PORT_BASE;
        for port in 0..32usize {
            if implemented & (1 << port) == 0 {
                continue;
            }
            let ssts = read32(port_register(port_base, port, PX_SSTS));
            if ssts & 0x0F != 3 {
                continue;
            }
            let signature = read32(port_register(port_base, port, PX_SIG));
            if signature != 0x0000_0101 {
                continue;
            }
            stop_port(port_base, port);
            start_port(port_base, port);
            if let Some((sectors, model)) = identify(port_base, port) {
                if sectors > 0 {
                    return Some(Controller {
                        abar_phys,
                        abar,
                        port,
                        sectors,
                        model,
                    });
                }
            }
        }
    }
    None
}

pub fn probe() -> Option<DiskInfo> {
    let mut controller = CONTROLLER.lock();
    if controller.is_none() {
        *controller = probe_inner();
    }
    controller.map(|controller| DiskInfo {
        model: controller.model,
        sectors: controller.sectors,
    })
}

pub fn read_sectors(lba: u64, count: u16, destination: &mut [u8]) -> bool {
    if count == 0 || destination.len() < count as usize * 512 {
        return false;
    }
    let mut controller = CONTROLLER.lock();
    let Some(controller) = controller.as_mut() else {
        return false;
    };
    if lba
        .checked_add(count as u64)
        .is_none_or(|end| end > controller.sectors)
    {
        return false;
    }
    if ensure_mmio(controller.abar_phys).is_none() {
        return false;
    }
    let bytes = count as usize * 512;
    let data = data_address();
    let ok = unsafe {
        ptr::write_bytes(data as *mut u8, 0, bytes);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        issue(
            controller.abar + PORT_BASE,
            controller.port,
            0x25,
            lba,
            count,
            false,
            bytes,
        )
    };
    if ok {
        unsafe {
            ptr::copy_nonoverlapping(data as *const u8, destination.as_mut_ptr(), bytes);
        }
    }
    ok
}

#[allow(dead_code)] // used by the FAT32 write path
pub fn write_sectors(lba: u64, count: u16, source: &[u8]) -> bool {
    if count == 0 || source.len() < count as usize * 512 {
        return false;
    }
    let mut controller = CONTROLLER.lock();
    let Some(controller) = controller.as_mut() else {
        return false;
    };
    if lba
        .checked_add(count as u64)
        .is_none_or(|end| end > controller.sectors)
    {
        return false;
    }
    if ensure_mmio(controller.abar_phys).is_none() {
        return false;
    }
    let bytes = count as usize * 512;
    let data = data_address();
    unsafe {
        ptr::copy_nonoverlapping(source.as_ptr(), data as *mut u8, bytes);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        issue(
            controller.abar + PORT_BASE,
            controller.port,
            0x35,
            lba,
            count,
            true,
            bytes,
        )
    }
}

/// Flush the drive's write cache (ATA FLUSH CACHE EXT, 0xEA).
pub fn flush() -> bool {
    let mut controller = CONTROLLER.lock();
    let Some(controller) = controller.as_mut() else {
        return false;
    };
    if ensure_mmio(controller.abar_phys).is_none() {
        return false;
    }
    unsafe {
        issue(
            controller.abar + PORT_BASE,
            controller.port,
            0xEA,
            0,
            0,
            false,
            0,
        )
    }
}

pub fn model_string(model: &[u8; 40]) -> [u8; 40] {
    let mut text = *model;
    for byte in &mut text {
        if *byte == 0 {
            *byte = b' ';
        } else if !(0x20..0x7F).contains(byte) {
            *byte = b'?';
        }
    }
    text
}
