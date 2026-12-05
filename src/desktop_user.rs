#![no_std]
#![no_main]

mod chess_ui;

use chess_ui::{
    ChessGame, BOARD_SIZE, BOARD_X, BOARD_Y, CHESS_HEIGHT, CHESS_WIDTH, LEVEL_BUTTON, NEW_BUTTON,
    SQUARE, STATUS_Y,
};
use core::arch::asm;
use core::cell::UnsafeCell;

const SYS_EXIT: u64 = 2;
const SYS_TICKS: u64 = 3;
const SYS_FB_INFO: u64 = 5;
const SYS_KEY: u64 = 6;
const SYS_MOUSE: u64 = 7;
const SYS_YIELD: u64 = 8;

const DESKTOP: u32 = 0x008080;
const WINDOW: u32 = 0xC0C0C0;
const LIGHT: u32 = 0xFFFFFF;
const MID: u32 = 0x808080;
const DARK: u32 = 0x404040;
const BLACK: u32 = 0x000000;
const TITLE_LEFT: u32 = 0x000080;
const TITLE_RIGHT: u32 = 0x1084D0;
const TITLE_TEXT: u32 = 0xFFFFFF;
const CLIENT: u32 = 0x000000;
const TERM_TEXT: u32 = 0xD8D8D8;
const GOLD: u32 = 0xFFC83D;

const FONT_WIDTH: usize = 8;
const FONT_HEIGHT: usize = 16;
const FONT: &[u8; 96 * FONT_HEIGHT] = include_bytes!("font8x16.bin");

const CURSOR_WIDTH: usize = 8;
const CURSOR_HEIGHT: usize = 12;
const CURSOR: [u8; CURSOR_HEIGHT] = [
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

const ABOUT_MAX_WIDTH: usize = 600;
const ABOUT_MAX_HEIGHT: usize = 400;
const ABOUT_MIN_WIDTH: usize = 300;
const ABOUT_MIN_HEIGHT: usize = 160;
const MENU_WIDTH: usize = 200;
const MENU_HEIGHT: usize = 228;
const SHADOW: usize = 3;

struct StaticCell<T>(UnsafeCell<T>);

unsafe impl<T> Sync for StaticCell<T> {}

impl<T> StaticCell<T> {
    const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    fn get(&self) -> *mut T {
        self.0.get()
    }
}

static ABOUT_SAVE: StaticCell<[u32; (ABOUT_MAX_WIDTH + SHADOW) * (ABOUT_MAX_HEIGHT + SHADOW)]> =
    StaticCell::new([0; (ABOUT_MAX_WIDTH + SHADOW) * (ABOUT_MAX_HEIGHT + SHADOW)]);
static MENU_SAVE: StaticCell<[u32; (MENU_WIDTH + SHADOW) * (MENU_HEIGHT + SHADOW)]> =
    StaticCell::new([0; (MENU_WIDTH + SHADOW) * (MENU_HEIGHT + SHADOW)]);

#[inline]
unsafe fn syscall(number: u64, a: u64, b: u64, c: u64) -> u64 {
    let mut result = number;
    asm!(
        "int $0x80",
        inlateout("rax") result,
        in("rdi") a,
        in("rsi") b,
        in("rdx") c,
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
    result
}

fn exit(code: u64) -> ! {
    unsafe {
        syscall(SYS_EXIT, code, 0, 0);
    }
    loop {
        core::hint::spin_loop();
    }
}

#[repr(C)]
struct FbInfo {
    base: u64,
    width: u32,
    height: u32,
    pitch: u32,
    bpp: u32,
}

#[repr(C)]
struct MouseInfo {
    dx: i32,
    dy: i32,
    buttons: u32,
    press_dx: i32,
    press_dy: i32,
    pressed: u32,
}

struct Screen {
    base: usize,
    width: usize,
    height: usize,
    pitch: usize,
    bpp: usize,
}

impl Screen {
    fn new(info: &FbInfo) -> Option<Self> {
        if !matches!(info.bpp, 16 | 24 | 32)
            || info.base == 0
            || info.width == 0
            || info.height == 0
        {
            return None;
        }
        Some(Self {
            base: info.base as usize,
            width: info.width as usize,
            height: info.height as usize,
            pitch: info.pitch as usize,
            bpp: info.bpp as usize,
        })
    }

    fn put(&self, x: usize, y: usize, color: u32) {
        if x >= self.width || y >= self.height {
            return;
        }
        let address = self.base + y * self.pitch + x * (self.bpp / 8);
        unsafe {
            match self.bpp {
                32 => (address as *mut u32).write_volatile(color),
                24 => {
                    let target = address as *mut u8;
                    target.write_volatile(color as u8);
                    target.add(1).write_volatile((color >> 8) as u8);
                    target.add(2).write_volatile((color >> 16) as u8);
                }
                16 => {
                    let value = ((color >> 19) & 0x1F) << 11
                        | ((color >> 10) & 0x3F) << 5
                        | ((color >> 3) & 0x1F);
                    (address as *mut u16).write_volatile(value as u16);
                }
                _ => {}
            }
        }
    }

    fn read_pixel(&self, x: usize, y: usize) -> u32 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        let address = self.base + y * self.pitch + x * (self.bpp / 8);
        unsafe {
            match self.bpp {
                32 => (address as *const u32).read_volatile(),
                24 => {
                    let source = address as *const u8;
                    source.read_volatile() as u32
                        | (source.add(1).read_volatile() as u32) << 8
                        | (source.add(2).read_volatile() as u32) << 16
                }
                16 => {
                    let value = (address as *const u16).read_volatile() as u32;
                    ((value >> 11) & 0x1F) << 19
                        | ((value >> 5) & 0x3F) << 10
                        | (value & 0x1F) << 3
                }
                _ => 0,
            }
        }
    }

    fn write_pixel(&self, x: usize, y: usize, color: u32) {
        self.put(x, y, color);
    }

    fn fill(&self, x: usize, y: usize, width: usize, height: usize, color: u32) {
        if x >= self.width || y >= self.height {
            return;
        }
        let end_x = (x + width).min(self.width);
        let end_y = (y + height).min(self.height);
        let pixels = end_x.saturating_sub(x);
        if pixels == 0 {
            return;
        }
        let bytes = self.bpp / 8;
        if self.bpp == 24 && color == 0 {
            for py in y..end_y {
                let address = self.base + py * self.pitch + x * bytes;
                unsafe {
                    core::ptr::write_bytes(address as *mut u8, 0, pixels * bytes);
                }
            }
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
            return;
        }
        for py in y..end_y {
            let address = self.base + py * self.pitch + x * bytes;
            unsafe {
                match self.bpp {
                    32 => {
                        let target = address as *mut u32;
                        for index in 0..pixels {
                            target.add(index).write_volatile(color);
                        }
                    }
                    24 => {
                        let target = address as *mut u8;
                        for index in 0..pixels {
                            let offset = index * 3;
                            target.add(offset).write_volatile(color as u8);
                            target.add(offset + 1).write_volatile((color >> 8) as u8);
                            target.add(offset + 2).write_volatile((color >> 16) as u8);
                        }
                    }
                    16 => {
                        let value = ((color >> 19) & 0x1F) << 11
                            | ((color >> 10) & 0x3F) << 5
                            | ((color >> 3) & 0x1F);
                        let target = address as *mut u16;
                        for index in 0..pixels {
                            target.add(index).write_volatile(value as u16);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn text(&self, x: usize, y: usize, text: &[u8], color: u32) {
        let mut cursor = x;
        for &byte in text {
            if byte == b'\n' {
                break;
            }
            self.glyph(cursor, y, byte, color);
            cursor += FONT_WIDTH;
        }
    }

    fn glyph(&self, x: usize, y: usize, byte: u8, color: u32) {
        let index = byte.wrapping_sub(0x20) as usize;
        if index >= 96 {
            return;
        }
        let glyph = &FONT[index * FONT_HEIGHT..index * FONT_HEIGHT + FONT_HEIGHT];
        for (row, &bits) in glyph.iter().enumerate() {
            for column in 0..FONT_WIDTH {
                if bits & (0x80 >> column) != 0 {
                    self.put(x + column, y + row, color);
                }
            }
        }
    }

    fn bevel(&self, x: usize, y: usize, width: usize, height: usize, face: u32, raised: bool) {
        self.fill(x, y, width, height, face);
        let (top_left, bottom_right) = if raised { (LIGHT, DARK) } else { (DARK, LIGHT) };
        self.fill(x, y, width, 1, top_left);
        self.fill(x, y, 1, height, top_left);
        self.fill(x, y + height - 1, width, 1, bottom_right);
        self.fill(x + width - 1, y, 1, height, bottom_right);
        if width > 2 && height > 2 {
            self.fill(x + 1, y + 1, width - 2, 1, MID);
            self.fill(x + 1, y + 1, 1, height - 2, MID);
            self.fill(x + 1, y + height - 2, width - 2, 1, MID);
            self.fill(x + width - 2, y + 1, 1, height - 2, MID);
        }
    }

    fn save(&self, x: usize, y: usize, width: usize, height: usize, out: &mut [u32]) {
        for row in 0..height {
            for column in 0..width {
                let index = row * width + column;
                if index < out.len() {
                    out[index] = self.read_pixel(x + column, y + row);
                }
            }
        }
    }

    fn restore(&self, x: usize, y: usize, width: usize, height: usize, data: &[u32]) {
        for row in 0..height {
            for column in 0..width {
                let index = row * width + column;
                if index < data.len() {
                    self.write_pixel(x + column, y + row, data[index]);
                }
            }
        }
    }
}

struct Cursor {
    x: usize,
    y: usize,
    saved: [u32; CURSOR_WIDTH * CURSOR_HEIGHT],
    visible: bool,
}

impl Cursor {
    fn new(x: usize, y: usize) -> Self {
        Self {
            x,
            y,
            saved: [0; CURSOR_WIDTH * CURSOR_HEIGHT],
            visible: false,
        }
    }

    fn hide(&mut self, screen: &Screen) {
        if !self.visible {
            return;
        }
        for y in 0..CURSOR_HEIGHT {
            for x in 0..CURSOR_WIDTH {
                let index = y * CURSOR_WIDTH + x;
                screen.put(self.x + x, self.y + y, self.saved[index]);
            }
        }
        self.visible = false;
    }

    fn show(&mut self, screen: &Screen) {
        if self.visible {
            return;
        }
        for y in 0..CURSOR_HEIGHT {
            for x in 0..CURSOR_WIDTH {
                let index = y * CURSOR_WIDTH + x;
                self.saved[index] = screen.read_pixel(self.x + x, self.y + y);
            }
        }
        for y in 0..CURSOR_HEIGHT {
            for x in 0..CURSOR_WIDTH {
                if CURSOR[y] & (0x80 >> x) != 0 {
                    screen.put(self.x + x, self.y + y, 0x00FFFFFF);
                }
            }
        }
        self.visible = true;
    }

    fn move_to(&mut self, screen: &Screen, x: i32, y: i32) {
        self.hide(screen);
        self.x = x.clamp(0, screen.width.saturating_sub(CURSOR_WIDTH) as i32) as usize;
        self.y = y.clamp(0, screen.height.saturating_sub(CURSOR_HEIGHT) as i32) as usize;
        self.show(screen);
    }
}

struct TextLog {
    lines: [[u8; 64]; 8],
    lengths: [usize; 8],
    count: usize,
}

impl TextLog {
    fn new() -> Self {
        Self {
            lines: [[0; 64]; 8],
            lengths: [0; 8],
            count: 0,
        }
    }

    fn push(&mut self, text: &[u8]) {
        if self.count == 8 {
            for index in 1..8 {
                self.lines[index - 1] = self.lines[index];
                self.lengths[index - 1] = self.lengths[index];
            }
            self.count = 7;
        }
        let length = text.len().min(63);
        self.lines[self.count][..length].copy_from_slice(&text[..length]);
        self.lengths[self.count] = length;
        self.count += 1;
    }

    fn clear(&mut self) {
        self.count = 0;
    }
}

struct About {
    visible: bool,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    dragging: bool,
    resizing: bool,
    grab_x: usize,
    grab_y: usize,
}

impl About {
    fn new() -> Self {
        Self {
            visible: false,
            x: 0,
            y: 0,
            width: 380,
            height: 230,
            dragging: false,
            resizing: false,
            grab_x: 0,
            grab_y: 0,
        }
    }
}

struct TerminalWindow {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    dragging: bool,
    resizing: bool,
    grab_x: usize,
    grab_y: usize,
}

struct ChessWindow {
    visible: bool,
    x: usize,
    y: usize,
    dragging: bool,
    grab_x: usize,
    grab_y: usize,
    game: ChessGame,
}

struct Menu {
    visible: bool,
    x: usize,
    y: usize,
}

struct Desktop {
    screen: Screen,
    cursor: Cursor,
    log: TextLog,
    line: [u8; 64],
    line_length: usize,
    terminal: TerminalWindow,
    about: About,
    chess: ChessWindow,
    menu: Menu,
    last_buttons: u8,
    last_second: u64,
    last_blink: u64,
    cursor_blink: bool,
}

impl Desktop {
    fn new(screen: Screen) -> Self {
        let cursor_x = screen.width / 2;
        let cursor_y = screen.height / 2;
        let terminal_width = screen.width.saturating_sub(160).min(900);
        let terminal_height = screen.height.saturating_sub(140).min(560);
        let chess_x = screen.width.saturating_sub(CHESS_WIDTH) / 2;
        let terminal = TerminalWindow {
            x: (screen.width.saturating_sub(terminal_width)) / 2,
            y: 20,
            width: terminal_width,
            height: terminal_height,
            dragging: false,
            resizing: false,
            grab_x: 0,
            grab_y: 0,
        };
        Self {
            screen,
            cursor: Cursor::new(cursor_x, cursor_y),
            log: TextLog::new(),
            line: [0; 64],
            line_length: 0,
            terminal,
            about: About::new(),
            chess: ChessWindow {
                visible: false,
                x: chess_x,
                y: 60,
                dragging: false,
                grab_x: 0,
                grab_y: 0,
                game: ChessGame::new(),
            },
            menu: Menu {
                visible: false,
                x: 4,
                y: 0,
            },
            last_buttons: 0,
            last_second: u64::MAX,
            last_blink: 0,
            cursor_blink: true,
        }
    }

    fn run(&mut self) -> ! {
        self.draw_desktop();
        self.log
            .push(b"larper desktop booted in ring 3.");
        self.log.push(b"type help, about, clear, or exit.");
        self.redraw_terminal();
        self.draw_taskbar();
        self.cursor.show(&self.screen);

        loop {
            let ticks = unsafe { syscall(SYS_TICKS, 0, 0, 0) };
            if ticks / 100 != self.last_second {
                self.last_second = ticks / 100;
                self.cursor.hide(&self.screen);
                self.draw_taskbar();
                self.cursor.show(&self.screen);
            }
            if ticks / 50 != self.last_blink {
                self.last_blink = ticks / 50;
                self.cursor_blink = !self.cursor_blink;
                if !self.chess.visible && !self.about.visible && !self.menu.visible {
                    self.draw_terminal_cursor();
                }
            }

            let key = unsafe { syscall(SYS_KEY, 0, 0, 0) };
            if key != u64::MAX {
                self.handle_key(key as u8);
            }

            let mut mouse = MouseInfo {
                dx: 0,
                dy: 0,
                buttons: 0,
                press_dx: 0,
                press_dy: 0,
                pressed: 0,
            };
            let status = unsafe {
                syscall(
                    SYS_MOUSE,
                    &mut mouse as *mut MouseInfo as u64,
                    0,
                    0,
                )
            };
            if status != u64::MAX {
                self.handle_mouse(
                    mouse.dx,
                    mouse.dy,
                    mouse.buttons as u8,
                    mouse.press_dx,
                    mouse.press_dy,
                    mouse.pressed != 0,
                );
            }

            unsafe {
                syscall(SYS_YIELD, 0, 0, 0);
            }
        }
    }

    fn handle_key(&mut self, key: u8) {
        if key == 0x1B {
            if self.menu.visible {
                self.close_menu();
            } else if self.about.visible {
                self.hide_about();
            } else if self.chess.visible {
                self.hide_chess();
            }
            return;
        }
        if self.menu.visible || self.about.visible || self.chess.visible {
            if self.chess.visible {
                match key {
                    b'n' | b'N' => {
                        self.chess.game.reset();
                        self.redraw_chess();
                    }
                    b'l' | b'L' => {
                        self.chess.game.next_level();
                        self.redraw_chess();
                    }
                    _ => {}
                }
            }
            return;
        }
        match key {
            0x0D | 0x0A => {
                self.cursor.hide(&self.screen);
                let mut command = [0u8; 64];
                let length = self.line_length;
                command[..length].copy_from_slice(&self.line[..length]);
                self.line_length = 0;
                self.clear_input_row();
                self.execute_line(&command[..length]);
                if !self.about.visible && !self.menu.visible && !self.chess.visible {
                    self.redraw_terminal();
                }
                self.cursor.show(&self.screen);
            }
            0x08 | 0x7F => {
                if self.line_length > 0 {
                    self.line_length -= 1;
                    self.redraw_input_line();
                }
            }
            byte if (0x20..0x7F).contains(&byte) && self.line_length + 1 < self.line.len() => {
                self.line[self.line_length] = byte;
                self.line_length += 1;
                self.redraw_input_line();
            }
            _ => {}
        }
    }

    fn execute_line(&mut self, line: &[u8]) {
        if line == b"help" {
            self.log.push(b"help  echo  start  chess  about  clear  exit");
        } else if line == b"clear" {
            self.log.clear();
        } else if line == b"exit" {
            unsafe { syscall(SYS_EXIT, 0, 0, 0) };
        } else if line == b"about" {
            self.open_about();
        } else if line == b"chess" {
            self.open_chess();
        } else if line == b"start" {
            self.open_menu();
        } else if let Some(text) = line.strip_prefix(b"echo ") {
            self.log.push(text);
        } else if !line.is_empty() {
            self.log.push(b"unknown command");
        }
    }

    fn handle_mouse(
        &mut self,
        dx: i32,
        dy: i32,
        buttons: u8,
        press_dx: i32,
        press_dy: i32,
        pressed: bool,
    ) {
        let left = buttons & 0x01 != 0;
        if pressed || (left && self.last_buttons & 0x01 == 0) {
            let press_x = if pressed {
                (self.cursor.x as i32 + press_dx)
                    .clamp(0, self.screen.width.saturating_sub(1) as i32) as usize
            } else {
                self.cursor.x
            };
            let press_y = if pressed {
                (self.cursor.y as i32 + press_dy)
                    .clamp(0, self.screen.height.saturating_sub(1) as i32) as usize
            } else {
                self.cursor.y
            };
            let mut hit = self.press_at(press_x, press_y);
            if !hit && !pressed && (dx != 0 || dy != 0) {
                let new_x = (self.cursor.x as i32 + dx)
                    .clamp(0, self.screen.width.saturating_sub(1) as i32)
                    as usize;
                let new_y = (self.cursor.y as i32 + dy)
                    .clamp(0, self.screen.height.saturating_sub(1) as i32)
                    as usize;
                hit = self.press_at(new_x, new_y);
            }
            let _ = hit;
        }

        if dx != 0 || dy != 0 {
            let nx = self.cursor.x as i32 + dx;
            let ny = self.cursor.y as i32 + dy;
            self.cursor.move_to(&self.screen, nx, ny);
        }

        if !left {
            self.about.dragging = false;
            self.about.resizing = false;
            self.chess.dragging = false;
            self.terminal.dragging = false;
            self.terminal.resizing = false;
        }

        if self.terminal.dragging && left {
            let x = self.cursor.x.saturating_sub(self.terminal.grab_x);
            let y = self.cursor.y.saturating_sub(self.terminal.grab_y);
            self.move_terminal(x, y);
        }
        if self.terminal.resizing && left {
            let width = self.cursor.x.saturating_sub(self.terminal.x) + 4;
            let height = self.cursor.y.saturating_sub(self.terminal.y) + 4;
            self.resize_terminal(width, height);
        }
        if self.about.dragging && left {
            let x = self.cursor.x.saturating_sub(self.about.grab_x);
            let y = self.cursor.y.saturating_sub(self.about.grab_y);
            self.move_about(x, y);
        }
        if self.about.resizing && left {
            let width = self.cursor.x.saturating_sub(self.about.x) + 4;
            let height = self.cursor.y.saturating_sub(self.about.y) + 4;
            self.resize_about(width, height);
        }
        if self.chess.dragging && left {
            let x = self.cursor.x.saturating_sub(self.chess.grab_x);
            let y = self.cursor.y.saturating_sub(self.chess.grab_y);
            self.move_chess(x, y);
        }

        self.last_buttons = buttons;
    }

    fn press_at(&mut self, x: usize, y: usize) -> bool {
        if self.menu.visible {
            if inside(x, y, self.menu.x, self.menu.y, MENU_WIDTH, MENU_HEIGHT) {
                if y >= self.menu.y + 52 && y < self.menu.y + 76 {
                    self.close_menu();
                } else if y >= self.menu.y + 100 && y < self.menu.y + 124 {
                    self.close_menu();
                    self.open_chess();
                } else if y >= self.menu.y + 148 && y < self.menu.y + 172 {
                    self.close_menu();
                    self.open_about();
                } else if y >= self.menu.y + 196 && y < self.menu.y + 220 {
                    unsafe { syscall(SYS_EXIT, 0, 0, 0) };
                }
            } else {
                self.close_menu();
            }
            return true;
        }

        if inside(x, y, 4, self.screen.height - 32 + 4, 62, 24) {
            self.open_menu();
            return true;
        }

        if self.chess.visible {
            if inside(
                x,
                y,
                self.chess.x + CHESS_WIDTH - 24,
                self.chess.y + 5,
                16,
                14,
            ) {
                self.hide_chess();
                return true;
            }
            if inside(x, y, self.chess.x, self.chess.y, CHESS_WIDTH, 24) {
                self.chess.dragging = true;
                self.chess.grab_x = x.saturating_sub(self.chess.x);
                self.chess.grab_y = y.saturating_sub(self.chess.y);
                return true;
            }
            if inside(x, y, self.chess.x, self.chess.y, CHESS_WIDTH, CHESS_HEIGHT) {
                self.chess_click(x, y);
                return true;
            }
            return true;
        }

        if inside(x, y, 4, 216, 72, 52) {
            self.open_chess();
            return true;
        }

        if self.about.visible
            && inside(
                x,
                y,
                self.about.x + self.about.width - 24,
                self.about.y + 5,
                16,
                14,
            )
        {
            self.hide_about();
            return true;
        }
        if self.about.visible
            && inside(
                x,
                y,
                self.about.x + self.about.width - 18,
                self.about.y + self.about.height - 18,
                18,
                18,
            )
        {
            self.about.resizing = true;
            return true;
        }
        if self.about.visible && inside(x, y, self.about.x, self.about.y, self.about.width, 24) {
            self.about.dragging = true;
            self.about.grab_x = x.saturating_sub(self.about.x);
            self.about.grab_y = y.saturating_sub(self.about.y);
            return true;
        }

        if inside(
            x,
            y,
            self.terminal.x + self.terminal.width - 24,
            self.terminal.y + 5,
            16,
            14,
        ) {
            unsafe { syscall(SYS_EXIT, 0, 0, 0) };
        }
        if inside(x, y, self.terminal.x, self.terminal.y, self.terminal.width, 26) {
            self.terminal.dragging = true;
            self.terminal.grab_x = x.saturating_sub(self.terminal.x);
            self.terminal.grab_y = y.saturating_sub(self.terminal.y);
            return true;
        }
        if inside(
            x,
            y,
            self.terminal.x + self.terminal.width - 18,
            self.terminal.y + self.terminal.height - 18,
            18,
            18,
        ) {
            self.terminal.resizing = true;
            return true;
        }
        false
    }

    fn move_terminal(&mut self, x: usize, y: usize) {
        let max_x = self.screen.width.saturating_sub(self.terminal.width + 8);
        let max_y = self
            .screen
            .height
            .saturating_sub(32 + self.terminal.height + 8);
        let x = x.min(max_x).max(8);
        let y = y.min(max_y).max(8);
        if x == self.terminal.x && y == self.terminal.y {
            return;
        }
        self.cursor.hide(&self.screen);
        self.terminal.x = x;
        self.terminal.y = y;
        self.draw_desktop();
        self.redraw_terminal();
        self.cursor.show(&self.screen);
    }

    fn resize_terminal(&mut self, width: usize, height: usize) {
        let max_width = self
            .screen
            .width
            .saturating_sub(self.terminal.x + 8);
        let max_height = self
            .screen
            .height
            .saturating_sub(32 + self.terminal.y + 8);
        let width = width.clamp(420, max_width.max(420));
        let height = height.clamp(220, max_height.max(220));
        if width == self.terminal.width && height == self.terminal.height {
            return;
        }
        self.cursor.hide(&self.screen);
        self.terminal.width = width;
        self.terminal.height = height;
        self.draw_desktop();
        self.redraw_terminal();
        self.cursor.show(&self.screen);
    }

    fn draw_chess_window(&self) {
        if !self.chess.visible {
            return;
        }
        let screen = &self.screen;
        let x = self.chess.x;
        let y = self.chess.y;
        screen.fill(x + 3, y + 3, CHESS_WIDTH, CHESS_HEIGHT, 0x005050);
        screen.bevel(x, y, CHESS_WIDTH, CHESS_HEIGHT, WINDOW, true);
        for px in 0..CHESS_WIDTH.saturating_sub(6) {
            let t = ((px * 255) / CHESS_WIDTH.max(1)) as u32;
            let r = lerp((TITLE_LEFT >> 16) & 0xFF, (TITLE_RIGHT >> 16) & 0xFF, t);
            let g = lerp((TITLE_LEFT >> 8) & 0xFF, (TITLE_RIGHT >> 8) & 0xFF, t);
            let b = lerp(TITLE_LEFT & 0xFF, TITLE_RIGHT & 0xFF, t);
            screen.fill(x + 3 + px, y + 3, 1, 22, (r << 16) | (g << 8) | b);
        }
        screen.fill(x + 6, y + 7, 12, 12, BLACK);
        screen.fill(x + 8, y + 9, 8, 8, GOLD);
        screen.fill(x + 8, y + 9, 4, 4, 0x000080);
        screen.fill(x + 12, y + 13, 4, 4, 0x000080);
        screen.text(x + 24, y + 5, b"larper chess", TITLE_TEXT);
        screen.bevel(x + CHESS_WIDTH - 24, y + 5, 16, 14, WINDOW, true);
        screen.text(x + CHESS_WIDTH - 20, y + 3, b"x", BLACK);

        let (nx, ny, nw, nh) = NEW_BUTTON;
        screen.bevel(x + nx, y + ny, nw, nh, WINDOW, true);
        screen.text(x + nx + 8, y + ny + 3, b"New", BLACK);
        let (lx, ly, lw, lh) = LEVEL_BUTTON;
        screen.bevel(x + lx, y + ly, lw, lh, WINDOW, true);
        screen.text(x + lx + 3, y + ly + 3, b"Level", BLACK);
        let mut level = [0u8; 1];
        level[0] = b'0' + self.chess.game.level();
        screen.text(x + lx + lw + 8, y + ly + 3, &level, BLACK);

        self.chess
            .game
            .draw(screen, x + BOARD_X, y + BOARD_Y);
        screen.text(x + 10, y + STATUS_Y, self.chess.game.status(), BLACK);
    }

    fn repaint_with_chess(&mut self) {
        self.cursor.hide(&self.screen);
        self.draw_desktop();
        self.redraw_terminal();
        self.draw_chess_window();
        self.cursor.hide(&self.screen);
        self.cursor.show(&self.screen);
    }

    fn open_chess(&mut self) {
        if self.chess.visible {
            return;
        }
        if self.about.visible {
            self.hide_about();
        }
        if self.menu.visible {
            self.close_menu();
        }
        self.chess.visible = true;
        let max_x = self
            .screen
            .width
            .saturating_sub(CHESS_WIDTH + 8);
        let max_y = self
            .screen
            .height
            .saturating_sub(32 + CHESS_HEIGHT + 8);
        self.chess.x = self.chess.x.min(max_x).max(8);
        self.chess.y = self.chess.y.min(max_y).max(8);
        self.repaint_with_chess();
    }

    fn hide_chess(&mut self) {
        if !self.chess.visible {
            return;
        }
        self.chess.visible = false;
        self.cursor.hide(&self.screen);
        self.draw_desktop();
        self.redraw_terminal();
        self.cursor.hide(&self.screen);
        self.cursor.show(&self.screen);
    }

    fn redraw_chess(&mut self) {
        self.cursor.hide(&self.screen);
        self.draw_chess_window();
        self.cursor.show(&self.screen);
    }

    fn move_chess(&mut self, x: usize, y: usize) {
        let max_x = self
            .screen
            .width
            .saturating_sub(CHESS_WIDTH + 8);
        let max_y = self
            .screen
            .height
            .saturating_sub(32 + CHESS_HEIGHT + 8);
        let x = x.min(max_x).max(8);
        let y = y.min(max_y).max(8);
        if x == self.chess.x && y == self.chess.y {
            return;
        }
        self.chess.x = x;
        self.chess.y = y;
        self.repaint_with_chess();
    }

    fn chess_click(&mut self, x: usize, y: usize) {
        let local_x = x.saturating_sub(self.chess.x);
        let local_y = y.saturating_sub(self.chess.y);
        let (nx, ny, nw, nh) = NEW_BUTTON;
        if inside(local_x, local_y, nx, ny, nw, nh) {
            self.chess.game.reset();
            self.redraw_chess();
            return;
        }
        let (lx, ly, lw, lh) = LEVEL_BUTTON;
        if inside(local_x, local_y, lx, ly, lw, lh) {
            self.chess.game.next_level();
            self.redraw_chess();
            return;
        }
        if local_x >= BOARD_X
            && local_x < BOARD_X + BOARD_SIZE
            && local_y >= BOARD_Y
            && local_y < BOARD_Y + BOARD_SIZE
        {
            let column = (local_x - BOARD_X) / SQUARE;
            let row = (local_y - BOARD_Y) / SQUARE;
            let square = (row * 8 + column) as u8;
            if self.chess.game.click(square) {
                self.redraw_chess();
            }
        }
    }

    fn draw_desktop(&mut self) {
        self.cursor.hide(&self.screen);
        self.screen.fill(0, 0, self.screen.width, self.screen.height, DESKTOP);
        self.draw_icons();
        self.draw_terminal_frame();
        self.draw_taskbar();
        self.cursor.show(&self.screen);
    }

    fn draw_icons(&mut self) {
        let screen = &self.screen;
        screen.fill(8, 16, 32, 24, 0xD8D8D8);
        screen.fill(11, 19, 26, 16, DESKTOP);
        screen.fill(8, 40, 32, 8, WINDOW);
        screen.text(0, 54, b"My Computer", LIGHT);
        screen.fill(12, 90, 22, 24, 0xD8D8D8);
        screen.fill(8, 84, 30, 6, WINDOW);
        screen.text(4, 120, b"Recycle Bin", LIGHT);
        screen.fill(8, 156, 32, 24, WINDOW);
        screen.fill(10, 159, 28, 18, BLACK);
        screen.text(12, 186, b"Terminal", LIGHT);
        screen.fill(8, 222, 32, 24, WINDOW);
        screen.fill(10, 224, 28, 20, 0xF0D9B5);
        for row in 0..4 {
            for column in 0..4 {
                if (row + column) % 2 == 0 {
                    screen.fill(10 + column * 7, 224 + row * 5, 7, 5, DARK);
                }
            }
        }
        screen.fill(20, 230, 8, 10, GOLD);
        screen.text(12, 252, b"Chess", LIGHT);
    }

    fn draw_terminal_frame(&mut self) {
        let screen = &self.screen;
        let x = self.terminal.x;
        let y = self.terminal.y;
        let width = self.terminal.width;
        let height = self.terminal.height;
        screen.fill(x + 3, y + 3, width, height, 0x005050);
        screen.bevel(x, y, width, height, WINDOW, true);
        for px in 0..width.saturating_sub(6) {
            let t = ((px * 255) / width.max(1)) as u32;
            let r = lerp((TITLE_LEFT >> 16) & 0xFF, (TITLE_RIGHT >> 16) & 0xFF, t);
            let g = lerp((TITLE_LEFT >> 8) & 0xFF, (TITLE_RIGHT >> 8) & 0xFF, t);
            let b = lerp(TITLE_LEFT & 0xFF, TITLE_RIGHT & 0xFF, t);
            screen.fill(x + 3 + px, y + 3, 1, 22, (r << 16) | (g << 8) | b);
        }
        screen.fill(x + 6, y + 7, 12, 12, BLACK);
        screen.fill(x + 8, y + 9, 8, 8, 0x00A8A8);
        screen.text(x + 24, y + 5, b"larper terminal", TITLE_TEXT);
        screen.bevel(x + width - 24, y + 5, 16, 14, WINDOW, true);
        screen.text(x + width - 20, y + 3, b"x", BLACK);
        screen.fill(x + 3, y + 26, width - 6, 20, WINDOW);
        screen.text(x + 10, y + 28, b"File   Edit   View   Help", BLACK);
        let client_x = x + 6;
        let client_y = y + 48;
        let client_width = width - 12;
        let client_height = height - 56;
        screen.bevel(client_x, client_y, client_width, client_height, CLIENT, false);
        screen.fill(client_x + 3, client_y + 3, client_width - 6, client_height - 6, CLIENT);
        for offset in 0..12 {
            screen.fill(x + width - 18 + offset, y + height - 18 + offset, 2, 2, DARK);
            screen.fill(x + width - 16 + offset, y + height - 18 + offset, 2, 2, LIGHT);
        }
    }

    fn terminal_bounds(&self) -> (usize, usize, usize, usize) {
        (
            self.terminal.x + 16,
            self.terminal.y + 56,
            self.terminal.width.saturating_sub(32),
            self.terminal.height.saturating_sub(64),
        )
    }

    fn redraw_terminal(&mut self) {
        self.cursor.hide(&self.screen);
        let (x, y, width, height) = self.terminal_bounds();
        self.screen.fill(x, y, width, height, CLIENT);
        let columns = width / FONT_WIDTH;
        let rows = height / FONT_HEIGHT;
        for index in 0..self.log.count.min(rows.saturating_sub(2)) {
            let line = &self.log.lines[index][..self.log.lengths[index]];
            self.screen.text(x, y + index * FONT_HEIGHT, line, TERM_TEXT);
        }
        let input_y = y + rows.saturating_sub(1) * FONT_HEIGHT;
        self.draw_input_line(x, input_y, columns);
        self.draw_terminal_cursor();
        self.cursor.show(&self.screen);
    }

    fn redraw_input_line(&mut self) {
        self.cursor.hide(&self.screen);
        let (x, y, width, _) = self.terminal_bounds();
        let rows = self.terminal.height.saturating_sub(64) / FONT_HEIGHT;
        let input_y = y + rows.saturating_sub(1) * FONT_HEIGHT;
        self.screen.fill(x, input_y, width, FONT_HEIGHT, CLIENT);
        self.draw_input_line(x, input_y, width / FONT_WIDTH);
        self.draw_terminal_cursor();
        self.cursor.show(&self.screen);
    }

    fn clear_input_row(&mut self) {
        let (x, y, width, _) = self.terminal_bounds();
        let rows = self.terminal.height.saturating_sub(64) / FONT_HEIGHT;
        let input_y = y + rows.saturating_sub(1) * FONT_HEIGHT;
        self.screen.fill(x, input_y, width, FONT_HEIGHT, CLIENT);
    }

    fn draw_input_line(&self, x: usize, y: usize, columns: usize) {
        self.screen.text(x, y, b"larper> ", TERM_TEXT);
        let visible = self
            .line_length
            .min(columns.saturating_sub(8));
        self.screen
            .text(x + 8 * FONT_WIDTH, y, &self.line[..visible], TERM_TEXT);
    }

    fn draw_terminal_cursor(&mut self) {
        let (x, y, width, height) = self.terminal_bounds();
        let columns = width / FONT_WIDTH;
        let rows = height / FONT_HEIGHT;
        let input_y = y + rows.saturating_sub(1) * FONT_HEIGHT;
        let input_x = x + (8 + self.line_length).min(columns.saturating_sub(1)) * FONT_WIDTH;
        self.screen.fill(input_x, input_y, FONT_WIDTH, FONT_HEIGHT, CLIENT);
        let text: &[u8] = if self.cursor_blink { b"_" } else { b"" };
        self.screen.text(input_x, input_y, text, TERM_TEXT);
    }

    fn draw_taskbar(&mut self) {
        let screen = &self.screen;
        let y = screen.height - 32;
        screen.fill(0, y, screen.width, 32, WINDOW);
        screen.fill(0, y, screen.width, 1, LIGHT);
        screen.fill(0, y + 31, screen.width, 1, DARK);
        screen.bevel(4, y + 4, 62, 24, WINDOW, true);
        screen.fill(8, y + 8, 14, 14, GOLD);
        screen.fill(11, y + 11, 8, 8, 0x000080);
        screen.text(26, y + 8, b"Start", BLACK);
        screen.bevel(72, y + 4, 154, 24, WINDOW, false);
        screen.fill(78, y + 9, 12, 12, BLACK);
        screen.fill(80, y + 11, 8, 8, 0x00A8A8);
        screen.text(96, y + 8, b"larper terminal", BLACK);
        let ticks = unsafe { syscall(SYS_TICKS, 0, 0, 0) } / 100;
        let clock_x = screen.width - 66;
        screen.bevel(clock_x, y + 4, 62, 24, WINDOW, false);
        let mut clock = [0u8; 5];
        clock[0] = b'0' + ((ticks / 60) / 10 % 10) as u8;
        clock[1] = b'0' + ((ticks / 60) % 10) as u8;
        clock[2] = b':';
        clock[3] = b'0' + ((ticks % 60) / 10) as u8;
        clock[4] = b'0' + (ticks % 60 % 10) as u8;
        screen.text(clock_x + 10, y + 8, &clock, BLACK);
    }

    fn open_menu(&mut self) {
        if self.menu.visible {
            return;
        }
        self.cursor.hide(&self.screen);
        self.menu.x = 4;
        self.menu.y = self.screen.height - 32 - MENU_HEIGHT;
        self.menu.visible = true;
        self.screen.save(
            self.menu.x,
            self.menu.y,
            MENU_WIDTH + SHADOW,
            MENU_HEIGHT + SHADOW,
            unsafe { &mut *MENU_SAVE.get() },
        );
        self.draw_menu();
        self.cursor.show(&self.screen);
    }

    fn close_menu(&mut self) {
        if !self.menu.visible {
            return;
        }
        self.cursor.hide(&self.screen);
        self.screen.restore(
            self.menu.x,
            self.menu.y,
            MENU_WIDTH + SHADOW,
            MENU_HEIGHT + SHADOW,
            unsafe { &*MENU_SAVE.get() },
        );
        self.menu.visible = false;
        if !self.about.visible && !self.chess.visible {
            self.redraw_terminal();
        }
        self.cursor.show(&self.screen);
    }

    fn draw_menu(&mut self) {
        let screen = &self.screen;
        let x = self.menu.x;
        let y = self.menu.y;
        screen.fill(x + 3, y + 3, MENU_WIDTH, MENU_HEIGHT, 0x005050);
        screen.bevel(x, y, MENU_WIDTH, MENU_HEIGHT, WINDOW, true);
        screen.fill(x + 3, y + 3, 24, MENU_HEIGHT - 6, 0x000080);
        for (index, letter) in b"larper".iter().enumerate() {
            screen.glyph(x + 8, y + 22 + index * FONT_HEIGHT, *letter, 0xFFFFFF);
        }
        screen.text(x + 34, y + 52, b"Larper terminal", BLACK);
        screen.text(x + 34, y + 100, b"Chess", BLACK);
        screen.text(x + 34, y + 148, b"About larper", BLACK);
        screen.text(x + 34, y + 196, b"Exit to kernel", BLACK);
        screen.fill(x + 34, y + 76, MENU_WIDTH - 42, 1, MID);
        screen.fill(x + 34, y + 124, MENU_WIDTH - 42, 1, MID);
        screen.fill(x + 34, y + 172, MENU_WIDTH - 42, 1, MID);
    }

    fn open_about(&mut self) {
        if self.about.visible {
            return;
        }
        if self.chess.visible {
            self.hide_chess();
        }
        self.cursor.hide(&self.screen);
        self.about.x = (self.screen.width.saturating_sub(self.about.width)) / 2;
        self.about.y = (self.screen.height.saturating_sub(self.about.height)) / 2;
        self.about.visible = true;
        self.screen.save(
            self.about.x,
            self.about.y,
            self.about.width + SHADOW,
            self.about.height + SHADOW,
            unsafe { &mut *ABOUT_SAVE.get() },
        );
        self.draw_about();
        self.cursor.show(&self.screen);
    }

    fn hide_about(&mut self) {
        if !self.about.visible {
            return;
        }
        self.cursor.hide(&self.screen);
        self.screen.restore(
            self.about.x,
            self.about.y,
            self.about.width + SHADOW,
            self.about.height + SHADOW,
            unsafe { &*ABOUT_SAVE.get() },
        );
        self.about.visible = false;
        if !self.menu.visible && !self.chess.visible {
            self.redraw_terminal();
        }
        self.cursor.show(&self.screen);
    }

    fn move_about(&mut self, x: usize, y: usize) {
        if !self.about.visible {
            return;
        }
        let max_x = self
            .screen
            .width
            .saturating_sub(self.about.width + SHADOW + 8);
        let max_y = self
            .screen
            .height
            .saturating_sub(32 + self.about.height + SHADOW + 8);
        let x = x.min(max_x).max(8);
        let y = y.min(max_y).max(8);
        if self.about.x == x && self.about.y == y {
            return;
        }
        self.cursor.hide(&self.screen);
        self.screen.restore(
            self.about.x,
            self.about.y,
            self.about.width + SHADOW,
            self.about.height + SHADOW,
            unsafe { &*ABOUT_SAVE.get() },
        );
        self.about.x = x;
        self.about.y = y;
        self.screen.save(
            self.about.x,
            self.about.y,
            self.about.width + SHADOW,
            self.about.height + SHADOW,
            unsafe { &mut *ABOUT_SAVE.get() },
        );
        self.draw_about();
        self.cursor.show(&self.screen);
    }

    fn resize_about(&mut self, width: usize, height: usize) {
        if !self.about.visible {
            return;
        }
        let max_width = self
            .screen
            .width
            .saturating_sub(self.about.x + SHADOW + 8)
            .min(ABOUT_MAX_WIDTH);
        let max_height = self
            .screen
            .height
            .saturating_sub(32 + self.about.y + SHADOW + 8)
            .min(ABOUT_MAX_HEIGHT);
        let width = width.clamp(ABOUT_MIN_WIDTH, max_width.max(ABOUT_MIN_WIDTH));
        let height = height.clamp(ABOUT_MIN_HEIGHT, max_height.max(ABOUT_MIN_HEIGHT));
        if width == self.about.width && height == self.about.height {
            return;
        }
        self.cursor.hide(&self.screen);
        self.screen.restore(
            self.about.x,
            self.about.y,
            self.about.width + SHADOW,
            self.about.height + SHADOW,
            unsafe { &*ABOUT_SAVE.get() },
        );
        self.about.width = width;
        self.about.height = height;
        self.screen.save(
            self.about.x,
            self.about.y,
            self.about.width + SHADOW,
            self.about.height + SHADOW,
            unsafe { &mut *ABOUT_SAVE.get() },
        );
        self.draw_about();
        self.cursor.show(&self.screen);
    }

    fn draw_about(&mut self) {
        let screen = &self.screen;
        let x = self.about.x;
        let y = self.about.y;
        let width = self.about.width;
        let height = self.about.height;
        screen.fill(x + 3, y + 3, width, height, 0x005050);
        screen.bevel(x, y, width, height, WINDOW, true);
        screen.fill(x + 3, y + 3, width - 6, 22, 0x000080);
        screen.text(x + 10, y + 5, b"About larper kernel", TITLE_TEXT);
        screen.bevel(x + width - 24, y + 5, 16, 14, WINDOW, true);
        screen.text(x + width - 20, y + 3, b"x", BLACK);
        screen.fill(x + 16, y + 42, 48, 48, GOLD);
        screen.fill(x + 22, y + 48, 36, 36, 0x000080);
        screen.fill(x + 32, y + 56, 16, 20, GOLD);
        screen.text(x + 82, y + 46, b"larper kernel 0.4.0", BLACK);
        screen.text(x + 82, y + 66, b"ring-3 desktop environment", BLACK);
        screen.text(x + 82, y + 86, b"drag title bar to move", BLACK);
        screen.text(x + 82, y + 106, b"drag corner to resize", BLACK);
        screen.text(x + 82, y + 126, b"click X or Start to close", BLACK);
        for offset in 0..12 {
            screen.fill(x + width - 18 + offset, y + height - 18 + offset, 2, 2, DARK);
            screen.fill(x + width - 16 + offset, y + height - 18 + offset, 2, 2, LIGHT);
        }
    }
}

fn inside(x: usize, y: usize, left: usize, top: usize, width: usize, height: usize) -> bool {
    x >= left && x < left + width && y >= top && y < top + height
}

fn lerp(a: u32, b: u32, t: u32) -> u32 {
    a + (b.saturating_sub(a) * t) / 255
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let mut info = FbInfo {
        base: 0,
        width: 0,
        height: 0,
        pitch: 0,
        bpp: 0,
    };
    let result = unsafe { syscall(SYS_FB_INFO, &mut info as *mut FbInfo as u64, 0, 0) };
    if result == u64::MAX {
        exit(1);
    }
    let Some(screen) = Screen::new(&info) else {
        exit(1);
    };
    let mut desktop = Desktop::new(screen);
    desktop.run()
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
