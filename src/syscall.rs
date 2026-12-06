//! Minimal ring-3 syscall interface: `int 0x80` with the call number in RAX.

use core::slice;

use crate::arch::idt::InterruptFrame;
use crate::arch::{mouse, pit};
use crate::console;
use crate::input;
use crate::memory::{frames, heap, paging};
use crate::ramfs;
use crate::sync::SpinLock;
use crate::user;

const SYS_WRITE: u64 = 1;
const SYS_EXIT: u64 = 2;
const SYS_TICKS: u64 = 3;
const SYS_READ_FILE: u64 = 4;
const SYS_FB_INFO: u64 = 5;
const SYS_KEY: u64 = 6;
const SYS_MOUSE: u64 = 7;
const SYS_YIELD: u64 = 8;
const SYS_MMAP: u64 = 10;
const SYS_OPEN: u64 = 11;
const SYS_READ: u64 = 12;
const SYS_WRITE_FD: u64 = 13;
const SYS_CLOSE: u64 = 14;
const SYS_CHANNEL_CREATE: u64 = 15;
const SYS_CHANNEL_SEND: u64 = 16;
const SYS_CHANNEL_RECV: u64 = 17;
const SYS_CHANNEL_CLOSE: u64 = 18;
const SYS_SERVICE_REGISTER: u64 = 19;
const SYS_SERVICE_LOOKUP: u64 = 20;
const SYS_SYSINFO: u64 = 21;
const SYS_TASKS: u64 = 22;
const SYS_MODULE_MAP: u64 = 23;
const SYS_DEBUG_WRITE: u64 = 24;
const SYS_THREAD_CREATE: u64 = 25;
const SYS_THREAD_PARK: u64 = 26;
const SYS_THREAD_UNPARK: u64 = 27;
const SYS_CPU_COUNT: u64 = 28;
const SYS_FAT_READ: u64 = 29;
const SYS_FAT_WRITE: u64 = 30;
const SYS_SLEEP: u64 = 31;
const SYS_GRAPHICS: u64 = 32;
const FB_USER_BASE: u64 = 0xFFFF_9000_0000_0000;

static MODULE: SpinLock<Option<(u64, u64)>> = SpinLock::new(None);

pub fn set_nnue_module(start: u64, end: u64) {
    *MODULE.lock() = Some((start, end));
}

pub fn nnue_module_present() -> bool {
    MODULE.lock().is_some()
}

fn sys_module_map(base: u64) -> u64 {
    let Some((start, end)) = *MODULE.lock() else {
        return u64::MAX;
    };
    if end <= start || base < paging::HIGHER_HALF || (base >> 48) != 0xFFFF {
        return u64::MAX;
    }
    let size = end - start;
    if base.checked_add(size).is_none() {
        return u64::MAX;
    }
    let mut offset = 0u64;
    while offset < size {
        if paging::map_user_page(base + offset, start + offset, false).is_err() {
            return u64::MAX;
        }
        offset += paging::PAGE_SIZE;
    }
    size
}

#[repr(C)]
struct UserFbInfo {
    base: u64,
    width: u32,
    height: u32,
    pitch: u32,
    bpp: u32,
}

#[repr(C)]
struct UserSysInfo {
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

#[repr(C)]
struct UserTaskInfo {
    id: u64,
    name: [u8; 16],
    name_len: u32,
    kind: u32,
    state: u32,
    reserved: u32,
    runtime_ticks: u64,
    switches: u64,
}

#[repr(C)]
struct UserMouseInfo {
    dx: i32,
    dy: i32,
    buttons: u32,
    press_dx: i32,
    press_dy: i32,
    pressed: u32,
}

pub fn dispatch(frame: *mut InterruptFrame) {
    let frame = unsafe { &mut *frame };
    if crate::smp::current_index() != 0 {
        crate::ap_sched::dispatch(frame);
        return;
    }
    frame.rax = match frame.rax {
        SYS_WRITE => sys_write(frame.rdi, frame.rsi as usize),
        SYS_EXIT => {
            if crate::sched::current_is_user() {
                crate::sched::exit_current_user(frame.rdi)
            } else {
                user::exit_to_kernel()
            }
        }
        SYS_TICKS => pit::ticks(),
        SYS_READ_FILE => {
            sys_read_file(frame.rdi, frame.rsi as usize, frame.rdx, frame.rcx as usize)
        }
        SYS_FB_INFO => sys_fb_info(frame.rdi),
        SYS_KEY => crate::input::read_byte()
            .map(|byte| byte as u64)
            .unwrap_or(u64::MAX),
        SYS_MOUSE => sys_mouse(frame.rdi),
        SYS_MMAP => crate::sched::mmap(frame.rdi),
        SYS_OPEN => sys_open(frame.rdi, frame.rsi as usize),
        SYS_READ => sys_read(frame.rdi, frame.rsi, frame.rdx as usize),
        SYS_WRITE_FD => sys_write_fd(frame.rdi, frame.rsi, frame.rdx as usize),
        SYS_CLOSE => crate::sched::close_file(frame.rdi),
        SYS_CHANNEL_CREATE => crate::ipc::create(crate::sched::current_id()).unwrap_or(u64::MAX),
        SYS_CHANNEL_SEND => sys_channel_send(frame.rdi, frame.rsi, frame.rdx as usize),
        SYS_CHANNEL_RECV => sys_channel_recv(frame.rdi, frame.rsi, frame.rdx as usize),
        SYS_CHANNEL_CLOSE => crate::ipc::close(frame.rdi, crate::sched::current_id()) as u64,
        SYS_SERVICE_REGISTER => sys_service_register(frame.rdi, frame.rsi as usize, frame.rdx),
        SYS_SERVICE_LOOKUP => sys_service_lookup(frame.rdi, frame.rsi as usize),
        SYS_SYSINFO => sys_sysinfo(frame.rdi),
        SYS_TASKS => sys_tasks(frame.rdi, frame.rsi as usize),
        SYS_MODULE_MAP => sys_module_map(frame.rdi),
        SYS_DEBUG_WRITE => sys_debug_write(frame.rdi, frame.rsi as usize),
        SYS_THREAD_CREATE => sys_thread_create(frame.rdi, frame.rsi),
        SYS_THREAD_PARK => u64::MAX,
        SYS_THREAD_UNPARK => crate::ap_sched::unpark(frame.rdi) as u64,
        SYS_CPU_COUNT => crate::smp::online_count() as u64,
        SYS_FAT_READ => sys_fat_read(frame.rdi, frame.rsi as usize, frame.rdx, frame.r10 as usize),
        SYS_FAT_WRITE => {
            sys_fat_write(frame.rdi, frame.rsi as usize, frame.rdx, frame.r10 as usize)
        }
        SYS_SLEEP => {
            crate::sched::sleep_ticks(frame.rdi.clamp(1, 100));
            0
        }
        SYS_GRAPHICS => {
            crate::console::set_graphics(frame.rdi != 0);
            0
        }
        SYS_YIELD => {
            let switched = if crate::sched::started() {
                crate::sched::yield_now()
            } else {
                false
            };
            if !switched {
                let start = pit::ticks();
                let now = crate::arch::cpu::tsc_ms();
                let last = pit::last_tick_ms();
                if last != 0 && now.saturating_sub(last) <= 20 {
                    unsafe {
                        core::arch::asm!("sti; hlt; cli", options(nomem, nostack, preserves_flags));
                    }
                    crate::sched::note_idle(pit::ticks().saturating_sub(start));
                } else {
                    // Firmware may leave both the PIT/PIC and the BSP LAPIC
                    // timer silent.  Keep the user loop polling input rather
                    // than halting forever with no interrupt source.
                    unsafe {
                        core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
                    }
                    for _ in 0..100_000 {
                        core::hint::spin_loop();
                    }
                    unsafe {
                        core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
                    }
                }
            }
            0
        }
        _ => u64::MAX,
    };
}

fn user_region(pointer: u64, length: usize) -> bool {
    let Some(end) = pointer.checked_add(length as u64) else {
        return false;
    };
    let code = pointer >= user::USER_CODE && end <= user::USER_CODE + user::USER_SIZE;
    let heap = pointer >= user::USER_HEAP && end <= user::USER_HEAP + user::USER_HEAP_SIZE;
    let stacks = pointer >= user::USER_THREAD_STACKS
        && end
            <= user::USER_THREAD_STACKS
                + user::USER_THREAD_STACK_SIZE * user::USER_THREAD_STACK_SLOTS as u64;
    code || heap || stacks
}

fn user_range(pointer: u64, length: usize) -> Option<&'static [u8]> {
    if length > 4096 || !user_region(pointer, length) {
        return None;
    }
    Some(unsafe { slice::from_raw_parts(pointer as *const u8, length) })
}

fn user_range_mut(pointer: u64, length: usize) -> Option<&'static mut [u8]> {
    if length > 4096 || !user_region(pointer, length) {
        return None;
    }
    Some(unsafe { slice::from_raw_parts_mut(pointer as *mut u8, length) })
}

fn sys_open(path_pointer: u64, path_length: usize) -> u64 {
    if path_length == 0 || path_length > 127 {
        return u64::MAX;
    }
    let Some(bytes) = user_range(path_pointer, path_length) else {
        return u64::MAX;
    };
    let Ok(path) = core::str::from_utf8(bytes) else {
        return u64::MAX;
    };
    crate::sched::open_file(path)
}

fn sys_read(fd: u64, pointer: u64, length: usize) -> u64 {
    let Some(buffer) = user_range_mut(pointer, length) else {
        return u64::MAX;
    };
    if fd == 0 {
        if length == 0 {
            return 0;
        }
        loop {
            if let Some(byte) = input::read_byte() {
                buffer[0] = byte;
                return 1;
            }
            unsafe {
                core::arch::asm!("sti; hlt; cli", options(nomem, nostack, preserves_flags));
            }
        }
    }
    if fd >= 3 {
        return crate::sched::read_file(fd, buffer);
    }
    u64::MAX
}

fn sys_write_fd(fd: u64, pointer: u64, length: usize) -> u64 {
    if fd != 1 && fd != 2 {
        return u64::MAX;
    }
    let Some(bytes) = user_range(pointer, length) else {
        return u64::MAX;
    };
    console::write_bytes(bytes);
    length as u64
}

fn sys_sysinfo(pointer: u64) -> u64 {
    let Some(output) = user_range_mut(pointer, core::mem::size_of::<UserSysInfo>()) else {
        return u64::MAX;
    };
    let ticks = pit::ticks();
    let scheduler = crate::sched::stats();
    let memory = frames::stats();
    let heap = heap::stats();
    let ramfs = crate::ramfs::stats();
    let ap = crate::ap_sched::stats();
    let idle = scheduler.idle_ticks.min(ticks);
    let cpu_permille = ((ticks - idle) * 1000).checked_div(ticks).unwrap_or(0);
    let info = UserSysInfo {
        ticks,
        idle_ticks: idle,
        cpu_permille,
        free_frames: memory.free_frames as u64,
        total_frames: memory.total_frames as u64,
        heap_free: heap.free as u64,
        heap_size: heap.heap_size as u64,
        tasks: scheduler.tasks as u64,
        switches: scheduler.switches,
        preemptions: scheduler.preemptions,
        user_preemptions: scheduler.user_preemptions,
        user_exits: scheduler.user_exits,
        ramfs_files: ramfs.0 as u64,
        ramfs_used: ramfs.1 as u64,
        ramfs_total: ramfs.2 as u64,
        online_cpus: crate::smp::online_count() as u64,
        ap_tasks: ap.tasks as u64,
        ap_ticks: ap.ticks,
        ap_switches: ap.switches,
    };
    let bytes = unsafe {
        core::slice::from_raw_parts(
            &info as *const UserSysInfo as *const u8,
            core::mem::size_of::<UserSysInfo>(),
        )
    };
    output[..bytes.len()].copy_from_slice(bytes);
    0
}

fn sys_tasks(pointer: u64, capacity: usize) -> u64 {
    let capacity = capacity.min(crate::sched::MAX_TASKS);
    if capacity == 0 {
        return 0;
    }
    let Some(output) = user_range_mut(pointer, capacity * core::mem::size_of::<UserTaskInfo>())
    else {
        return u64::MAX;
    };
    let mut tasks = [crate::sched::TaskInfo::empty(); crate::sched::MAX_TASKS];
    let count = crate::sched::snapshot(&mut tasks).min(capacity);
    for (index, task) in tasks[..count].iter().enumerate() {
        let state = match task.state {
            "ready" => 0,
            "running" => 1,
            "blocked" => 2,
            "dead" => 3,
            _ => 4,
        };
        let info = UserTaskInfo {
            id: task.id,
            name: task.name,
            name_len: task.name_len as u32,
            kind: if task.user { 1 } else { 0 },
            state,
            reserved: 0,
            runtime_ticks: task.runtime_ticks,
            switches: task.switches,
        };
        let bytes = unsafe {
            core::slice::from_raw_parts(
                &info as *const UserTaskInfo as *const u8,
                core::mem::size_of::<UserTaskInfo>(),
            )
        };
        let offset = index * core::mem::size_of::<UserTaskInfo>();
        output[offset..offset + bytes.len()].copy_from_slice(bytes);
    }
    count as u64
}

fn sys_channel_send(id: u64, pointer: u64, length: usize) -> u64 {
    if length > crate::ipc::MESSAGE_SIZE {
        return u64::MAX;
    }
    let Some(bytes) = user_range(pointer, length) else {
        return u64::MAX;
    };
    let mut buffer = [0u8; crate::ipc::MESSAGE_SIZE];
    buffer[..length].copy_from_slice(bytes);
    match crate::ipc::send(id, &buffer[..length]) {
        Ok(()) => 0,
        Err(_) => u64::MAX,
    }
}

fn sys_channel_recv(id: u64, pointer: u64, capacity: usize) -> u64 {
    if capacity > crate::ipc::MESSAGE_SIZE {
        return u64::MAX;
    }
    let Some(output) = user_range_mut(pointer, capacity) else {
        return u64::MAX;
    };
    let mut buffer = [0u8; crate::ipc::MESSAGE_SIZE];
    match crate::ipc::receive(id, &mut buffer[..capacity]) {
        Ok(length) => {
            output[..length].copy_from_slice(&buffer[..length]);
            length as u64
        }
        Err(_) => u64::MAX,
    }
}

fn sys_service_register(pointer: u64, length: usize, channel: u64) -> u64 {
    if length == 0 || length >= 16 {
        return u64::MAX;
    }
    let Some(bytes) = user_range(pointer, length) else {
        return u64::MAX;
    };
    if crate::ipc::register(bytes, channel) {
        0
    } else {
        u64::MAX
    }
}

fn sys_service_lookup(pointer: u64, length: usize) -> u64 {
    if length == 0 || length >= 16 {
        return u64::MAX;
    }
    let Some(bytes) = user_range(pointer, length) else {
        return u64::MAX;
    };
    crate::ipc::lookup(bytes).unwrap_or(u64::MAX)
}

fn sys_fb_info(info_pointer: u64) -> u64 {
    let Some((physical, pitch, width, height, bpp)) =
        console::with_framebuffer(|fb| fb.physical_info()).flatten()
    else {
        return u64::MAX;
    };
    if !matches!(bpp, 16 | 24 | 32)
        || info_pointer < user::USER_CODE
        || info_pointer
            .checked_add(core::mem::size_of::<UserFbInfo>() as u64)
            .is_none_or(|end| end > user::USER_CODE + user::USER_SIZE)
    {
        return u64::MAX;
    }
    let byte_size = pitch as u64 * height as u64;
    let pages = byte_size.div_ceil(paging::PAGE_SIZE);
    let page_base = physical & !(paging::PAGE_SIZE - 1);
    for page in 0..pages {
        let virt = FB_USER_BASE + page * paging::PAGE_SIZE;
        let _ = paging::unmap_page(virt);
        if paging::map_user_page(virt, page_base + page * paging::PAGE_SIZE, true).is_err() {
            return u64::MAX;
        }
    }
    let info = UserFbInfo {
        base: FB_USER_BASE + (physical & (paging::PAGE_SIZE - 1)),
        width,
        height,
        pitch,
        bpp: bpp as u32,
    };
    unsafe {
        (info_pointer as *mut UserFbInfo).write_volatile(info);
    }
    0
}

fn sys_mouse(pointer: u64) -> u64 {
    if pointer < user::USER_CODE
        || pointer
            .checked_add(core::mem::size_of::<UserMouseInfo>() as u64)
            .is_none_or(|end| end > user::USER_CODE + user::USER_SIZE)
    {
        return u64::MAX;
    }
    mouse::poll();
    let (dx, dy) = mouse::take_delta();
    let (press_dx, press_dy, pressed) = mouse::take_press();
    let info = UserMouseInfo {
        dx,
        dy,
        buttons: mouse::buttons() as u32,
        press_dx,
        press_dy,
        pressed: pressed as u32,
    };
    unsafe {
        (pointer as *mut UserMouseInfo).write_volatile(info);
    }
    0
}

static NEXT_THREAD_CPU: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(1);

fn sys_thread_create(entry: u64, argument: u64) -> u64 {
    use core::sync::atomic::Ordering;

    if crate::smp::online_count() <= 1 {
        return u64::MAX;
    }
    let Some(cr3) = crate::sched::current_cr3() else {
        return u64::MAX;
    };

    let mut cpu = NEXT_THREAD_CPU.fetch_add(1, Ordering::Relaxed) % crate::acpi::MAX_CPUS;
    for _ in 0..crate::acpi::MAX_CPUS {
        if cpu != 0 && crate::smp::is_online(cpu) {
            break;
        }
        cpu = (cpu + 1) % crate::acpi::MAX_CPUS;
    }
    if cpu == 0 || !crate::smp::is_online(cpu) {
        return u64::MAX;
    }

    let Some(slot) = user::alloc_thread_stack_slot() else {
        return u64::MAX;
    };
    let base = user::USER_THREAD_STACKS + slot as u64 * user::USER_THREAD_STACK_SIZE;
    let pages = user::USER_THREAD_STACK_SIZE / crate::memory::paging::PAGE_SIZE;
    let mut mapped = 0u64;
    while mapped < pages {
        let Some(frame) = crate::memory::frames::alloc_frame() else {
            break;
        };
        unsafe {
            core::ptr::write_bytes(
                frame as *mut u8,
                0,
                crate::memory::paging::PAGE_SIZE as usize,
            );
        }
        let address = base + mapped * crate::memory::paging::PAGE_SIZE;
        if crate::memory::paging::map_user_page_in(cr3, address, frame, true).is_err() {
            crate::memory::frames::free_frame(frame);
            break;
        }
        mapped += 1;
    }
    if mapped != pages {
        let mut undo = 0u64;
        while undo < mapped {
            let address = base + undo * crate::memory::paging::PAGE_SIZE;
            if let Some(frame) = crate::memory::paging::unmap_page_in(cr3, address) {
                crate::memory::frames::free_frame(frame);
            }
            undo += 1;
        }
        user::free_thread_stack_slot(slot);
        return u64::MAX;
    }

    // A normal function entry expects RSP % 16 == 8 after the call pushes
    // the return address.  Leave the same shape so aligned SSE spills work.
    let stack_top = base + user::USER_THREAD_STACK_SIZE - 8;
    match crate::ap_sched::spawn_user_thread_stack_on(
        cpu,
        b"sfthread",
        entry,
        stack_top,
        cr3,
        argument,
        base,
        pages,
        slot as u8,
    ) {
        Some(id) => id,
        None => {
            let mut undo = 0u64;
            while undo < pages {
                let address = base + undo * crate::memory::paging::PAGE_SIZE;
                if let Some(frame) = crate::memory::paging::unmap_page_in(cr3, address) {
                    crate::memory::frames::free_frame(frame);
                }
                undo += 1;
            }
            user::free_thread_stack_slot(slot);
            u64::MAX
        }
    }
}

pub(crate) fn debug_write_user(pointer: u64, length: usize) -> u64 {
    sys_debug_write(pointer, length)
}

fn sys_debug_write(pointer: u64, length: usize) -> u64 {
    let Some(bytes) = user_range(pointer, length) else {
        return u64::MAX;
    };
    crate::drivers::serial::emergency_write_bytes(bytes);
    length as u64
}

fn sys_write(pointer: u64, length: usize) -> u64 {
    let Some(bytes) = user_range(pointer, length) else {
        return u64::MAX;
    };
    console::write_bytes(bytes);
    length as u64
}

fn fat_path(pointer: u64, length: usize) -> Option<&'static str> {
    if length == 0 || length > 127 {
        return None;
    }
    let bytes = user_range(pointer, length)?;
    core::str::from_utf8(bytes).ok()
}

fn sys_fat_read(path_pointer: u64, path_length: usize, buffer: u64, capacity: usize) -> u64 {
    if capacity == 0 || capacity > 4096 {
        return u64::MAX;
    }
    let Some(path) = fat_path(path_pointer, path_length) else {
        return u64::MAX;
    };
    let Some(destination) = user_range_mut(buffer, capacity) else {
        return u64::MAX;
    };
    match crate::drivers::fat32::read_file(path, 0, destination) {
        Ok(length) => length as u64,
        Err(_) => u64::MAX,
    }
}

fn sys_fat_write(path_pointer: u64, path_length: usize, data_pointer: u64, length: usize) -> u64 {
    if length > 4096 {
        return u64::MAX;
    }
    let Some(path) = fat_path(path_pointer, path_length) else {
        return u64::MAX;
    };
    let Some(data) = user_range(data_pointer, length) else {
        return u64::MAX;
    };
    match crate::drivers::fat32::write_file(path, data) {
        Ok(_) => 0,
        Err(_) => u64::MAX,
    }
}

fn sys_read_file(path_pointer: u64, path_length: usize, buffer: u64, capacity: usize) -> u64 {
    if path_length == 0 || path_length > 128 || capacity == 0 || capacity > 4096 {
        return u64::MAX;
    }
    let Some(path_bytes) = user_range(path_pointer, path_length) else {
        return u64::MAX;
    };
    let Ok(path) = core::str::from_utf8(path_bytes) else {
        return u64::MAX;
    };
    let Some(destination) = user_range_mut(buffer, capacity) else {
        return u64::MAX;
    };
    match ramfs::read(path, destination) {
        Some(length) => length as u64,
        None => u64::MAX,
    }
}
