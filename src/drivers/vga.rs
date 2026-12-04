use core::fmt;

const VGA_BUFFER: usize = 0xB8000;
const WIDTH: usize = 80;
const HEIGHT: usize = 25;

pub const COLOR_DEFAULT: u8 = 0x0F;
pub const COLOR_INFO: u8 = 0x0A;
pub const COLOR_ERROR: u8 = 0x0C;

pub struct Writer {
    row: usize,
    column: usize,
    color: u8,
}

impl Writer {
    pub const fn new() -> Self {
        Self {
            row: 0,
            column: 0,
            color: COLOR_DEFAULT,
        }
    }

    pub fn set_color(&mut self, color: u8) {
        self.color = color;
    }

    pub fn clear(&mut self) {
        unsafe {
            let buffer = VGA_BUFFER as *mut u16;
            let blank = (self.color as u16) << 8 | b' ' as u16;
            for i in 0..WIDTH * HEIGHT {
                core::ptr::write_volatile(buffer.add(i), blank);
            }
        }
        self.row = 0;
        self.column = 0;
    }

    fn newline(&mut self) {
        self.column = 0;
        self.row += 1;
        if self.row >= HEIGHT {
            self.scroll();
        }
    }

    fn scroll(&mut self) {
        unsafe {
            let buffer = VGA_BUFFER as *mut u16;
            for row in 1..HEIGHT {
                for column in 0..WIDTH {
                    let value = core::ptr::read_volatile(buffer.add(row * WIDTH + column));
                    core::ptr::write_volatile(buffer.add((row - 1) * WIDTH + column), value);
                }
            }
            let blank = (self.color as u16) << 8 | b' ' as u16;
            for column in 0..WIDTH {
                core::ptr::write_volatile(buffer.add((HEIGHT - 1) * WIDTH + column), blank);
            }
        }
        self.row = HEIGHT - 1;
    }

    pub fn write_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => self.newline(),
            b'\r' => self.column = 0,
            b'\t' => {
                let next = (self.column / 4 + 1) * 4;
                while self.column < next.min(WIDTH) {
                    self.write_byte(b' ');
                }
            }
            0x08 => {
                if self.column > 0 {
                    self.column -= 1;
                    self.put(b' ');
                    self.column = self.column.saturating_sub(1);
                }
            }
            byte if (0x20..0x7F).contains(&byte) => self.put(byte),
            _ => {}
        }
    }

    fn put(&mut self, byte: u8) {
        if self.column >= WIDTH {
            self.newline();
        }
        let offset = self.row * WIDTH + self.column;
        let value = (self.color as u16) << 8 | byte as u16;
        unsafe {
            core::ptr::write_volatile((VGA_BUFFER as *mut u16).add(offset), value);
        }
        self.column += 1;
    }
}

impl fmt::Write for Writer {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            self.write_byte(byte);
        }
        Ok(())
    }
}

/// Write a single line at the bottom of the screen without using any lock.
/// Used by panic/exception paths.
pub fn emergency_line(text: &str) {
    let mut writer = Writer::new();
    writer.row = HEIGHT - 1;
    writer.column = 0;
    writer.color = COLOR_ERROR;
    // Clear the bottom line.
    for _ in 0..WIDTH {
        writer.put(b' ');
    }
    writer.column = 0;
    for byte in text.bytes().take(WIDTH) {
        writer.put(if byte == b'\n' { b' ' } else { byte });
    }
}
