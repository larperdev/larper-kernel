use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::sync::SyncUnsafeCell;

const BUFFER_SIZE: usize = 256;

struct KeyQueue {
    data: SyncUnsafeCell<[u8; BUFFER_SIZE]>,
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl KeyQueue {
    const fn new() -> Self {
        Self {
            data: SyncUnsafeCell::new([0; BUFFER_SIZE]),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    fn push(&self, byte: u8) {
        let head = self.head.load(Ordering::Relaxed);
        let next = (head + 1) % BUFFER_SIZE;
        if next == self.tail.load(Ordering::Acquire) {
            return; // full: drop the newest key
        }
        unsafe {
            (*self.data.get())[head] = byte;
        }
        self.head.store(next, Ordering::Release);
    }

    fn pop(&self) -> Option<u8> {
        let tail = self.tail.load(Ordering::Relaxed);
        if tail == self.head.load(Ordering::Acquire) {
            return None;
        }
        let byte = unsafe { (*self.data.get())[tail] };
        self.tail.store((tail + 1) % BUFFER_SIZE, Ordering::Release);
        Some(byte)
    }
}

static QUEUE: KeyQueue = KeyQueue::new();
static SHIFT: AtomicBool = AtomicBool::new(false);
static CAPS: AtomicBool = AtomicBool::new(false);
static CTRL: AtomicBool = AtomicBool::new(false);
static EXTENDED: AtomicBool = AtomicBool::new(false);
static PRESSED: SyncUnsafeCell<[bool; 128]> = SyncUnsafeCell::new([false; 128]);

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
unsafe fn outb(port: u16, value: u8) {
    asm!(
        "out dx, al",
        in("dx") port,
        in("al") value,
        options(nomem, nostack, preserves_flags)
    );
}

unsafe fn wait_input_clear() -> bool {
    for _ in 0..1_000_000 {
        if inb(0x64) & 0x02 == 0 {
            return true;
        }
    }
    false
}

unsafe fn wait_output_full() -> bool {
    for _ in 0..1_000_000 {
        if inb(0x64) & 0x01 != 0 {
            return true;
        }
    }
    false
}

pub fn init() {
    unsafe {
        // Drain anything left in the controller's output buffer.
        for _ in 0..16 {
            if inb(0x64) & 0x01 == 0 {
                break;
            }
            let _ = inb(0x60);
        }

        // Make the controller translate set-2 scancodes into set 1 and enable
        // the keyboard interrupt.  Laptop firmware does not always leave this
        // in the state a legacy driver expects.
        if wait_input_clear() {
            outb(0x64, 0x20); // read configuration byte
            if wait_output_full() {
                let mut config = inb(0x60);
                config |= 0x01 | 0x40; // IRQ1 enable | translation
                if wait_input_clear() {
                    outb(0x64, 0x60); // write configuration byte
                    if wait_input_clear() {
                        outb(0x60, config);
                    }
                }
            }
        }
    }
}

pub fn pop() -> Option<u8> {
    QUEUE.pop()
}

pub fn on_interrupt() {
    unsafe {
        let status = inb(0x64);
        if status & 0x01 == 0 || status & 0x20 != 0 {
            return;
        }
        let code = inb(0x60);
        handle_code(code);
    }
}

/// Poll the controller in case firmware routed IRQ1 somewhere the 8259 does
/// not see it.  Only keyboard bytes are consumed here; bit 5 of the status
/// register marks auxiliary (mouse) data, which belongs to the mouse driver.
pub fn poll() {
    let enabled = crate::arch::interrupts::disable();
    unsafe {
        let status = inb(0x64);
        if status & 0x01 != 0 && status & 0x20 == 0 {
            let code = inb(0x60);
            handle_code(code);
        }
    }
    if enabled {
        crate::arch::interrupts::enable();
    }
}

fn handle_code(code: u8) {
    if code == 0xE0 {
        EXTENDED.store(true, Ordering::Relaxed);
        return;
    }
    if code == 0xE1 {
        // Pause/break sequence; the next bytes are not normal make codes.
        EXTENDED.store(false, Ordering::Relaxed);
        return;
    }

    if code & 0x80 != 0 {
        let make = code & 0x7F;
        if (make as usize) < 128 {
            unsafe {
                (*PRESSED.get())[make as usize] = false;
            }
        }
        match make {
            0x2A | 0x36 => SHIFT.store(false, Ordering::Relaxed),
            0x1D => CTRL.store(false, Ordering::Relaxed),
            _ => {}
        }
        EXTENDED.store(false, Ordering::Relaxed);
        return;
    }

    if EXTENDED.swap(false, Ordering::Relaxed) {
        if code < 0x80 {
            if unsafe { (*PRESSED.get())[code as usize] } {
                return;
            }
            unsafe {
                (*PRESSED.get())[code as usize] = true;
            }
        }
        match code {
            0x1C => QUEUE.push(b'\n'),                  // keypad Enter
            0x48 => push_sequence(&[0x1B, b'[', b'A']), // up
            0x50 => push_sequence(&[0x1B, b'[', b'B']), // down
            _ => {}
        }
        return;
    }

    if code < 0x80 && unsafe { (*PRESSED.get())[code as usize] } {
        return;
    }
    if code < 0x80 {
        unsafe {
            (*PRESSED.get())[code as usize] = true;
        }
    }

    match code {
        0x2A | 0x36 => SHIFT.store(true, Ordering::Relaxed),
        0x1D => CTRL.store(true, Ordering::Relaxed),
        0x3A => {
            let caps = CAPS.load(Ordering::Relaxed);
            CAPS.store(!caps, Ordering::Relaxed);
        }
        0x01 => QUEUE.push(0x1B), // Escape
        _ => {
            if code < 0x3A {
                let shift = SHIFT.load(Ordering::Relaxed);
                let caps = CAPS.load(Ordering::Relaxed);
                if let Some(byte) = translate(code, shift, caps) {
                    if CTRL.load(Ordering::Relaxed) && (byte == b'c' || byte == b'C') {
                        QUEUE.push(0x03); // Ctrl-C
                    } else {
                        QUEUE.push(byte);
                    }
                }
            }
        }
    }
}

fn push_sequence(bytes: &[u8]) {
    for &byte in bytes {
        QUEUE.push(byte);
    }
}

const NORMAL: [u8; 58] = [
    0, 0x1B, b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0', b'-', b'=', 0x08, 0x09,
    b'q', b'w', b'e', b'r', b't', b'y', b'u', b'i', b'o', b'p', b'[', b']', b'\n', 0, b'a', b's',
    b'd', b'f', b'g', b'h', b'j', b'k', b'l', b';', b'\'', b'`', 0, b'\\', b'z', b'x', b'c', b'v',
    b'b', b'n', b'm', b',', b'.', b'/', 0, b'*', 0, b' ',
];

const SHIFTED: [u8; 58] = [
    0, 0x1B, b'!', b'@', b'#', b'$', b'%', b'^', b'&', b'*', b'(', b')', b'_', b'+', 0x08, 0x09,
    b'Q', b'W', b'E', b'R', b'T', b'Y', b'U', b'I', b'O', b'P', b'{', b'}', b'\n', 0, b'A', b'S',
    b'D', b'F', b'G', b'H', b'J', b'K', b'L', b':', b'"', b'~', 0, b'|', b'Z', b'X', b'C', b'V',
    b'B', b'N', b'M', b'<', b'>', b'?', 0, b'*', 0, b' ',
];

fn translate(code: u8, shift: bool, caps: bool) -> Option<u8> {
    let index = code as usize;
    if index >= NORMAL.len() {
        return None;
    }

    let normal = NORMAL[index];
    if normal == 0 {
        return None;
    }

    if normal.is_ascii_lowercase() {
        let uppercase = shift ^ caps;
        return Some(if uppercase {
            normal.to_ascii_uppercase()
        } else {
            normal
        });
    }

    if shift {
        Some(SHIFTED[index])
    } else {
        Some(normal)
    }
}

/// Validate the table sizes and translation rules without needing hardware.
pub fn self_test() -> bool {
    if NORMAL.len() != SHIFTED.len() {
        return false;
    }
    if translate(0x1E, false, false) != Some(b'a')
        || translate(0x1E, true, false) != Some(b'A')
        || translate(0x1E, false, true) != Some(b'A')
        || translate(0x1E, true, true) != Some(b'a')
    {
        return false;
    }
    if translate(0x1C, false, false) != Some(b'\n')
        || translate(0x39, false, false) != Some(b' ')
        || translate(0x02, true, false) != Some(b'!')
        || translate(0x35, true, false) != Some(b'?')
    {
        return false;
    }
    true
}
