use crate::arch::keyboard;
use crate::drivers::serial;

/// Read one byte from either the PS/2 keyboard or COM1.
///
/// Serial input is polled; the main loop halts between checks, and the PIT
/// wakes it every 10 ms, so this costs almost no CPU time.
pub fn read_byte() -> Option<u8> {
    keyboard::poll();
    if let Some(key) = keyboard::pop() {
        return Some(key);
    }
    if crate::console::graphics_owned() {
        None
    } else {
        serial::read_byte()
    }
}
