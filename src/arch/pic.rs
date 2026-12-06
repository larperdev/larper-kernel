use core::arch::asm;

const PIC1_COMMAND: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_COMMAND: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;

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

unsafe fn io_wait() {
    outb(0x80, 0);
}

pub fn init() {
    unsafe {
        // Start the 8259 initialisation sequence and remap IRQ0-15 to
        // vectors 32-47, out of the CPU exception range.
        outb(PIC1_COMMAND, 0x11);
        io_wait();
        outb(PIC2_COMMAND, 0x11);
        io_wait();

        outb(PIC1_DATA, 0x20);
        io_wait();
        outb(PIC2_DATA, 0x28);
        io_wait();

        outb(PIC1_DATA, 0x04); // slave is on IRQ2
        io_wait();
        outb(PIC2_DATA, 0x02);
        io_wait();

        outb(PIC1_DATA, 0x01); // 8086 mode
        io_wait();
        outb(PIC2_DATA, 0x01);
        io_wait();

        // Unmask timer (IRQ0), keyboard (IRQ1), the PIC cascade (IRQ2), and
        // the PS/2 mouse on slave IRQ4 (IRQ12).
        outb(PIC1_DATA, 0xF8);
        outb(PIC2_DATA, 0xEF);
    }
}

/// Mask one legacy PIC input.  Used when the local APIC timer replaces the
/// PIT on the BSP, which is necessary when firmware routes ISA IRQs through
/// the IOAPIC instead of the 8259.
pub fn mask_irq(irq: u8) {
    unsafe {
        if irq < 8 {
            let value = inb(PIC1_DATA);
            outb(PIC1_DATA, value | (1 << irq));
        } else if irq < 16 {
            let value = inb(PIC2_DATA);
            outb(PIC2_DATA, value | (1 << (irq - 8)));
        }
    }
}

pub fn eoi(irq: u8) {
    unsafe {
        if irq >= 8 {
            outb(PIC2_COMMAND, 0x20);
        }
        outb(PIC1_COMMAND, 0x20);
    }
}
