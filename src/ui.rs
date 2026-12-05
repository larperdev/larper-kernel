//! Windows 9x-inspired graphical shell chrome.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{mouse, pit};
use crate::console;
use crate::drivers::framebuffer::Framebuffer;
use crate::memory::frames;
use crate::ramfs;
use crate::sync::SyncUnsafeCell;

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

const TASKBAR_HEIGHT: usize = 32;
const WINDOW_MARGIN: usize = 16;
const ABOUT_WIDTH: usize = 360;
const ABOUT_HEIGHT: usize = 220;

struct AboutWindow {
    visible: bool,
    dragging: bool,
    x: usize,
    y: usize,
    grab_x: usize,
    grab_y: usize,
    last_left: bool,
}

static ABOUT: SyncUnsafeCell<AboutWindow> = SyncUnsafeCell::new(AboutWindow {
    visible: false,
    dragging: false,
    x: 0,
    y: 0,
    grab_x: 0,
    grab_y: 0,
    last_left: false,
});
static ABOUT_SAVE: SyncUnsafeCell<[u32; ABOUT_WIDTH * ABOUT_HEIGHT]> =
    SyncUnsafeCell::new([0; ABOUT_WIDTH * ABOUT_HEIGHT]);

static LAST_SECOND: AtomicU64 = AtomicU64::new(u64::MAX);

pub fn init() {
    let _ = console::with_framebuffer(|framebuffer| {
        let Some((width, height)) = framebuffer.dimensions() else {
            return;
        };
        framebuffer.fill_rect(0, 0, width, height, DESKTOP);
        draw_desktop_icons(framebuffer);
        framebuffer.draw_text_at(8, height - 54, "larper desktop", 0x00B0B0);
        draw_window(framebuffer, width, height);
        draw_taskbar(framebuffer, width, height);
        framebuffer.enable_cursor(width / 2, height / 2);
    });
}

pub fn open_about() {
    let _ = console::with_framebuffer(|framebuffer| {
        let Some((width, height)) = framebuffer.dimensions() else {
            return;
        };
        let state = unsafe { &mut *ABOUT.get() };
        show_about(framebuffer, state, width, height);
    });
}

pub fn refresh() {
    let _ = console::with_framebuffer(|framebuffer| {
        let Some((width, height)) = framebuffer.dimensions() else {
            return;
        };
        framebuffer.hide_cursor();
        draw_taskbar(framebuffer, width, height);
        framebuffer.show_cursor();
    });
}

pub fn tick() {
    let (dx, dy) = mouse::take_delta();
    let buttons = mouse::buttons();
    let second = pit::uptime_ms() / 1000;
    let update_clock = LAST_SECOND.swap(second, Ordering::Relaxed) != second;

    let _ = console::with_framebuffer(|framebuffer| {
        let Some((width, height)) = framebuffer.dimensions() else {
            return;
        };
        if dx != 0 || dy != 0 {
            framebuffer.move_cursor(dx, dy);
        }
        let (cursor_x, cursor_y) = framebuffer.cursor_position();
        let state = unsafe { &mut *ABOUT.get() };
        let left = buttons & 0x01 != 0;

        if left && !state.last_left {
            if inside(cursor_x, cursor_y, 4, height - TASKBAR_HEIGHT + 4, 62, 24) {
                if state.visible {
                    hide_about(framebuffer, state);
                } else {
                    show_about(framebuffer, state, width, height);
                }
            } else if state.visible {
                if inside(
                    cursor_x,
                    cursor_y,
                    state.x + ABOUT_WIDTH - 24,
                    state.y + 5,
                    16,
                    14,
                ) {
                    hide_about(framebuffer, state);
                } else if inside(cursor_x, cursor_y, state.x, state.y, ABOUT_WIDTH, 24) {
                    state.dragging = true;
                    state.grab_x = cursor_x.saturating_sub(state.x);
                    state.grab_y = cursor_y.saturating_sub(state.y);
                }
            }
        }
        if !left {
            state.dragging = false;
        }
        if state.dragging && left && state.visible {
            let x = cursor_x.saturating_sub(state.grab_x);
            let y = cursor_y.saturating_sub(state.grab_y);
            let max_x = width.saturating_sub(ABOUT_WIDTH + 8);
            let max_y = height.saturating_sub(TASKBAR_HEIGHT + ABOUT_HEIGHT + 8);
            move_about(framebuffer, state, x.min(max_x).max(8), y.min(max_y).max(8));
        }
        state.last_left = left;

        if update_clock {
            draw_taskbar(framebuffer, width, height);
        }
    });
}

fn draw_window(framebuffer: &mut Framebuffer, width: usize, height: usize) {
    let x = 104;
    let y = WINDOW_MARGIN;
    let window_width = width.saturating_sub(x + WINDOW_MARGIN);
    let window_height = height - WINDOW_MARGIN * 2 - TASKBAR_HEIGHT - 8;

    // Soft drop shadow, then the raised outer frame.
    framebuffer.fill_rect(x + 3, y + 3, window_width, window_height, 0x005050);
    bevel(framebuffer, x, y, window_width, window_height, WINDOW, true);

    let title_height = 22;
    for px in 0..window_width.saturating_sub(6) {
        let t = ((px * 255) / window_width.max(1)) as u32;
        let r = lerp((TITLE_LEFT >> 16) & 0xFF, (TITLE_RIGHT >> 16) & 0xFF, t);
        let g = lerp((TITLE_LEFT >> 8) & 0xFF, (TITLE_RIGHT >> 8) & 0xFF, t);
        let b = lerp(TITLE_LEFT & 0xFF, TITLE_RIGHT & 0xFF, t);
        framebuffer.fill_rect(x + 3 + px, y + 3, 1, title_height, (r << 16) | (g << 8) | b);
    }
    framebuffer.fill_rect(x + 6, y + 7, 12, 12, 0x000000);
    framebuffer.fill_rect(x + 8, y + 9, 8, 8, 0x00A8A8);
    framebuffer.draw_text_at(x + 24, y + 5, "larper terminal", TITLE_TEXT);

    let close_x = x + window_width - 24;
    bevel(framebuffer, close_x, y + 5, 16, 14, WINDOW, true);
    framebuffer.draw_text_at(close_x + 4, y + 3, "x", BLACK);

    let menu_y = y + title_height + 4;
    framebuffer.fill_rect(x + 3, menu_y, window_width - 6, 20, WINDOW);
    framebuffer.draw_text_at(x + 10, menu_y + 2, "File    Edit    View    Help", BLACK);

    let client_x = x + 6;
    let client_y = menu_y + 22;
    let client_width = window_width - 12;
    let client_height = window_height - (client_y - y) - 8;
    bevel(
        framebuffer,
        client_x,
        client_y,
        client_width,
        client_height,
        CLIENT,
        false,
    );
    framebuffer.fill_rect(
        client_x + 3,
        client_y + 3,
        client_width.saturating_sub(6),
        client_height.saturating_sub(6),
        CLIENT,
    );

    let text_x = client_x + 10;
    let text_y = client_y + 8;
    let columns = client_width.saturating_sub(20) / 8;
    let rows = client_height.saturating_sub(16) / 16;
    framebuffer.set_text_bounds(text_x, text_y, columns, rows);
    framebuffer.set_vga_color(0x0F);
}

fn inside(x: usize, y: usize, left: usize, top: usize, width: usize, height: usize) -> bool {
    x >= left && x < left + width && y >= top && y < top + height
}

fn show_about(framebuffer: &mut Framebuffer, state: &mut AboutWindow, width: usize, height: usize) {
    if state.visible {
        return;
    }
    state.x = (width.saturating_sub(ABOUT_WIDTH)) / 2;
    state.y = (height.saturating_sub(TASKBAR_HEIGHT + ABOUT_HEIGHT)) / 2;
    state.visible = true;
    framebuffer.hide_cursor();
    framebuffer.save_region(state.x, state.y, ABOUT_WIDTH, ABOUT_HEIGHT, unsafe {
        &mut *ABOUT_SAVE.get()
    });
    draw_about(framebuffer, state);
    framebuffer.show_cursor();
}

fn hide_about(framebuffer: &mut Framebuffer, state: &mut AboutWindow) {
    if !state.visible {
        return;
    }
    framebuffer.hide_cursor();
    framebuffer.restore_region(state.x, state.y, ABOUT_WIDTH, ABOUT_HEIGHT, unsafe {
        &*ABOUT_SAVE.get()
    });
    state.visible = false;
    framebuffer.show_cursor();
}

fn move_about(framebuffer: &mut Framebuffer, state: &mut AboutWindow, x: usize, y: usize) {
    if !state.visible || (state.x == x && state.y == y) {
        return;
    }
    framebuffer.hide_cursor();
    framebuffer.restore_region(state.x, state.y, ABOUT_WIDTH, ABOUT_HEIGHT, unsafe {
        &*ABOUT_SAVE.get()
    });
    state.x = x;
    state.y = y;
    framebuffer.save_region(state.x, state.y, ABOUT_WIDTH, ABOUT_HEIGHT, unsafe {
        &mut *ABOUT_SAVE.get()
    });
    draw_about(framebuffer, state);
    framebuffer.show_cursor();
}

fn draw_about(framebuffer: &mut Framebuffer, state: &AboutWindow) {
    let x = state.x;
    let y = state.y;
    framebuffer.fill_rect(x + 3, y + 3, ABOUT_WIDTH, ABOUT_HEIGHT, 0x005050);
    bevel(framebuffer, x, y, ABOUT_WIDTH, ABOUT_HEIGHT, WINDOW, true);
    framebuffer.fill_rect(x + 3, y + 3, ABOUT_WIDTH - 6, 22, 0x000080);
    framebuffer.draw_text_at(x + 10, y + 5, "About larper kernel", TITLE_TEXT);
    let close_x = x + ABOUT_WIDTH - 24;
    bevel(framebuffer, close_x, y + 5, 16, 14, WINDOW, true);
    framebuffer.draw_text_at(close_x + 4, y + 3, "x", BLACK);

    framebuffer.fill_rect(x + 12, y + 42, 48, 48, 0xFFC83D);
    framebuffer.fill_rect(x + 18, y + 48, 36, 36, 0x000080);
    framebuffer.fill_rect(x + 28, y + 56, 16, 20, 0xFFC83D);

    framebuffer.draw_text_at(x + 78, y + 46, "larper kernel 0.4.0", BLACK);
    framebuffer.draw_text_at(x + 78, y + 66, "ring-3 desktop prototype", BLACK);
    framebuffer.draw_text_at(x + 78, y + 86, "drag title bar to move", BLACK);
    framebuffer.draw_text_at(x + 78, y + 106, "click X or Start to close", BLACK);
    framebuffer.draw_text_at(x + 20, y + 132, "github.com/larperdev/", BLACK);
    framebuffer.draw_text_at(x + 20, y + 150, "larper-kernel", BLACK);
}

fn draw_desktop_icons(framebuffer: &mut Framebuffer) {
    // My Computer
    framebuffer.fill_rect(8, 16, 32, 24, 0xD8D8D8);
    framebuffer.fill_rect(11, 19, 26, 16, 0x008080);
    framebuffer.fill_rect(8, 40, 32, 8, 0xC0C0C0);
    framebuffer.fill_rect(20, 43, 8, 2, 0x404040);
    icon_label(framebuffer, 0, 54, "My Computer");

    // Recycle Bin
    framebuffer.fill_rect(12, 90, 22, 24, 0xD8D8D8);
    framebuffer.fill_rect(8, 84, 30, 6, 0xC0C0C0);
    framebuffer.fill_rect(14, 94, 2, 16, 0x808080);
    framebuffer.fill_rect(30, 94, 2, 16, 0x808080);
    framebuffer.fill_rect(20, 96, 2, 10, 0x808080);
    icon_label(framebuffer, 4, 120, "Recycle Bin");

    // Terminal
    framebuffer.fill_rect(8, 156, 32, 24, 0xC0C0C0);
    framebuffer.fill_rect(10, 159, 28, 18, 0x000000);
    framebuffer.fill_rect(13, 163, 16, 1, 0x00A8A8);
    framebuffer.fill_rect(13, 167, 20, 1, 0x00A8A8);
    framebuffer.fill_rect(13, 171, 12, 1, 0x00A8A8);
    icon_label(framebuffer, 12, 186, "Terminal");
}

fn icon_label(framebuffer: &mut Framebuffer, x: usize, y: usize, text: &str) {
    framebuffer.draw_text_at(x + 1, y + 1, text, 0x000000);
    framebuffer.draw_text_at(x, y, text, 0xFFFFFF);
}

fn draw_taskbar(framebuffer: &mut Framebuffer, width: usize, height: usize) {
    let y = height - TASKBAR_HEIGHT;
    framebuffer.fill_rect(0, y, width, TASKBAR_HEIGHT, WINDOW);
    framebuffer.fill_rect(0, y, width, 1, LIGHT);
    framebuffer.fill_rect(0, y + TASKBAR_HEIGHT - 1, width, 1, DARK);

    // Start button.
    bevel(framebuffer, 4, y + 4, 62, 24, WINDOW, true);
    framebuffer.fill_rect(8, y + 8, 14, 14, 0xFFC83D);
    framebuffer.fill_rect(11, y + 11, 8, 8, 0x000080);
    framebuffer.draw_text_at(26, y + 8, "Start", BLACK);

    // Active task button.
    bevel(framebuffer, 72, y + 4, 154, 24, WINDOW, false);
    framebuffer.fill_rect(78, y + 9, 12, 12, 0x000000);
    framebuffer.fill_rect(80, y + 11, 8, 8, 0x00A8A8);
    framebuffer.draw_text_at(96, y + 8, "larper terminal", BLACK);

    // Inset tray with live memory + ramfs readout.
    let (files, _, _) = ramfs::stats();
    let memory = frames::stats();
    let mouse_state = if mouse::is_enabled() {
        mouse::buttons()
    } else {
        0xFF
    };
    let status = alloc::format!(
        "ramfs {}  mem {}M  m{}",
        files,
        memory.free_frames as u64 * frames::FRAME_SIZE / (1024 * 1024),
        mouse_state
    );
    let tray_width = 190;
    let tray_x = width.saturating_sub(tray_width + 72);
    bevel(framebuffer, tray_x, y + 4, tray_width, 24, WINDOW, false);
    framebuffer.draw_text_at(tray_x + 8, y + 8, &status, BLACK);

    // Clock tray.
    let seconds = pit::uptime_ms() / 1000;
    let minutes = seconds / 60;
    let seconds = seconds % 60;
    let clock = alloc::format!("{:02}:{:02}", minutes % 100, seconds);
    let clock_x = width.saturating_sub(66);
    bevel(framebuffer, clock_x, y + 4, 62, 24, WINDOW, false);
    framebuffer.draw_text_at(clock_x + 10, y + 8, &clock, BLACK);
}

fn bevel(
    framebuffer: &mut Framebuffer,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    face: u32,
    raised: bool,
) {
    framebuffer.fill_rect(x, y, width, height, face);
    let (top_left, bottom_right) = if raised { (LIGHT, DARK) } else { (DARK, LIGHT) };
    framebuffer.fill_rect(x, y, width, 1, top_left);
    framebuffer.fill_rect(x, y, 1, height, top_left);
    framebuffer.fill_rect(x, y + height.saturating_sub(1), width, 1, bottom_right);
    framebuffer.fill_rect(x + width.saturating_sub(1), y, 1, height, bottom_right);
    if width > 2 && height > 2 {
        framebuffer.fill_rect(x + 1, y + 1, width - 2, 1, MID);
        framebuffer.fill_rect(x + 1, y + 1, 1, height - 2, MID);
        framebuffer.fill_rect(x + 1, y + height - 2, width - 2, 1, MID);
        framebuffer.fill_rect(x + width - 2, y + 1, 1, height - 2, MID);
    }
}

fn lerp(a: u32, b: u32, t: u32) -> u32 {
    a + (b.saturating_sub(a) * t) / 255
}
