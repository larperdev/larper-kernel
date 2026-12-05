use core::ptr;

use crate::multiboot::{available_memory, BootInfo};
use crate::sync::{SpinLock, SyncUnsafeCell};

pub const FRAME_SIZE: u64 = 4096;
pub const MAX_PHYSICAL: u64 = 0x10_0000_0000; // 64 GiB identity-mapped window
const FRAME_COUNT: usize = (MAX_PHYSICAL / FRAME_SIZE) as usize;
const BITMAP_BYTES: usize = FRAME_COUNT / 8;

static BITMAP: SyncUnsafeCell<[u8; BITMAP_BYTES]> = SyncUnsafeCell::new([0; BITMAP_BYTES]);
static STATE: SpinLock<AllocatorState> = SpinLock::new(AllocatorState::new());

struct AllocatorState {
    initialized: bool,
    free_frames: usize,
    usable_frames: usize,
    usable_bytes: u64,
    largest_region: u64,
    hint: usize,
}

impl AllocatorState {
    const fn new() -> Self {
        Self {
            initialized: false,
            free_frames: 0,
            usable_frames: 0,
            usable_bytes: 0,
            largest_region: 0,
            hint: 0,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Stats {
    pub total_frames: usize,
    pub free_frames: usize,
    pub used_frames: usize,
    pub usable_bytes: u64,
    pub largest_region: u64,
}

unsafe fn bitmap_ptr() -> *mut u8 {
    BITMAP.get().cast::<u8>()
}

unsafe fn mark_used_range(start: u64, end: u64) {
    let start = align_down(start);
    let end = align_up(end).min(MAX_PHYSICAL);
    if end <= start {
        return;
    }
    let first = (start / FRAME_SIZE) as usize;
    let last = (end / FRAME_SIZE) as usize;
    let bitmap = bitmap_ptr();
    for frame in first..last {
        *bitmap.add(frame / 8) |= 1 << (frame % 8);
    }
}

unsafe fn mark_free_range(start: u64, end: u64) {
    let start = align_up(start);
    let end = align_down(end).min(MAX_PHYSICAL);
    if end <= start {
        return;
    }
    let first = (start / FRAME_SIZE) as usize;
    let last = (end / FRAME_SIZE) as usize;
    let bitmap = bitmap_ptr();
    for frame in first..last {
        *bitmap.add(frame / 8) &= !(1 << (frame % 8));
    }
}

unsafe fn is_used(frame: usize) -> bool {
    let bitmap = bitmap_ptr();
    *bitmap.add(frame / 8) & (1 << (frame % 8)) != 0
}

unsafe fn set_used(frame: usize, used: bool) {
    let bitmap = bitmap_ptr();
    if used {
        *bitmap.add(frame / 8) |= 1 << (frame % 8);
    } else {
        *bitmap.add(frame / 8) &= !(1 << (frame % 8));
    }
}

fn align_down(value: u64) -> u64 {
    value & !(FRAME_SIZE - 1)
}

fn align_up(value: u64) -> u64 {
    (value + FRAME_SIZE - 1) & !(FRAME_SIZE - 1)
}

fn kernel_range() -> (u64, u64) {
    extern "C" {
        static _kernel_start: u8;
        static _kernel_end: u8;
    }
    unsafe {
        (
            &_kernel_start as *const u8 as u64,
            &_kernel_end as *const u8 as u64,
        )
    }
}

pub fn init(info: &BootInfo) {
    let mut state = STATE.lock();
    if state.initialized {
        return;
    }

    unsafe {
        ptr::write_bytes(bitmap_ptr(), 0xFF, BITMAP_BYTES);
    }

    if let Some(map) = info.memory_map() {
        for entry in map.entries() {
            if !entry.is_available() {
                continue;
            }
            let start = entry.base.max(0x10_0000);
            let end = match entry.base.checked_add(entry.length) {
                Some(end) => end.min(MAX_PHYSICAL),
                None => MAX_PHYSICAL,
            };
            if end > start {
                let aligned_start = align_up(start);
                let aligned_end = align_down(end);
                if aligned_end > aligned_start {
                    state.usable_frames += ((aligned_end - aligned_start) / FRAME_SIZE) as usize;
                }
                unsafe {
                    mark_free_range(start, end);
                }
            }
        }
    }

    let (kernel_start, kernel_end) = kernel_range();
    unsafe {
        mark_used_range(0, 0x10_0000); // real-mode/BIOS/VGA area
        mark_used_range(kernel_start, kernel_end);
        mark_used_range(info.address(), info.end_address());
    }
    info.for_each_module(|start, end, _| unsafe {
        mark_used_range(start as u64, end as u64);
    });

    let mut free_frames = 0usize;
    for frame in 0..FRAME_COUNT {
        if unsafe { !is_used(frame) } {
            free_frames += 1;
        }
    }

    let (usable_bytes, largest_region) = available_memory(info);
    state.free_frames = free_frames;
    state.usable_bytes = usable_bytes;
    state.largest_region = largest_region;
    state.hint = (kernel_end / FRAME_SIZE) as usize;
    state.initialized = true;
}
pub fn alloc_frame() -> Option<u64> {
    let mut state = STATE.lock();
    if !state.initialized || state.free_frames == 0 {
        return None;
    }

    let start = if state.hint >= FRAME_COUNT {
        0
    } else {
        state.hint
    };
    let mut frame = start;
    loop {
        if unsafe { !is_used(frame) } {
            unsafe {
                set_used(frame, true);
            }
            state.free_frames -= 1;
            state.hint = frame + 1;
            return Some(frame as u64 * FRAME_SIZE);
        }
        frame += 1;
        if frame >= FRAME_COUNT {
            frame = 0;
        }
        if frame == start {
            return None;
        }
    }
}

pub fn free_frame(address: u64) -> bool {
    if !address.is_multiple_of(FRAME_SIZE) || address >= MAX_PHYSICAL {
        return false;
    }
    let frame = (address / FRAME_SIZE) as usize;
    let mut state = STATE.lock();
    if !state.initialized || unsafe { !is_used(frame) } {
        return false;
    }
    unsafe {
        set_used(frame, false);
    }
    state.free_frames += 1;
    state.hint = state.hint.min(frame);
    true
}

pub fn stats() -> Stats {
    let state = STATE.lock();
    Stats {
        total_frames: state.usable_frames,
        free_frames: state.free_frames,
        used_frames: state.usable_frames.saturating_sub(state.free_frames),
        usable_bytes: state.usable_bytes,
        largest_region: state.largest_region,
    }
}
