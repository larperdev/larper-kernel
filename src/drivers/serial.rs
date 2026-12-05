use core::arch::asm;
use core::sync::atomic::{AtomicBool, Ordering};

pub const COM1: u16 = 0x3F8;

static ENABLED: AtomicBool = AtomicBool::new(false);
static EMERGENCY_LOCK: AtomicBool = AtomicBool::new(false);

#[inline(always)]
unsafe fn outb(port: u16, value: u8) {
    asm!(
        "out dx, al",
        in("dx") port,
        in("al") value,
        options(nomem, nostack, preserves_flags)
    );
}

#[inline(always)]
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

/// Initialise COM1 for 115200 baud, 8N1, FIFO enabled.
///
/// Returns true if the UART passes a loopback test.  Even when the test fails
/// we keep writing, because QEMU usually has a working port while a real
/// machine without a serial port simply discards writes.
pub fn init() -> bool {
    let ok = unsafe {
        outb(COM1 + 1, 0x00); // disable interrupts
        outb(COM1 + 3, 0x80); // enable DLAB
        outb(COM1, 0x01); // divisor low: 115200 baud
        outb(COM1 + 1, 0x00); // divisor high
        outb(COM1 + 3, 0x03); // 8 bits, no parity, one stop bit
        outb(COM1 + 2, 0xC7); // enable and clear FIFO
        outb(COM1 + 4, 0x0B); // OUT2, RTS and DTR asserted

        // Loopback self-test.
        outb(COM1 + 4, 0x1E);
        outb(COM1, 0xAE);
        let loopback_ok = inb(COM1) == 0xAE;
        outb(COM1 + 4, 0x0B);
        loopback_ok
    };
    ENABLED.store(ok, Ordering::Release);
    ok
}

#[inline]
pub fn write_byte(byte: u8) {
    if !ENABLED.load(Ordering::Acquire) {
        return;
    }
    unsafe {
        // Wait while the transmit holding register is full.
        let mut spins = 0u32;
        while inb(COM1 + 5) & 0x20 == 0 {
            spins = spins.wrapping_add(1);
            if spins > 10_000_000 {
                return;
            }
        }
        outb(COM1, byte);
    }
}

#[inline]
pub fn read_byte() -> Option<u8> {
    if !ENABLED.load(Ordering::Acquire) {
        return None;
    }
    unsafe {
        if inb(COM1 + 5) & 0x01 != 0 {
            Some(inb(COM1))
        } else {
            None
        }
    }
}

/// Direct writer used by the panic and exception paths.  No locks, no
/// allocation, no formatting machinery that can re-enter the allocator.
pub fn emergency_write_bytes(bytes: &[u8]) {
    while EMERGENCY_LOCK.swap(true, Ordering::Acquire) {
        core::hint::spin_loop();
    }
    for &byte in bytes {
        if byte == b'\n' {
            write_byte(b'\r');
        }
        write_byte(byte);
    }
    EMERGENCY_LOCK.store(false, Ordering::Release);
}
