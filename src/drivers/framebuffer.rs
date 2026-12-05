//! Linear framebuffer text console + small graphics primitives.
//!
//! The same 8x16 glyphs are used for the text console and the graphical shell
//! chrome.  The framebuffer is supplied by GRUB through a Multiboot2 tag.

use core::ptr;

use crate::multiboot::FramebufferInfo;

const FONT_WIDTH: usize = 8;
const FONT_HEIGHT: usize = 16;
const FONT: &[u8; 96 * FONT_HEIGHT] = include_bytes!("../font8x16.bin");

const CLIENT_BACKGROUND: u32 = 0;
const CURSOR_WIDTH: usize = 8;
const CURSOR_HEIGHT: usize = 12;
const CURSOR_BITMAP: [u8; CURSOR_HEIGHT] = [
    0b1000_0000,
    0b1100_0000,
    0b1110_0000,
    0b1111_0000,
    0b1111_1000,
    0b1111_1100,
    0b1111_1110,
    0b1111_1111,
    0b1111_1000,
    0b1101_1000,
    0b1000_1100,
    0b0000_0100,
];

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
    origin_x: usize,
    origin_y: usize,
    columns: usize,
    rows: usize,
    cursor_x: usize,
    cursor_y: usize,
    cursor_enabled: bool,
    cursor_visible: bool,
    cursor_saved: [u32; CURSOR_WIDTH * CURSOR_HEIGHT],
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
            origin_x: 0,
            origin_y: 0,
            columns: 0,
            rows: 0,
            cursor_x: 0,
            cursor_y: 0,
            cursor_enabled: false,
            cursor_visible: false,
            cursor_saved: [0; CURSOR_WIDTH * CURSOR_HEIGHT],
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
        self.origin_x = 0;
        self.origin_y = 0;
        self.columns = self.width / FONT_WIDTH;
        self.rows = self.height / FONT_HEIGHT;
        self.clear();
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn physical_info(&self) -> Option<(u64, u32, u32, u32, u8)> {
        if self.enabled {
            Some((
                self.base as u64,
                self.pitch as u32,
                self.width as u32,
                self.height as u32,
                self.bpp,
            ))
        } else {
            None
        }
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

    pub fn fill_rect(&self, x: usize, y: usize, width: usize, height: usize, rgb: u32) {
        if !self.enabled {
            return;
        }
        let end_x = (x + width).min(self.width);
        let end_y = (y + height).min(self.height);
        for py in y..end_y {
            for px in x..end_x {
                self.put_pixel(px, py, rgb);
            }
        }
    }

    pub fn draw_text_at(&self, x: usize, y: usize, text: &str, rgb: u32) {
        let mut cursor = x;
        for byte in text.bytes() {
            if byte == b'\n' {
                return;
            }
            self.draw_glyph_at(cursor, y, byte, rgb, false);
            cursor += FONT_WIDTH;
        }
    }

    pub fn set_text_bounds(
        &mut self,
        origin_x: usize,
        origin_y: usize,
        columns: usize,
        rows: usize,
    ) {
        if !self.enabled {
            return;
        }
        let max_columns = self.width.saturating_sub(origin_x) / FONT_WIDTH;
        let max_rows = self.height.saturating_sub(origin_y) / FONT_HEIGHT;
        self.origin_x = origin_x;
        self.origin_y = origin_y;
        self.columns = columns.min(max_columns);
        self.rows = rows.min(max_rows);
        self.row = 0;
        self.column = 0;
    }

    pub fn clear(&mut self) {
        if !self.enabled {
            return;
        }
        self.cursor_enabled = false;
        self.cursor_visible = false;
        unsafe {
            ptr::write_bytes(self.base as *mut u8, 0, self.pitch * self.height);
        }
        self.row = 0;
        self.column = 0;
    }

    pub fn clear_text(&mut self) {
        if !self.enabled {
            return;
        }
        self.hide_cursor();
        let x = self.origin_x;
        let y = self.origin_y;
        let width = self.columns * FONT_WIDTH;
        let height = self.rows * FONT_HEIGHT;
        self.fill_rect(x, y, width, height, 0);
        self.row = 0;
        self.column = 0;
        self.show_cursor();
    }

    pub fn cursor_position(&self) -> (usize, usize) {
        (self.cursor_x, self.cursor_y)
    }

    pub fn set_text_cursor(&mut self, visible: bool) {
        if !self.enabled {
            return;
        }
        self.hide_cursor();
        let x = self.origin_x + self.column * FONT_WIDTH;
        let y = self.origin_y + self.row * FONT_HEIGHT;
        if visible {
            for px in 0..FONT_WIDTH {
                self.put_pixel(x + px, y + FONT_HEIGHT - 2, 0x00FF_FFFF);
                self.put_pixel(x + px, y + FONT_HEIGHT - 1, 0x00FF_FFFF);
            }
        } else {
            self.fill_rect(x, y, FONT_WIDTH, FONT_HEIGHT, CLIENT_BACKGROUND);
        }
        self.show_cursor();
    }

    pub fn save_region(&self, x: usize, y: usize, width: usize, height: usize, out: &mut [u32]) {
        for row in 0..height {
            for column in 0..width {
                let index = row * width + column;
                if index < out.len() {
                    out[index] = self.read_raw(x + column, y + row);
                }
            }
        }
    }

    pub fn restore_region(&self, x: usize, y: usize, width: usize, height: usize, data: &[u32]) {
        for row in 0..height {
            for column in 0..width {
                let index = row * width + column;
                if index < data.len() {
                    self.write_raw(x + column, y + row, data[index]);
                }
            }
        }
    }

    pub fn enable_cursor(&mut self, x: usize, y: usize) {
        if !self.enabled {
            return;
        }
        self.cursor_enabled = true;
        self.cursor_x = x.min(self.width.saturating_sub(1));
        self.cursor_y = y.min(self.height.saturating_sub(1));
        self.show_cursor();
    }

    pub fn hide_cursor(&mut self) {
        if !self.enabled || !self.cursor_visible {
            return;
        }
        for y in 0..CURSOR_HEIGHT {
            for x in 0..CURSOR_WIDTH {
                let index = y * CURSOR_WIDTH + x;
                self.write_raw(
                    self.cursor_x + x,
                    self.cursor_y + y,
                    self.cursor_saved[index],
                );
            }
        }
        self.cursor_visible = false;
    }

    pub fn show_cursor(&mut self) {
        if !self.enabled || !self.cursor_enabled || self.cursor_visible {
            return;
        }
        for y in 0..CURSOR_HEIGHT {
            for x in 0..CURSOR_WIDTH {
                let index = y * CURSOR_WIDTH + x;
                self.cursor_saved[index] = self.read_raw(self.cursor_x + x, self.cursor_y + y);
            }
        }
        self.cursor_visible = true;
        for (y, &bits) in CURSOR_BITMAP.iter().enumerate() {
            for x in 0..CURSOR_WIDTH {
                if bits & (0x80 >> x) != 0 {
                    self.put_pixel(self.cursor_x + x, self.cursor_y + y, 0x00FF_FFFF);
                }
            }
        }
    }

    pub fn move_cursor(&mut self, dx: i32, dy: i32) {
        if !self.enabled || !self.cursor_enabled {
            return;
        }
        self.hide_cursor();
        let x =
            (self.cursor_x as i32 + dx).clamp(0, self.width.saturating_sub(CURSOR_WIDTH) as i32);
        let y =
            (self.cursor_y as i32 + dy).clamp(0, self.height.saturating_sub(CURSOR_HEIGHT) as i32);
        self.cursor_x = x as usize;
        self.cursor_y = y as usize;
        self.show_cursor();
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
        self.write_raw(x, y, self.pack(rgb));
    }

    fn write_raw(&self, x: usize, y: usize, value: u32) {
        if x >= self.width || y >= self.height {
            return;
        }
        let offset = y * self.pitch + x * (self.bpp as usize / 8);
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

    fn read_raw(&self, x: usize, y: usize) -> u32 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        let offset = y * self.pitch + x * (self.bpp as usize / 8);
        unsafe {
            match self.bpp {
                32 => ptr::read_volatile((self.base + offset) as *const u32),
                24 => {
                    let source = (self.base + offset) as *const u8;
                    ptr::read_volatile(source) as u32
                        | (ptr::read_volatile(source.add(1)) as u32) << 8
                        | (ptr::read_volatile(source.add(2)) as u32) << 16
                }
                16 => ptr::read_volatile((self.base + offset) as *const u16) as u32,
                _ => 0,
            }
        }
    }

    fn draw_glyph_at(
        &self,
        origin_x: usize,
        origin_y: usize,
        byte: u8,
        rgb: u32,
        clear_background: bool,
    ) {
        let index = byte.wrapping_sub(0x20) as usize;
        if index >= 96 {
            return;
        }
        let glyph = &FONT[index * FONT_HEIGHT..index * FONT_HEIGHT + FONT_HEIGHT];
        for (glyph_y, &bits) in glyph.iter().enumerate() {
            for glyph_x in 0..FONT_WIDTH {
                let lit = bits & (0x80 >> glyph_x) != 0;
                if lit || clear_background {
                    self.put_pixel(
                        origin_x + glyph_x,
                        origin_y + glyph_y,
                        if lit { rgb } else { 0 },
                    );
                }
            }
        }
    }

    fn draw_glyph(&self, byte: u8) {
        self.draw_glyph_at(
            self.origin_x + self.column * FONT_WIDTH,
            self.origin_y + self.row * FONT_HEIGHT,
            byte,
            self.color,
            true,
        );
    }

    fn scroll(&mut self) {
        if !self.enabled || self.rows == 0 || self.columns == 0 {
            return;
        }
        let bytes_per_pixel = self.bpp as usize / 8;
        let width = self.columns * FONT_WIDTH * bytes_per_pixel;
        let line_height = FONT_HEIGHT;
        for row in 0..(self.rows - 1) * line_height {
            let source = self.base
                + (self.origin_y + line_height + row) * self.pitch
                + self.origin_x * bytes_per_pixel;
            let destination =
                self.base + (self.origin_y + row) * self.pitch + self.origin_x * bytes_per_pixel;
            unsafe {
                ptr::copy(source as *const u8, destination as *mut u8, width);
            }
        }
        self.fill_rect(
            self.origin_x,
            self.origin_y + (self.rows - 1) * FONT_HEIGHT,
            self.columns * FONT_WIDTH,
            FONT_HEIGHT,
            0,
        );
    }

    fn newline(&mut self) {
        self.column = 0;
        self.row += 1;
        if self.row >= self.rows {
            self.scroll();
            self.row = self.rows.saturating_sub(1);
        }
    }

    pub fn begin_output(&mut self) {
        self.hide_cursor();
    }

    pub fn end_output(&mut self) {
        self.show_cursor();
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
                while self.column < next.min(self.columns) {
                    self.draw_glyph(b' ');
                    self.column += 1;
                }
            }
            0x08 => {
                if self.column > 0 {
                    self.column -= 1;
                    self.draw_glyph(b' ');
                }
            }
            byte if (0x20..0x7F).contains(&byte) => {
                if self.column >= self.columns {
                    self.newline();
                }
                self.draw_glyph(byte);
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
