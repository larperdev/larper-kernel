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
const SYS_SYSINFO: u64 = 21;
const SYS_TASKS: u64 = 22;
const SYS_CHANNEL_CREATE: u64 = 15;
const SYS_CHANNEL_SEND: u64 = 16;
const SYS_CHANNEL_RECV: u64 = 17;
const SYS_SERVICE_LOOKUP: u64 = 20;
const SYS_FAT_READ: u64 = 29;
const SYS_FAT_WRITE: u64 = 30;
const SYS_GRAPHICS: u64 = 32;
const SETTINGS_PATH: &[u8] = b"/larper.cfg";
const GAME_PATH: &[u8] = b"/larper.game";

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
const MENU_HEIGHT: usize = 276;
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
unsafe fn syscall4(number: u64, a: u64, b: u64, c: u64, d: u64) -> u64 {
    let mut result = number;
    asm!(
        "int $0x80",
        inlateout("rax") result,
        in("rdi") a,
        in("rsi") b,
        in("rdx") c,
        in("r10") d,
        lateout("rcx") _,
        lateout("r11") _,
        options(nostack)
    );
    result
}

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

const BTOP_SAMPLES: usize = 48;
const BTOP_TASKS: usize = 12;

#[repr(C)]
#[derive(Clone, Copy)]
struct SysInfo {
    ticks: u64,
    idle_ticks: u64,
    cpu_permille: u64,
    free_frames: u64,
    total_frames: u64,
    heap_free: u64,
    heap_size: u64,
    tasks: u64,
    switches: u64,
    preemptions: u64,
    user_preemptions: u64,
    user_exits: u64,
    ramfs_files: u64,
    ramfs_used: u64,
    ramfs_total: u64,
    online_cpus: u64,
    ap_tasks: u64,
    ap_ticks: u64,
    ap_switches: u64,
}

impl SysInfo {
    const fn zero() -> Self {
        Self {
            ticks: 0,
            idle_ticks: 0,
            cpu_permille: 0,
            free_frames: 0,
            total_frames: 0,
            heap_free: 0,
            heap_size: 0,
            tasks: 0,
            switches: 0,
            preemptions: 0,
            user_preemptions: 0,
            user_exits: 0,
            ramfs_files: 0,
            ramfs_used: 0,
            ramfs_total: 0,
            online_cpus: 0,
            ap_tasks: 0,
            ap_ticks: 0,
            ap_switches: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BtopTask {
    id: u64,
    name: [u8; 16],
    name_len: u32,
    kind: u32,
    state: u32,
    reserved: u32,
    runtime_ticks: u64,
    switches: u64,
}

impl BtopTask {
    const fn empty() -> Self {
        Self {
            id: 0,
            name: [0; 16],
            name_len: 0,
            kind: 0,
            state: 0,
            reserved: 0,
            runtime_ticks: 0,
            switches: 0,
        }
    }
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

struct EngineLink {
    channel: i64,
    reply: i64,
    thinking: bool,
    probe: bool,
    pending: u32,
    next_id: u32,
    last_lookup: u64,
    started: u64,
    resume: bool,
    resume_deadline: u64,
}

impl EngineLink {
    const fn new() -> Self {
        Self {
            channel: -1,
            reply: -1,
            thinking: false,
            probe: false,
            pending: 0,
            next_id: 0,
            last_lookup: 0,
            started: 0,
            resume: false,
            resume_deadline: 0,
        }
    }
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
    engine: EngineLink,
    menu: Menu,
    btop: bool,
    btop_last_update: u64,
    btop_last_ticks: u64,
    btop_last_idle: u64,
    btop_load: [u8; BTOP_SAMPLES],
    btop_load_index: usize,
    btop_info: SysInfo,
    btop_tasks: [BtopTask; BTOP_TASKS],
    btop_task_count: usize,
    last_buttons: u8,
    last_second: u64,
    last_blink: u64,
    cursor_blink: bool,
    storage_warned: bool,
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
            engine: EngineLink::new(),
            menu: Menu {
                visible: false,
                x: 4,
                y: 0,
            },
            btop: false,
            btop_last_update: u64::MAX,
            btop_last_ticks: 0,
            btop_last_idle: 0,
            btop_load: [0; BTOP_SAMPLES],
            btop_load_index: 0,
            btop_info: SysInfo::zero(),
            btop_tasks: [BtopTask::empty(); BTOP_TASKS],
            btop_task_count: 0,
            last_buttons: 0,
            last_second: u64::MAX,
            last_blink: 0,
            cursor_blink: true,
            storage_warned: false,
        }
    }

    fn run(&mut self) -> ! {
        unsafe { syscall(SYS_GRAPHICS, 1, 0, 0) };
        // Paint before touching USB storage.  On real hardware the first FAT
        // access can wait on a controller reset; the user must see the desktop
        // and know that settings are still loading rather than a frozen
        // boot console.
        self.draw_desktop();
        self.log
            .push(b"larper desktop booted in ring 3.");
        self.log.push(b"type help, about, clear, or exit.");
        self.log.push(b"loading saved settings...");
        self.redraw_terminal();
        self.draw_taskbar();
        self.cursor.show(&self.screen);

        self.load_settings();
        self.load_game();
        self.draw_desktop();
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
            if self.btop && ticks / 50 != self.btop_last_update {
                self.btop_last_update = ticks / 50;
                self.update_btop();
            }
            if ticks / 50 != self.last_blink {
                self.last_blink = ticks / 50;
                self.cursor_blink = !self.cursor_blink;
                if !self.btop
                    && !self.chess.visible
                    && !self.about.visible
                    && !self.menu.visible
                {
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

            self.poll_engine(ticks);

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
            } else if self.btop {
                self.close_btop();
            }
            return;
        }
        if self.btop {
            match key {
                b'q' | b'Q' => self.close_btop(),
                b'r' | b'R' => self.update_btop(),
                _ => {}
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
            self.log.push(b"help  echo  start  chess  btop  about  clear  exit");
            self.log.push(b"engine  sfgo  sfmove e2e4  (Stockfish)");
            self.log.push(b"level [1-8]  save/load the chess level");
            self.log.push(b"new  reset the game and clear engine history");
            self.log.push(b"save  write the current game to USB storage");
        } else if line == b"clear" {
            self.log.clear();
        } else if line == b"exit" {
            self.save_settings();
            self.save_game();
            unsafe {
                syscall(SYS_GRAPHICS, 0, 0, 0);
                syscall(SYS_EXIT, 0, 0, 0)
            };
        } else if line == b"about" {
            self.open_about();
        } else if line == b"chess" {
            self.open_chess();
        } else if line == b"btop" {
            self.open_btop();
        } else if line == b"start" {
            self.open_menu();
        } else if line == b"new" || line == b"newgame" {
            self.new_game();
            self.log.push(b"game: new position");
            if self.chess.visible {
                self.redraw_chess();
            }
        } else if line == b"save" {
            if self.save_game() {
                self.log.push(b"game: saved");
            } else {
                self.log.push(b"game: save failed");
            }
        } else if line == b"level" {
            let mut text = [0u8; 16];
            let mut length = 0;
            push_bytes(&mut text, &mut length, b"level: ");
            push_number(&mut text, &mut length, self.chess.game.level() as u64);
            self.log.push(&text[..length]);
        } else if let Some(value) = line.strip_prefix(b"level ") {
            match core::str::from_utf8(value)
                .ok()
                .and_then(|value| value.trim().parse::<u8>().ok())
            {
                Some(level) if (1..=8).contains(&level) => {
                    self.chess.game.set_level(level);
                    self.save_settings();
                    if self.chess.visible {
                        self.redraw_chess();
                    }
                }
                _ => self.log.push(b"level: use 1-8"),
            }
        } else if line == b"engine" {
            self.engine_status();
        } else if line == b"sfgo" {
            self.engine_probe();
        } else if let Some(text) = line.strip_prefix(b"sfmove ") {
            self.terminal_move(text);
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
            let layout_changed =
                self.chess.dragging || self.terminal.dragging || self.terminal.resizing;
            self.about.dragging = false;
            self.about.resizing = false;
            self.chess.dragging = false;
            self.terminal.dragging = false;
            self.terminal.resizing = false;
            if layout_changed {
                self.save_settings();
            }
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
                    self.open_btop();
                } else if y >= self.menu.y + 196 && y < self.menu.y + 220 {
                    self.close_menu();
                    self.open_about();
                } else if y >= self.menu.y + 244 && y < self.menu.y + 268 {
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
        let title: &[u8] = if self.engine.channel >= 0 {
            b"larper chess - Stockfish"
        } else {
            b"larper chess"
        };
        screen.text(x + 24, y + 5, title, TITLE_TEXT);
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
        if self.btop {
            self.close_btop();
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
            self.new_game();
            self.redraw_chess();
            return;
        }
        let (lx, ly, lw, lh) = LEVEL_BUTTON;
        if inside(local_x, local_y, lx, ly, lw, lh) {
            self.chess.game.next_level();
            self.save_settings();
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
                self.after_chess_move();
                self.redraw_chess();
            }
        }
    }

    fn new_game(&mut self) {
        self.chess.game.reset();
        self.chess.game.clear_note();
        self.engine.thinking = false;
        self.engine.probe = false;
        self.engine.pending = 0;
        self.engine.resume = false;
        self.save_game();
        self.engine_send(b"newgame");
    }

    fn save_game(&mut self) -> bool {
        let mut fen = [0u8; 96];
        let length = self.chess.game.fen(&mut fen);
        let result = unsafe {
            syscall4(
                SYS_FAT_WRITE,
                GAME_PATH.as_ptr() as u64,
                GAME_PATH.len() as u64,
                fen.as_ptr() as u64,
                length as u64,
            )
        };
        if result == u64::MAX {
            if !self.storage_warned {
                self.log.push(b"storage: save failed");
                self.storage_warned = true;
            }
            false
        } else {
            self.storage_warned = false;
            true
        }
    }

    fn load_game(&mut self) {
        let mut buffer = [0u8; 128];
        let length = unsafe {
            syscall4(
                SYS_FAT_READ,
                GAME_PATH.as_ptr() as u64,
                GAME_PATH.len() as u64,
                buffer.as_mut_ptr() as u64,
                buffer.len() as u64,
            )
        };
        if length == u64::MAX || length == 0 {
            return;
        }
        let backup = self.chess.game;
        if !self.chess.game.apply_fen(&buffer[..length as usize]) {
            self.chess.game = backup;
            self.log.push(b"game: ignored saved position");
            return;
        }
        if !self.chess.game.is_over() && self.chess.game.side() == chess_ui::BLACK {
            self.engine.resume = true;
            self.engine.resume_deadline =
                unsafe { syscall(SYS_TICKS, 0, 0, 0) }.saturating_add(1500);
            self.chess.game.set_note(b"Resuming Stockfish...");
            self.log.push(b"game: resume pending");
        } else {
            self.log.push(b"game: resumed saved position");
        }
    }

    fn load_settings(&mut self) {
        let mut buffer = [0u8; 128];
        let length = unsafe {
            syscall4(
                SYS_FAT_READ,
                SETTINGS_PATH.as_ptr() as u64,
                SETTINGS_PATH.len() as u64,
                buffer.as_mut_ptr() as u64,
                buffer.len() as u64,
            )
        };
        if length == u64::MAX {
            self.log.push(b"settings: defaults");
            return;
        }
        let text = &buffer[..length as usize];
        let mut level = None;
        let mut chess_x = None;
        let mut chess_y = None;
        let mut terminal_x = None;
        let mut terminal_y = None;
        let mut terminal_width = None;
        let mut terminal_height = None;
        for line in text.split(|byte| *byte == b'\n') {
            if let Some(value) = line.strip_prefix(b"level=") {
                level = parse_u64(value).map(|value| value as u8);
            } else if let Some(value) = line.strip_prefix(b"chess_x=") {
                chess_x = parse_u64(value).map(|value| value as usize);
            } else if let Some(value) = line.strip_prefix(b"chess_y=") {
                chess_y = parse_u64(value).map(|value| value as usize);
            } else if let Some(value) = line.strip_prefix(b"term_x=") {
                terminal_x = parse_u64(value).map(|value| value as usize);
            } else if let Some(value) = line.strip_prefix(b"term_y=") {
                terminal_y = parse_u64(value).map(|value| value as usize);
            } else if let Some(value) = line.strip_prefix(b"term_w=") {
                terminal_width = parse_u64(value).map(|value| value as usize);
            } else if let Some(value) = line.strip_prefix(b"term_h=") {
                terminal_height = parse_u64(value).map(|value| value as usize);
            }
        }
        if let Some(level) = level {
            self.chess.game.set_level(level);
        }
        if let (Some(x), Some(y)) = (chess_x, chess_y) {
            let max_x = self.screen.width.saturating_sub(CHESS_WIDTH + 8);
            let max_y = self.screen.height.saturating_sub(32 + CHESS_HEIGHT + 8);
            self.chess.x = x.min(max_x).max(8);
            self.chess.y = y.min(max_y).max(8);
        }
        if let (Some(width), Some(height)) = (terminal_width, terminal_height) {
            self.terminal.width = width.clamp(420, self.screen.width.saturating_sub(8).max(420));
            self.terminal.height = height.clamp(
                220,
                self.screen.height.saturating_sub(40).max(220),
            );
        }
        if let (Some(x), Some(y)) = (terminal_x, terminal_y) {
            let max_x = self
                .screen
                .width
                .saturating_sub(self.terminal.width + 8);
            let max_y = self
                .screen
                .height
                .saturating_sub(32 + self.terminal.height + 8);
            self.terminal.x = x.min(max_x).max(8);
            self.terminal.y = y.min(max_y).max(8);
        }
        self.log.push(b"settings: loaded");
    }

    fn save_settings(&mut self) {
        let mut buffer = [0u8; 128];
        let mut length = 0;
        push_bytes(&mut buffer, &mut length, b"level=");
        push_number(&mut buffer, &mut length, self.chess.game.level() as u64);
        push_bytes(&mut buffer, &mut length, b"\nchess_x=");
        push_number(&mut buffer, &mut length, self.chess.x as u64);
        push_bytes(&mut buffer, &mut length, b"\nchess_y=");
        push_number(&mut buffer, &mut length, self.chess.y as u64);
        push_bytes(&mut buffer, &mut length, b"\nterm_x=");
        push_number(&mut buffer, &mut length, self.terminal.x as u64);
        push_bytes(&mut buffer, &mut length, b"\nterm_y=");
        push_number(&mut buffer, &mut length, self.terminal.y as u64);
        push_bytes(&mut buffer, &mut length, b"\nterm_w=");
        push_number(&mut buffer, &mut length, self.terminal.width as u64);
        push_bytes(&mut buffer, &mut length, b"\nterm_h=");
        push_number(&mut buffer, &mut length, self.terminal.height as u64);
        push_bytes(&mut buffer, &mut length, b"\n");
        let result = unsafe {
            syscall4(
                SYS_FAT_WRITE,
                SETTINGS_PATH.as_ptr() as u64,
                SETTINGS_PATH.len() as u64,
                buffer.as_ptr() as u64,
                length as u64,
            )
        };
        if result == u64::MAX {
            if !self.storage_warned {
                self.log.push(b"storage: save failed");
                self.storage_warned = true;
            }
        } else {
            self.storage_warned = false;
            self.log.push(b"settings: saved");
        }
    }

    fn engine_lookup(&mut self) -> bool {
        if self.engine.channel >= 0 {
            return true;
        }
        let channel = unsafe {
            syscall(
                SYS_SERVICE_LOOKUP,
                b"engine".as_ptr() as u64,
                6,
                0,
            )
        };
        if channel == u64::MAX {
            false
        } else {
            self.engine.channel = channel as i64;
            true
        }
    }

    fn engine_send(&mut self, message: &[u8]) -> bool {
        if !self.engine_lookup() {
            return false;
        }
        let result = unsafe {
            syscall(
                SYS_CHANNEL_SEND,
                self.engine.channel as u64,
                message.as_ptr() as u64,
                message.len() as u64,
            )
        };
        if result == u64::MAX {
            self.engine.channel = -1;
            self.engine.thinking = false;
            self.engine.probe = false;
            self.engine.pending = 0;
            false
        } else {
            true
        }
    }

    fn engine_reply_channel(&mut self) -> bool {
        if self.engine.reply >= 0 {
            return true;
        }
        let channel = unsafe { syscall(SYS_CHANNEL_CREATE, 0, 0, 0) };
        if channel == u64::MAX {
            return false;
        }
        self.engine.reply = channel as i64;
        true
    }

    fn engine_search(&mut self, id: u32, depth: u8, movetime: u32, fen: &[u8]) -> bool {
        if !self.engine_reply_channel() {
            return false;
        }
        let mut message = [0u8; 192];
        let mut length = 0;
        push_bytes(&mut message, &mut length, b"search ");
        push_number(&mut message, &mut length, self.engine.reply as u64);
        push_bytes(&mut message, &mut length, b" ");
        push_number(&mut message, &mut length, id as u64);
        push_bytes(&mut message, &mut length, b" ");
        push_number(&mut message, &mut length, depth as u64);
        push_bytes(&mut message, &mut length, b" ");
        push_number(&mut message, &mut length, movetime as u64);
        push_bytes(&mut message, &mut length, b" ");
        push_bytes(&mut message, &mut length, fen);
        self.engine_send(&message[..length])
    }

    fn engine_status(&mut self) {
        if !self.engine_lookup() {
            self.log.push(b"engine: service not running");
            return;
        }
        if !self.engine_reply_channel() {
            self.log.push(b"engine: no reply channel");
            return;
        }
        let mut message = [0u8; 32];
        let mut length = 0;
        push_bytes(&mut message, &mut length, b"info ");
        push_number(&mut message, &mut length, self.engine.reply as u64);
        push_bytes(&mut message, &mut length, b" 0");
        if self.engine_send(&message[..length]) {
            self.log.push(b"engine: querying info");
        } else {
            self.log.push(b"engine: service lost");
        }
    }

    fn engine_probe(&mut self) {
        if self.engine.thinking {
            self.log.push(b"engine: busy");
            return;
        }
        if !self.engine_lookup() {
            self.log.push(b"engine: service not running");
            return;
        }
        const START_FEN: &[u8] =
            b"rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        if self.engine_search(0, 6, 0, START_FEN) {
            self.engine.thinking = true;
            self.engine.probe = true;
            self.engine.pending = 0;
            self.engine.started = unsafe { syscall(SYS_TICKS, 0, 0, 0) };
            self.log.push(b"engine: probe search sent");
        } else {
            self.log.push(b"engine: send failed");
        }
    }

    fn request_engine_move(&mut self) -> bool {
        let depth = self.chess.game.search_depth();
        let movetime = self.chess.game.search_time_ms();
        let mut fen = [0u8; 96];
        let length = self.chess.game.fen(&mut fen);
        self.engine.next_id = self.engine.next_id.wrapping_add(1).max(1);
        let id = self.engine.next_id;
        if !self.engine_search(id, depth, movetime, &fen[..length]) {
            return false;
        }
        self.engine.thinking = true;
        self.engine.probe = false;
        self.engine.pending = id;
        self.engine.started = unsafe { syscall(SYS_TICKS, 0, 0, 0) };
        let mut note = [0u8; 48];
        let mut note_length = 0;
        push_bytes(&mut note, &mut note_length, b"Stockfish ");
        push_number(&mut note, &mut note_length, movetime as u64);
        push_bytes(&mut note, &mut note_length, b" ms");
        self.chess.game.set_note(&note[..note_length]);
        true
    }

    fn after_chess_move(&mut self) {
        if self.chess.game.is_over() || self.chess.game.side() != chess_ui::BLACK {
            self.save_game();
            return;
        }
        let requested = self.request_engine_move();
        // Save immediately so an exit or power loss during the search keeps
        // the player's move.  A black-to-move file resumes after reboot.
        self.save_game();
        if requested {
            return;
        }
        self.chess.game.clear_note();
        self.chess.game.engine_play();
        self.save_game();
    }

    fn terminal_move(&mut self, text: &[u8]) {
        if self.chess.game.apply_uci(text) {
            self.log.push(b"chess: move played");
            self.after_chess_move();
            if self.chess.visible {
                self.redraw_chess();
            }
        } else {
            self.log.push(b"chess: illegal move");
        }
    }

    fn poll_engine(&mut self, ticks: u64) {
        if self.engine.channel < 0 && ticks.saturating_sub(self.engine.last_lookup) >= 100 {
            self.engine.last_lookup = ticks;
            if self.engine_lookup() {
                self.log.push(b"engine: Stockfish service connected");
                if self.chess.visible {
                    self.redraw_chess();
                } else if !self.btop
                    && !self.about.visible
                    && !self.menu.visible
                {
                    self.redraw_terminal();
                }
            }
        }

        if self.engine.resume && !self.engine.thinking {
            if self.engine.channel >= 0 {
                if self.request_engine_move() {
                    self.engine.resume = false;
                }
            } else if ticks >= self.engine.resume_deadline {
                self.engine.resume = false;
                self.chess.game.clear_note();
                if self.chess.game.side() == chess_ui::BLACK && !self.chess.game.is_over() {
                    self.chess.game.engine_play();
                    self.save_game();
                    self.log.push(b"game: resumed with built-in engine");
                }
                if self.chess.visible {
                    self.redraw_chess();
                }
            }
        }

        if self.engine.channel < 0 {
            return;
        }

        if self.engine.thinking && ticks.saturating_sub(self.engine.started) > 60_000 {
            self.engine.thinking = false;
            self.engine.pending = 0;
            let probe = self.engine.probe;
            self.engine.probe = false;
            self.chess.game.clear_note();
            if probe {
                self.log.push(b"engine: probe timed out");
            } else {
                self.log.push(b"engine: timeout; built-in move");
                if self.chess.game.side() == chess_ui::BLACK && !self.chess.game.is_over() {
                    self.chess.game.engine_play();
                }
                if self.chess.visible {
                    self.redraw_chess();
                }
            }
        }

        if self.engine.reply < 0 {
            return;
        }
        let mut reply = [0u8; 192];
        let length = unsafe {
            syscall(
                SYS_CHANNEL_RECV,
                self.engine.reply as u64,
                reply.as_mut_ptr() as u64,
                reply.len() as u64,
            )
        };
        if length == u64::MAX {
            return;
        }
        self.handle_engine_reply(&reply[..length as usize]);
    }

    fn log_engine_move(&mut self, move_text: &[u8], nodes: Option<&[u8]>) {
        let mut line = [0u8; 64];
        let mut length = 0;
        push_bytes(&mut line, &mut length, b"engine: ");
        push_bytes(&mut line, &mut length, move_text);
        if let Some(nodes) = nodes {
            push_bytes(&mut line, &mut length, b" nodes ");
            push_bytes(&mut line, &mut length, nodes);
        }
        self.log.push(&line[..length]);
    }

    fn handle_engine_reply(&mut self, reply: &[u8]) {
        let mut index = 0;
        let Some(kind) = next_token(reply, &mut index) else {
            return;
        };
        if kind == b"info" {
            let Some(_id) = next_token(reply, &mut index) else {
                return;
            };
            while index < reply.len() && reply[index] == b' ' {
                index += 1;
            }
            let mut line = [0u8; 64];
            let mut length = 0;
            push_bytes(&mut line, &mut length, b"engine: ");
            push_bytes(&mut line, &mut length, &reply[index..]);
            self.log.push(&line[..length]);
            if !self.btop
                && !self.about.visible
                && !self.chess.visible
                && !self.menu.visible
            {
                self.redraw_terminal();
            }
            return;
        }
        if kind == b"pong" {
            self.engine.thinking = false;
            self.log.push(b"engine: pong");
            return;
        }
        let Some(id_text) = next_token(reply, &mut index) else {
            return;
        };
        let id = parse_decimal(id_text);

        if kind == b"bestmove" {
            let Some(move_text) = next_token(reply, &mut index) else {
                return;
            };
            let mut nodes = None;
            while let Some(token) = next_token(reply, &mut index) {
                if token == b"nodes" {
                    nodes = next_token(reply, &mut index);
                    break;
                }
            }

            if id == 0 {
                if !self.engine.probe {
                    return;
                }
                self.engine.probe = false;
                self.engine.thinking = false;
                self.log_engine_move(move_text, nodes);
                if !self.btop
                    && !self.about.visible
                    && !self.chess.visible
                    && !self.menu.visible
                {
                    self.redraw_terminal();
                }
                return;
            }

            if id != self.engine.pending {
                return;
            }
            self.engine.pending = 0;
            self.engine.thinking = false;
            self.engine.resume = false;
            self.chess.game.clear_note();
            let applied =
                self.chess.game.side() == chess_ui::BLACK && self.chess.game.apply_uci(move_text);
            if applied {
                self.log_engine_move(move_text, nodes);
                self.save_game();
            } else if self.chess.game.side() == chess_ui::BLACK && !self.chess.game.is_over() {
                self.chess.game.engine_play();
                self.save_game();
            }
            if self.chess.visible {
                self.redraw_chess();
            }
        } else if kind == b"error" {
            if id == self.engine.pending {
                self.engine.pending = 0;
                self.engine.thinking = false;
                self.chess.game.clear_note();
                if self.chess.game.side() == chess_ui::BLACK && !self.chess.game.is_over() {
                    self.chess.game.engine_play();
                }
                if self.chess.visible {
                    self.redraw_chess();
                }
            }
            if id == 0 && self.engine.probe {
                self.engine.probe = false;
                self.engine.thinking = false;
            }
            self.log.push(b"engine: request error");
        }
    }

    fn open_btop(&mut self) {
        if self.btop {
            return;
        }
        if self.chess.visible {
            self.hide_chess();
        }
        if self.about.visible {
            self.hide_about();
        }
        if self.menu.visible {
            self.close_menu();
        }
        self.btop = true;
        self.btop_last_update = u64::MAX;
        self.btop_last_ticks = 0;
        self.btop_last_idle = 0;
        self.btop_load = [0; BTOP_SAMPLES];
        self.btop_load_index = 0;
        self.line_length = 0;
        self.cursor.hide(&self.screen);
        self.draw_desktop();
        self.update_btop();
        self.cursor.show(&self.screen);
    }

    fn close_btop(&mut self) {
        if !self.btop {
            return;
        }
        self.btop = false;
        self.cursor.hide(&self.screen);
        self.draw_desktop();
        self.redraw_terminal();
        self.cursor.show(&self.screen);
    }

    fn update_btop(&mut self) {
        let mut info = SysInfo::zero();
        let status = unsafe {
            syscall(
                SYS_SYSINFO,
                &mut info as *mut SysInfo as u64,
                0,
                0,
            )
        };
        if status == u64::MAX {
            self.draw_btop();
            return;
        }
        let total_delta = info.ticks.saturating_sub(self.btop_last_ticks);
        let idle_delta = info
            .idle_ticks
            .saturating_sub(self.btop_last_idle)
            .min(total_delta);
        let busy = if total_delta > 0 {
            (((total_delta - idle_delta) * 100) / total_delta).min(100) as u8
        } else {
            0
        };
        self.btop_last_ticks = info.ticks;
        self.btop_last_idle = info.idle_ticks;
        self.btop_load[self.btop_load_index] = busy;
        self.btop_load_index = (self.btop_load_index + 1) % BTOP_SAMPLES;
        self.btop_info = info;

        let mut tasks = [BtopTask::empty(); BTOP_TASKS];
        let count = unsafe {
            syscall(
                SYS_TASKS,
                tasks.as_mut_ptr() as u64,
                BTOP_TASKS as u64,
                0,
            )
        };
        if count != u64::MAX {
            self.btop_tasks = tasks;
            self.btop_task_count = (count as usize).min(BTOP_TASKS);
        }
        self.draw_btop();
    }

    fn draw_btop(&mut self) {
        self.cursor.hide(&self.screen);
        let (x, y, width, height) = self.terminal_bounds();
        let screen = &self.screen;
        screen.fill(x, y, width, height, CLIENT);
        let header = 0x00E0E0;
        let label = 0x00C000;
        let dim = 0x808080;
        let text = 0xC8C8C8;

        screen.text(x + 8, y + 4, b"larper top", header);
        let seconds = self.btop_info.ticks / 100;
        let minutes = (seconds / 60).min(99);
        let secs = seconds % 60;
        let mut uptime = [b'0'; 5];
        uptime[0] = b'0' + (minutes / 10) as u8;
        uptime[1] = b'0' + (minutes % 10) as u8;
        uptime[2] = b':';
        uptime[3] = b'0' + (secs / 10) as u8;
        uptime[4] = b'0' + (secs % 10) as u8;
        screen.text(x + 104, y + 4, b"up", dim);
        screen.text(x + 128, y + 4, &uptime, text);
        let mut number = [0u8; 20];
        let mut number2 = [0u8; 20];
        let average = (self.btop_info.cpu_permille / 10).min(100) as u64;
        screen.text(x + 200, y + 4, b"avg", dim);
        let average_text = format_number(average, &mut number);
        screen.text(x + 232, y + 4, average_text, text);
        screen.text(x + 232 + average_text.len() * 8, y + 4, b"%", dim);

        let cpu = self.btop_load
            [(self.btop_load_index + BTOP_SAMPLES - 1) % BTOP_SAMPLES]
            as usize;
        screen.text(x + 8, y + 28, b"BSP", label);
        screen.fill(x + 48, y + 28, width.saturating_sub(160), 12, 0x202020);
        screen.fill(
            x + 48,
            y + 28,
            (width.saturating_sub(160) * cpu) / 100,
            12,
            bar_color(cpu as u8),
        );
        let percent = format_number(cpu as u64, &mut number);
        screen.text(x + width.saturating_sub(100), y + 28, percent, text);
        screen.text(x + width.saturating_sub(76), y + 28, b"%", text);

        let graph_y = y + 48;
        let graph_height = 40usize;
        let step = (width.saturating_sub(20) / BTOP_SAMPLES).max(2);
        for sample in 0..BTOP_SAMPLES {
            let value = self.btop_load[(self.btop_load_index + sample) % BTOP_SAMPLES] as usize;
            let bar_height = (value * graph_height) / 100;
            let px = x + 8 + sample * step;
            let py = graph_y + graph_height - bar_height;
            screen.fill(px, graph_y, step.saturating_sub(1), graph_height, 0x101820);
            screen.fill(
                px,
                py,
                step.saturating_sub(1),
                bar_height,
                bar_color(value as u8),
            );
        }

        let used_frames = self
            .btop_info
            .total_frames
            .saturating_sub(self.btop_info.free_frames);
        let memory_percent = if self.btop_info.total_frames > 0 {
            (used_frames * 100 / self.btop_info.total_frames) as usize
        } else {
            0
        };
        screen.text(x + 8, y + 104, b"MEM", label);
        screen.fill(x + 48, y + 104, width.saturating_sub(160), 12, 0x202020);
        screen.fill(
            x + 48,
            y + 104,
            (width.saturating_sub(160) * memory_percent) / 100,
            12,
            bar_color(memory_percent as u8),
        );
        let percent = format_number(memory_percent as u64, &mut number);
        screen.text(x + width.saturating_sub(100), y + 104, percent, text);
        screen.text(x + width.saturating_sub(76), y + 104, b"%", text);
        let used_mib = used_frames * 4 / 1024;
        let total_mib = self.btop_info.total_frames * 4 / 1024;
        screen.text(x + 8, y + 120, b"used", dim);
        let used_text = format_number(used_mib, &mut number);
        let used_x = x + 48;
        let used_end = used_x + used_text.len() * 8;
        screen.text(used_x, y + 120, used_text, text);
        screen.text(used_end + 8, y + 120, b"MiB /", dim);
        let total_x = used_end + 8 + 6 * 8;
        let total_text = format_number(total_mib, &mut number2);
        screen.text(total_x, y + 120, total_text, text);
        screen.text(total_x + total_text.len() * 8 + 8, y + 120, b"MiB", dim);

        screen.text(x + 8, y + 140, b"tasks", label);
        let tasks_text = format_number(self.btop_info.tasks, &mut number);
        screen.text(x + 56, y + 140, tasks_text, text);
        screen.text(x + 104, y + 140, b"switches", label);
        let switches_text = format_number(self.btop_info.switches, &mut number);
        screen.text(x + 176, y + 140, switches_text, text);
        screen.text(x + 248, y + 140, b"preempts", label);
        let preempts_text = format_number(self.btop_info.preemptions, &mut number);
        screen.text(x + 320, y + 140, preempts_text, text);
        let mut ring3_number = [0u8; 20];
        let ring3_text = format_number(self.btop_info.user_preemptions, &mut ring3_number);
        let ring3_x = x + 320 + preempts_text.len() * 8 + 8;
        screen.text(ring3_x, y + 140, b"(", dim);
        screen.text(x + ring3_x - x + 8, y + 140, ring3_text, text);
        screen.text(x + ring3_x - x + 8 + ring3_text.len() * 8, y + 140, b"r3)", dim);
        screen.text(x + 440, y + 140, b"exits", label);
        let exits_text = format_number(self.btop_info.user_exits, &mut number);
        screen.text(x + 488, y + 140, exits_text, text);

        screen.text(x + 8, y + 156, b"heap", label);
        let heap_text = format_number(self.btop_info.heap_free / 1024, &mut number);
        screen.text(x + 48, y + 156, heap_text, text);
        let heap_total_text = format_number(self.btop_info.heap_size / 1024, &mut number2);
        let heap_slash_x = x + 48 + heap_text.len() * 8;
        screen.text(heap_slash_x, y + 156, b"/", dim);
        screen.text(heap_slash_x + 8, y + 156, heap_total_text, text);
        screen.text(
            heap_slash_x + 8 + heap_total_text.len() * 8 + 8,
            y + 156,
            b"KiB",
            dim,
        );
        screen.text(x + 260, y + 156, b"ramfs", label);
        let files_text = format_number(self.btop_info.ramfs_files, &mut number);
        screen.text(x + 308, y + 156, files_text, text);
        screen.text(x + 308 + files_text.len() * 8 + 8, y + 156, b"files", dim);
        let ramfs_used_text = format_number(self.btop_info.ramfs_used / 1024, &mut number);
        let ramfs_used_x = x + 430;
        screen.text(ramfs_used_x, y + 156, ramfs_used_text, text);
        let ramfs_total_text = format_number(self.btop_info.ramfs_total / 1024, &mut number2);
        let ramfs_slash_x = ramfs_used_x + ramfs_used_text.len() * 8;
        screen.text(ramfs_slash_x, y + 156, b"/", dim);
        screen.text(ramfs_slash_x + 8, y + 156, ramfs_total_text, text);
        screen.text(
            ramfs_slash_x + 8 + ramfs_total_text.len() * 8 + 8,
            y + 156,
            b"KiB",
            dim,
        );

        screen.text(x + 8, y + 168, b"cores", label);
        let cores_text = format_number(self.btop_info.online_cpus, &mut number);
        screen.text(x + 64, y + 168, cores_text, text);
        screen.text(x + 104, y + 168, b"AP tasks", label);
        let ap_tasks_text = format_number(self.btop_info.ap_tasks, &mut number2);
        screen.text(x + 184, y + 168, ap_tasks_text, text);
        screen.text(x + 240, y + 168, b"AP ticks", label);
        let ap_ticks_text = format_number(self.btop_info.ap_ticks, &mut number);
        screen.text(x + 320, y + 168, ap_ticks_text, text);
        screen.text(x + 400, y + 168, b"AP sw", label);
        let ap_switches_text = format_number(self.btop_info.ap_switches, &mut number2);
        screen.text(x + 448, y + 168, ap_switches_text, text);
        screen.text(x + 8, y + 196, b"PID", label);
        screen.text(x + 48, y + 196, b"NAME", label);
        screen.text(x + 168, y + 196, b"KIND", label);
        screen.text(x + 224, y + 196, b"STATE", label);
        screen.text(x + 312, y + 196, b"TICKS", label);
        screen.text(x + 392, y + 196, b"SWITCH", label);
        let rows = ((height.saturating_sub(236)) / 16)
            .min(self.btop_task_count)
            .min(8);
        for row in 0..rows {
            let task = self.btop_tasks[row];
            let row_y = y + 212 + row * 16;
            let id_text = format_number(task.id, &mut number);
            screen.text(x + 8, row_y, id_text, text);
            let name_len = (task.name_len as usize).min(task.name.len());
            screen.text(x + 48, row_y, &task.name[..name_len], text);
            let kind: &[u8] = if task.kind == 1 { b"user" } else { b"kernel" };
            screen.text(x + 168, row_y, kind, if task.kind == 1 { 0xE0C060 } else { dim });
            let state = task_state(task.state);
            let state_color = match task.state {
                1 => 0x00E0E0,
                2 => 0xE0C060,
                _ => text,
            };
            screen.text(x + 224, row_y, state, state_color);
            let ticks_text = format_number(task.runtime_ticks, &mut number);
            screen.text(x + 312, row_y, ticks_text, text);
            let switches_text = format_number(task.switches, &mut number);
            screen.text(x + 392, row_y, switches_text, text);
        }

        screen.text(
            x + 8,
            y + height.saturating_sub(20),
            b"q/Esc quit   r refresh",
            dim,
        );
        self.cursor.show(&self.screen);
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
        let title: &[u8] = if self.btop {
            b"larper top"
        } else {
            b"larper terminal"
        };
        screen.text(x + 24, y + 5, title, TITLE_TEXT);
        screen.bevel(x + width - 24, y + 5, 16, 14, WINDOW, true);
        screen.text(x + width - 20, y + 3, b"x", BLACK);
        screen.fill(x + 3, y + 26, width - 6, 20, WINDOW);
        let menu: &[u8] = if self.btop {
            b"CPU   Memory   Tasks   Help"
        } else {
            b"File   Edit   View   Help"
        };
        screen.text(x + 10, y + 28, menu, BLACK);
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
        if self.btop {
            self.update_btop();
            return;
        }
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
        if !self.about.visible && !self.chess.visible && !self.btop {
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
        screen.text(x + 34, y + 148, b"Btop", BLACK);
        screen.text(x + 34, y + 196, b"About larper", BLACK);
        screen.text(x + 34, y + 244, b"Exit to kernel", BLACK);
        screen.fill(x + 34, y + 76, MENU_WIDTH - 42, 1, MID);
        screen.fill(x + 34, y + 124, MENU_WIDTH - 42, 1, MID);
        screen.fill(x + 34, y + 172, MENU_WIDTH - 42, 1, MID);
        screen.fill(x + 34, y + 220, MENU_WIDTH - 42, 1, MID);
    }

    fn open_about(&mut self) {
        if self.about.visible {
            return;
        }
        if self.chess.visible {
            self.hide_chess();
        }
        if self.btop {
            self.close_btop();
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
        if !self.menu.visible && !self.chess.visible && !self.btop {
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

fn bar_color(percent: u8) -> u32 {
    if percent < 50 {
        0x00C060
    } else if percent < 80 {
        0xE0C040
    } else {
        0xE05050
    }
}

fn task_state(state: u32) -> &'static [u8] {
    match state {
        0 => b"ready",
        1 => b"running",
        2 => b"blocked",
        _ => b"other",
    }
}

fn push_bytes(buffer: &mut [u8], length: &mut usize, bytes: &[u8]) {
    for &byte in bytes {
        if *length < buffer.len() {
            buffer[*length] = byte;
            *length += 1;
        }
    }
}

fn push_number(buffer: &mut [u8], length: &mut usize, mut value: u64) {
    let mut digits = [0u8; 20];
    let mut count = 0;
    if value == 0 {
        push_bytes(buffer, length, b"0");
        return;
    }
    while value > 0 {
        digits[count] = b'0' + (value % 10) as u8;
        value /= 10;
        count += 1;
    }
    while count > 0 {
        count -= 1;
        push_bytes(buffer, length, &digits[count..count + 1]);
    }
}

fn next_token<'a>(text: &'a [u8], index: &mut usize) -> Option<&'a [u8]> {
    while *index < text.len() && text[*index] == b' ' {
        *index += 1;
    }
    if *index >= text.len() {
        return None;
    }
    let start = *index;
    while *index < text.len() && text[*index] != b' ' {
        *index += 1;
    }
    Some(&text[start..*index])
}

fn parse_u64(text: &[u8]) -> Option<u64> {
    core::str::from_utf8(text)
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
}

fn parse_decimal(text: &[u8]) -> u32 {
    let mut value = 0u32;
    for &byte in text {
        if !byte.is_ascii_digit() {
            return 0;
        }
        value = value.saturating_mul(10).saturating_add((byte - b'0') as u32);
    }
    value
}

fn format_number<'a>(mut value: u64, buffer: &'a mut [u8; 20]) -> &'a [u8] {
    let mut index = buffer.len();
    if value == 0 {
        index -= 1;
        buffer[index] = b'0';
    } else {
        while value > 0 {
            index -= 1;
            buffer[index] = b'0' + (value % 10) as u8;
            value /= 10;
        }
    }
    &buffer[index..]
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
