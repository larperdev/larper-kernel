//! Graphical shell chrome: wallpaper, status bars, framed terminal, cursor.

use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{mouse, pit};
use crate::console;
use crate::memory::frames;
use crate::ramfs;

const TOP_HEIGHT: usize = 48;
const BOTTOM_HEIGHT: usize = 48;
const PANEL_MARGIN: usize = 16;
const ACCENT: u32 = 0x4C7DFF;
const GOLD: u32 = 0xFFC83D;
const TEXT: u32 = 0xD7E0F4;
const MUTED: u32 = 0x7E8AAE;

static LAST_SECOND: AtomicU64 = AtomicU64::new(u64::MAX);

pub fn init() {
    let _ = console::with_framebuffer(|framebuffer| {
        let Some((width, height)) = framebuffer.dimensions() else {
            return;
        };
        draw_wallpaper(framebuffer, width, height);
        draw_chrome(framebuffer, width, height);
        draw_clock(framebuffer, width);
        draw_status(framebuffer, width, height);
        framebuffer.enable_cursor(width / 2, height / 2);
    });
}

pub fn refresh() {
    let _ = console::with_framebuffer(|framebuffer| {
        let Some((width, height)) = framebuffer.dimensions() else {
            return;
        };
        framebuffer.hide_cursor();
        draw_clock(framebuffer, width);
        draw_status(framebuffer, width, height);
        framebuffer.show_cursor();
    });
}

pub fn tick() {
    let (dx, dy) = mouse::take_delta();
    if dx != 0 || dy != 0 {
        let _ = console::with_framebuffer(|framebuffer| {
            framebuffer.move_cursor(dx, dy);
        });
    }

    let second = pit::uptime_ms() / 1000;
    if LAST_SECOND.swap(second, Ordering::Relaxed) != second {
        refresh();
    }
}

fn draw_wallpaper(
    framebuffer: &mut crate::drivers::framebuffer::Framebuffer,
    width: usize,
    height: usize,
) {
    for y in 0..height {
        let t = y as u32;
        let r = 8 + t * 18 / height as u32;
        let g = 10 + t * 25 / height as u32;
        let b = 24 + t * 48 / height as u32;
        framebuffer.fill_rect(0, y, width, 1, (r << 16) | (g << 8) | b);
    }

    for y in (0..height).step_by(48) {
        for x in (0..width).step_by(48) {
            framebuffer.fill_rect(x, y, 1, 1, 0x1C2846);
        }
    }
}

fn draw_chrome(
    framebuffer: &mut crate::drivers::framebuffer::Framebuffer,
    width: usize,
    height: usize,
) {
    framebuffer.fill_rect(0, 0, width, TOP_HEIGHT, 0x10162A);
    framebuffer.fill_rect(0, TOP_HEIGHT - 1, width, 1, ACCENT);
    framebuffer.fill_rect(16, 14, 20, 20, GOLD);
    framebuffer.fill_rect(20, 18, 12, 12, 0x10162A);
    framebuffer.draw_text_at(
        46,
        16,
        concat!("larper kernel ", env!("CARGO_PKG_VERSION")),
        0xFFFFFF,
    );
    // Right-side chrome is drawn by draw_clock.

    let panel_y = TOP_HEIGHT + 8;
    let panel_height = height - panel_y - BOTTOM_HEIGHT - 8;
    framebuffer.fill_rect(
        PANEL_MARGIN,
        panel_y,
        width - PANEL_MARGIN * 2,
        panel_height,
        0x05070D,
    );
    framebuffer.stroke_rect(
        PANEL_MARGIN,
        panel_y,
        width - PANEL_MARGIN * 2,
        panel_height,
        ACCENT,
    );
    framebuffer.stroke_rect(
        PANEL_MARGIN + 1,
        panel_y + 1,
        width - PANEL_MARGIN * 2 - 2,
        panel_height - 2,
        0x1A2C54,
    );

    let text_x = PANEL_MARGIN + 16;
    let text_y = panel_y + 16;
    let columns = (width - PANEL_MARGIN * 2 - 32) / 8;
    let rows = (panel_height - 32) / 16;
    framebuffer.set_text_bounds(text_x, text_y, columns, rows);

    framebuffer.fill_rect(0, height - BOTTOM_HEIGHT, width, BOTTOM_HEIGHT, 0x10162A);
    framebuffer.fill_rect(0, height - BOTTOM_HEIGHT, width, 1, 0x1A2C54);
}

fn draw_clock(framebuffer: &mut crate::drivers::framebuffer::Framebuffer, width: usize) {
    let seconds = pit::uptime_ms() / 1000;
    let minutes = seconds / 60;
    let seconds = seconds % 60;
    framebuffer.fill_rect(width - 160, 1, 160, TOP_HEIGHT - 2, 0x10162A);
    // Right-side chrome is drawn by draw_clock.
    framebuffer.draw_text_at(
        width - 58,
        16,
        &alloc::format!("{:02}:{:02}", minutes, seconds),
        TEXT,
    );
}

fn draw_status(
    framebuffer: &mut crate::drivers::framebuffer::Framebuffer,
    width: usize,
    height: usize,
) {
    let y = height - BOTTOM_HEIGHT + 16;
    framebuffer.fill_rect(
        1,
        height - BOTTOM_HEIGHT + 1,
        width - 2,
        BOTTOM_HEIGHT - 2,
        0x10162A,
    );

    let (files, used, _) = ramfs::stats();
    let memory = frames::stats();
    let mut cursor = framebuffer.cursor_position();
    if !mouse::is_enabled() {
        cursor = (0, 0);
    }

    let status = alloc::format!(
        "ramfs {} files / {} B    mem {} MiB free    mouse {},{} btn {}",
        files,
        used,
        memory.free_frames as u64 * frames::FRAME_SIZE / (1024 * 1024),
        cursor.0,
        cursor.1,
        mouse::buttons()
    );
    framebuffer.draw_text_at(16, y, &status, MUTED);

    if !mouse::is_enabled() {
        framebuffer.draw_text_at(width.saturating_sub(88), y, "mouse: off", MUTED);
    }
}
