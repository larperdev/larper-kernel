//! IOAPIC redirection for the legacy ISA IRQs.
//!
//! Laptop PCH firmware often routes the PIT and PS/2 interrupts through the
//! IOAPIC rather than the 8259 pair, leaving the PIC path silent after boot.
//! Program the standard ISA mappings (IRQ0 -> GSI2, IRQ1 -> GSI1,
//! IRQ12 -> GSI12) onto the BSP LAPIC and mask the PIC.

use core::ptr;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::acpi;

static ACTIVE: AtomicBool = AtomicBool::new(false);

const IOREGSEL: usize = 0x00;
const IOWIN: usize = 0x10;

unsafe fn io_write(base: usize, register: u32, value: u32) {
    ptr::write_volatile((base + IOREGSEL) as *mut u32, register);
    ptr::write_volatile((base + IOWIN) as *mut u32, value);
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Route IRQ0/1/12 to the BSP LAPIC and stop the 8259 from delivering them.
pub fn init() -> bool {
    if ACTIVE.load(Ordering::Acquire) {
        return true;
    }
    let Some(info) = acpi::info() else {
        return false;
    };
    let Some(ioapic) = info.ioapic else {
        return false;
    };
    let base = ioapic.address as usize;
    let destination = crate::smp::bsp_apic_id() as u32;

    // Standard PC mapping; the MADT override for IRQ0 is GSI2.
    for (irq, vector) in [(0u8, 32u32), (1, 33), (12, 44)] {
        let gsi = if irq == 0 { 2 } else { irq as u32 };
        let index = gsi.wrapping_sub(ioapic.gsi_base);
        if index >= 24 {
            continue;
        }
        let register = 0x10 + index * 2;
        unsafe {
            // Destination first, vector/unmask last.
            io_write(base, register + 1, destination << 24);
            io_write(base, register, vector); // fixed, physical, high, edge, unmasked
        }
    }

    // The IOAPIC owns these lines now; leave the 8259 fully masked.
    crate::arch::pic::mask_all();
    ACTIVE.store(true, Ordering::Release);
    true
}
