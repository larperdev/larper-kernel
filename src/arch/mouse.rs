//! PS/2 auxiliary-port mouse driver.

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicUsize, Ordering};

use crate::sync::SyncUnsafeCell;

static PACKET: SyncUnsafeCell<[u8; 3]> = SyncUnsafeCell::new([0; 3]);
static PACKET_INDEX: AtomicUsize = AtomicUsize::new(0);
static DELTA_X: AtomicI32 = AtomicI32::new(0);
static DELTA_Y: AtomicI32 = AtomicI32::new(0);
static BUTTONS: AtomicU8 = AtomicU8::new(0);
static LAST_BUTTONS: AtomicU8 = AtomicU8::new(0);
static PRESS_X: AtomicI32 = AtomicI32::new(0);
static PRESS_Y: AtomicI32 = AtomicI32::new(0);
static PRESS_PENDING: AtomicBool = AtomicBool::new(false);
static ENABLED: AtomicBool = AtomicBool::new(false);
const TRACE_SIZE: usize = 64;
static TRACE: SyncUnsafeCell<[[u8; 3]; TRACE_SIZE]> = SyncUnsafeCell::new([[0; 3]; TRACE_SIZE]);
static TRACE_HEAD: AtomicUsize = AtomicUsize::new(0);
static TRACE_COUNT: AtomicUsize = AtomicUsize::new(0);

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

unsafe fn controller_command(command: u8, data: Option<u8>) -> bool {
    if !wait_input_clear() {
        return false;
    }
    outb(0x64, command);
    if let Some(data) = data {
        if !wait_input_clear() {
            return false;
        }
        outb(0x60, data);
    }
    true
}

unsafe fn drain_output() {
    for _ in 0..32 {
        if inb(0x64) & 0x01 == 0 {
            break;
        }
        let _ = inb(0x60);
    }
}

unsafe fn mouse_write(value: u8) -> bool {
    drain_output();
    if !controller_command(0xD4, Some(value)) {
        return false;
    }
    if !wait_output_full() {
        return false;
    }
    inb(0x60) == 0xFA
}

unsafe fn mouse_write_arg(command: u8, value: u8) -> bool {
    if !mouse_write(command) {
        return false;
    }
    drain_output();
    if !controller_command(0xD4, Some(value)) {
        return false;
    }
    if !wait_output_full() {
        return false;
    }
    inb(0x60) == 0xFA
}

pub fn init() -> bool {
    unsafe {
        // Firmware often leaves keyboard/aux bytes in the output buffer; a
        // stale byte would be mistaken for the configuration ACK.
        drain_output();
        if !controller_command(0xA8, None) {
            return false;
        }
        drain_output();
        if !controller_command(0x20, None) || !wait_output_full() {
            return false;
        }
        let mut config = inb(0x60);
        config &= !0x20; // enable auxiliary clock
        config |= 0x02; // enable auxiliary interrupt
        if !controller_command(0x60, Some(config)) {
            return false;
        }

        // Defaults, 100 Hz, 4 counts/mm, 1:1 scaling, then data reporting.
        if !mouse_write(0xF6)
            || !mouse_write_arg(0xF3, 100)
            || !mouse_write_arg(0xE8, 3)
            || !mouse_write(0xE6)
            || !mouse_write(0xF4)
        {
            return false;
        }
        ENABLED.store(true, Ordering::Release);
    }
    true
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub fn on_interrupt() {
    let status = unsafe { inb(0x64) };
    if status & 0x01 == 0 || status & 0x20 == 0 {
        return;
    }
    let byte = unsafe { inb(0x60) };
    handle_byte(byte);
}

/// Poll the auxiliary port.  Some firmware routes IRQ12 somewhere the 8259
/// never sees, but the controller still buffers packets; `SYS_MOUSE` calls
/// this so movement survives a missing interrupt.
pub fn poll() {
    let enabled = crate::arch::interrupts::disable();
    unsafe {
        for _ in 0..16 {
            let status = inb(0x64);
            if status & 0x01 == 0 || status & 0x20 == 0 {
                break;
            }
            let byte = inb(0x60);
            handle_byte(byte);
        }
    }
    if enabled {
        crate::arch::interrupts::enable();
    }
}

fn handle_byte(byte: u8) {
    let index = PACKET_INDEX.load(Ordering::Relaxed);
    if index == 0 && byte & 0x08 == 0 {
        return; // out of sync
    }
    unsafe {
        (*PACKET.get())[index] = byte;
    }
    if index < 2 {
        PACKET_INDEX.store(index + 1, Ordering::Relaxed);
        return;
    }
    PACKET_INDEX.store(0, Ordering::Relaxed);

    let packet = unsafe { *PACKET.get() };
    let head = TRACE_HEAD.load(Ordering::Relaxed);
    unsafe {
        (*TRACE.get())[head] = packet;
    }
    TRACE_HEAD.store((head + 1) % TRACE_SIZE, Ordering::Relaxed);
    TRACE_COUNT.fetch_add(1, Ordering::Relaxed);
    if packet[0] & 0xC0 != 0 {
        return; // X/Y overflow
    }
    let dx = packet[1] as i8 as i32;
    let dy = -(packet[2] as i8 as i32);
    let total_x = DELTA_X.fetch_add(dx, Ordering::Relaxed) + dx;
    let total_y = DELTA_Y.fetch_add(dy, Ordering::Relaxed) + dy;
    let new_buttons = packet[0] & 0x07;
    let old_buttons = LAST_BUTTONS.swap(new_buttons, Ordering::Relaxed);
    if old_buttons & 0x01 == 0 && new_buttons & 0x01 != 0 {
        PRESS_X.store(total_x, Ordering::Relaxed);
        PRESS_Y.store(total_y, Ordering::Relaxed);
        PRESS_PENDING.store(true, Ordering::Release);
    }
    BUTTONS.store(new_buttons, Ordering::Relaxed);
}

/// Motion accumulated since the last `take_delta` at the moment the left
/// button went down, plus whether a press is pending.
pub fn take_press() -> (i32, i32, bool) {
    let pending = PRESS_PENDING.swap(false, Ordering::AcqRel);
    (
        PRESS_X.swap(0, Ordering::Relaxed),
        PRESS_Y.swap(0, Ordering::Relaxed),
        pending,
    )
}

pub fn dump_trace() {
    let count = TRACE_COUNT.load(Ordering::Acquire);
    let head = TRACE_HEAD.load(Ordering::Acquire);
    crate::println!("mouse: {} packets", count);
    let start = if count > TRACE_SIZE { head } else { 0 };
    let limit = count.min(TRACE_SIZE);
    for offset in 0..limit {
        let index = (start + offset) % TRACE_SIZE;
        let packet = unsafe { (*TRACE.get())[index] };
        crate::println!(
            "  [{:02x} {:02x} {:02x}] dx={} dy={}",
            packet[0],
            packet[1],
            packet[2],
            packet[1] as i8,
            -(packet[2] as i8 as i32)
        );
    }
}

pub fn clear_trace() {
    TRACE_HEAD.store(0, Ordering::Relaxed);
    TRACE_COUNT.store(0, Ordering::Relaxed);
}

pub fn take_delta() -> (i32, i32) {
    (
        DELTA_X.swap(0, Ordering::Relaxed),
        DELTA_Y.swap(0, Ordering::Relaxed),
    )
}

pub fn buttons() -> u8 {
    BUTTONS.load(Ordering::Relaxed)
}
