use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::drivers::{framebuffer, serial, vga};
use crate::multiboot::FramebufferInfo;
use crate::sync::SpinLock;

/// Set while a graphical app owns the framebuffer.  Kernel console output
/// still reaches the serial log but must not paint over the UI.
static GRAPHICS_OWNED: AtomicBool = AtomicBool::new(false);

pub fn graphics_owned() -> bool {
    GRAPHICS_OWNED.load(Ordering::Acquire)
}

pub fn set_graphics(owned: bool) {
    GRAPHICS_OWNED.store(owned, Ordering::Release);
    serial::emergency_write_bytes(if owned {
        b"console: framebuffer suppressed\n"
    } else {
        b"console: framebuffer restored\n"
    });
}

pub struct Console {
    vga: vga::Writer,
    framebuffer: framebuffer::Framebuffer,
}

impl Console {
    const fn new() -> Self {
        Self {
            vga: vga::Writer::new(),
            framebuffer: framebuffer::Framebuffer::new(),
        }
    }

    fn begin_output(&mut self) {
        if !GRAPHICS_OWNED.load(Ordering::Acquire) {
            self.framebuffer.begin_output();
        }
    }

    fn end_output(&mut self) {
        if !GRAPHICS_OWNED.load(Ordering::Acquire) {
            self.framebuffer.end_output();
        }
    }

    fn write_byte(&mut self, byte: u8) {
        if !GRAPHICS_OWNED.load(Ordering::Acquire) {
            self.vga.write_byte(byte);
            self.framebuffer.write_byte(byte);
        }
        if byte == b'\n' {
            serial::write_byte(b'\r');
        }
        serial::write_byte(byte);
    }

    fn set_color(&mut self, color: u8) {
        if !GRAPHICS_OWNED.load(Ordering::Acquire) {
            self.vga.set_color(color);
            self.framebuffer.set_vga_color(color);
        }
    }

    fn clear(&mut self) {
        if !GRAPHICS_OWNED.load(Ordering::Acquire) {
            self.vga.clear();
            self.framebuffer.clear_text();
        }
        for byte in b"\x1b[2J\x1b[H" {
            serial::write_byte(*byte);
        }
    }
}

impl fmt::Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            self.write_byte(byte);
        }
        Ok(())
    }
}

static CONSOLE: SpinLock<Console> = SpinLock::new(Console::new());

pub fn init(framebuffer_info: Option<FramebufferInfo>) {
    let mut console = CONSOLE.lock();
    console.vga.clear();
    if let Some(info) = framebuffer_info {
        console.framebuffer.configure(info);
    }
    console.set_color(vga::COLOR_DEFAULT);
}

pub fn clear() {
    CONSOLE.lock().clear();
}

pub fn write_bytes(bytes: &[u8]) {
    let mut console = CONSOLE.lock();
    console.begin_output();
    for &byte in bytes {
        console.write_byte(byte);
    }
    console.end_output();
}

pub fn set_color(color: u8) {
    CONSOLE.lock().set_color(color);
}

pub fn set_text_cursor(visible: bool) {
    let _ = with_framebuffer(|framebuffer| framebuffer.set_text_cursor(visible));
}

pub fn framebuffer_dimensions() -> Option<(usize, usize)> {
    CONSOLE.lock().framebuffer.dimensions()
}

pub fn with_framebuffer<R>(callback: impl FnOnce(&mut framebuffer::Framebuffer) -> R) -> Option<R> {
    let mut console = CONSOLE.lock();
    if console.framebuffer.is_enabled() {
        Some(callback(&mut console.framebuffer))
    } else {
        None
    }
}

pub fn _print(args: fmt::Arguments<'_>) {
    use fmt::Write;
    let mut console = CONSOLE.lock();
    console.begin_output();
    let _ = console.write_fmt(args);
    console.end_output();
}

struct EmergencyWriter;

impl fmt::Write for EmergencyWriter {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        serial::emergency_write_bytes(text.as_bytes());
        Ok(())
    }
}

/// Lock-free output for panics and fatal exceptions.
pub fn emergency_print(args: fmt::Arguments<'_>) {
    use fmt::Write;
    let mut writer = EmergencyWriter;
    let _ = writer.write_fmt(args);
}

/// Print a one-line summary to the VGA text buffer as well as serial.
pub fn emergency_line(text: &str) {
    vga::emergency_line(text);
    serial::emergency_write_bytes(text.as_bytes());
    serial::emergency_write_bytes(b"\n");
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::console::_print(format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! println {
    () => {
        $crate::print!("\n")
    };
    ($($arg:tt)*) => {
        $crate::console::_print(format_args!("{}\n", format_args!($($arg)*)))
    };
}
