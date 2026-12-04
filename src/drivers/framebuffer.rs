//! Linear framebuffer text console with an embedded 8x16 font.
//!
//! GRUB supplies the framebuffer through a Multiboot2 tag.  The laptop's GOP
//! mode is 1366x768x32 in the common case, which gives a 170x48 text grid.

use core::ptr;

use crate::multiboot::FramebufferInfo;

const FONT_WIDTH: usize = 8;
const FONT_HEIGHT: usize = 16;
const FONT: &[u8; 96 * FONT_HEIGHT] = include_bytes!("../font8x16.bin");

pub struct Framebuffer {
    enabled: bool,
    base: usize,
    pitch: usize,
    width: usize,
    height: usize,
    bpp: u8,
    red_position: u8,
    red_mask: u8,
    green_position: u8,
    green_mask: u8,
    blue_position: u8,
    blue_mask: u8,
    color: u32,
    row: usize,
    column: usize,
}

impl Framebuffer {
    pub const fn new() -> Self {
        Self {
            enabled: false,
            base: 0,
            pitch: 0,
            width: 0,
            height: 0,
            bpp: 0,
            red_position: 0,
            red_mask: 0,
            green_position: 0,
            green_mask: 0,
            blue_position: 0,
            blue_mask: 0,
            color: 0x00AA_AA00,
            row: 0,
            column: 0,
        }
    }

    pub fn configure(&mut self, info: FramebufferInfo) {
        let bytes_per_pixel = match info.bpp {
            16 => 2,
            24 => 3,
            32 => 4,
            _ => return,
        };
        if info.kind != 1
            || info.address == 0
            || info.address >= 0x1_0000_0000
            || info.width == 0
            || info.height < FONT_HEIGHT as u32
            || info.pitch < info.width * bytes_per_pixel as u32
        {
            return;
        }
        let pitch = info.pitch as usize;
        let size = match pitch.checked_mul(info.height as usize) {
            Some(size) => size,
            None => return,
        };
        if info
            .address
            .checked_add(size as u64)
            .is_none_or(|end| end > 0x1_0000_0000)
        {
            return;
        }

        self.enabled = true;
        self.base = info.address as usize;
        self.pitch = pitch;
        self.width = info.width as usize;
        self.height = info.height as usize;
        self.bpp = info.bpp;
        self.red_position = info.red_position;
        self.red_mask = info.red_mask;
        self.green_position = info.green_position;
        self.green_mask = info.green_mask;
        self.blue_position = info.blue_position;
        self.blue_mask = info.blue_mask;
        self.row = 0;
        self.column = 0;
        self.clear();
    }

    pub fn dimensions(&self) -> Option<(usize, usize)> {
        if self.enabled {
            Some((self.width, self.height))
        } else {
            None
        }
    }

    pub fn set_vga_color(&mut self, attribute: u8) {
        self.color = vga_palette(attribute & 0x0F);
    }

    pub fn clear(&mut self) {
        if !self.enabled {
            return;
        }
        unsafe {
            ptr::write_bytes(self.base as *mut u8, 0, self.pitch * self.height);
        }
        self.row = 0;
        self.column = 0;
    }

    fn pack(&self, rgb: u32) -> u32 {
        scale_channel((rgb >> 16) & 0xFF, self.red_mask) << self.red_position
            | scale_channel((rgb >> 8) & 0xFF, self.green_mask) << self.green_position
            | scale_channel(rgb & 0xFF, self.blue_mask) << self.blue_position
    }

    fn put_pixel(&self, x: usize, y: usize, rgb: u32) {
        if x >= self.width || y >= self.height {
            return;
        }
        let offset = y * self.pitch + x * (self.bpp as usize / 8);
        let value = self.pack(rgb);
        unsafe {
            match self.bpp {
                32 => ptr::write_volatile((self.base + offset) as *mut u32, value),
                24 => {
                    let target = (self.base + offset) as *mut u8;
                    ptr::write_volatile(target, value as u8);
                    ptr::write_volatile(target.add(1), (value >> 8) as u8);
                    ptr::write_volatile(target.add(2), (value >> 16) as u8);
                }
                16 => ptr::write_volatile((self.base + offset) as *mut u16, value as u16),
                _ => {}
            }
        }
    }

    fn draw_glyph(&self, byte: u8, row: usize, column: usize) {
        let index = byte.wrapping_sub(0x20) as usize;
        if index >= 96 {
            return;
        }
        let glyph = &FONT[index * FONT_HEIGHT..index * FONT_HEIGHT + FONT_HEIGHT];
        let origin_x = column * FONT_WIDTH;
        let origin_y = row * FONT_HEIGHT;
        for (glyph_y, &bits) in glyph.iter().enumerate() {
            for glyph_x in 0..FONT_WIDTH {
                let color = if bits & (0x80 >> glyph_x) != 0 {
                    self.color
                } else {
                    0
                };
                self.put_pixel(origin_x + glyph_x, origin_y + glyph_y, color);
            }
        }
    }

    fn scroll(&mut self) {
        if !self.enabled {
            return;
        }
        let bytes = self.pitch * self.height;
        let line = self.pitch * FONT_HEIGHT;
        unsafe {
            ptr::copy(
                (self.base + line) as *const u8,
                self.base as *mut u8,
                bytes - line,
            );
            ptr::write_bytes((self.base + bytes - line) as *mut u8, 0, line);
        }
    }

    fn newline(&mut self) {
        self.column = 0;
        self.row += 1;
        if (self.row + 1) * FONT_HEIGHT > self.height {
            self.scroll();
            self.row = self.height / FONT_HEIGHT - 1;
        }
    }

    pub fn write_byte(&mut self, byte: u8) {
        if !self.enabled {
            return;
        }
        match byte {
            b'\n' => self.newline(),
            b'\r' => self.column = 0,
            b'\t' => {
                let next = (self.column / 4 + 1) * 4;
                while self.column < next.min(self.width / FONT_WIDTH) {
                    self.write_byte(b' ');
                }
            }
            0x08 => {
                if self.column > 0 {
                    self.column -= 1;
                    self.draw_glyph(b' ', self.row, self.column);
                }
            }
            byte if (0x20..0x7F).contains(&byte) => {
                if self.column >= self.width / FONT_WIDTH {
                    self.newline();
                }
                self.draw_glyph(byte, self.row, self.column);
                self.column += 1;
            }
            _ => {}
        }
    }
}

fn scale_channel(value: u32, mask: u8) -> u32 {
    if mask == 0 {
        0
    } else if mask >= 8 {
        (value << (mask - 8)) & ((1u32 << mask) - 1)
    } else {
        value >> (8 - mask)
    }
}

fn vga_palette(color: u8) -> u32 {
    match color {
        0 => 0x000000,
        1 => 0x0000AA,
        2 => 0x00AA00,
        3 => 0x00AAAA,
        4 => 0xAA0000,
        5 => 0xAA00AA,
        6 => 0xAA5500,
        7 => 0xAAAAAA,
        8 => 0x555555,
        9 => 0x5555FF,
        10 => 0x55FF55,
        11 => 0x55FFFF,
        12 => 0xFF5555,
        13 => 0xFF55FF,
        14 => 0xFFFF55,
        15 => 0xFFFFFF,
        _ => 0xFFFFFF,
    }
}
