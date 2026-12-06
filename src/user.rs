//! A tiny ring-3 init program and the kernel-side handoff into user mode.

use core::arch::{asm, global_asm};
use core::ptr;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::gdt;
use crate::memory::{frames, paging};
use crate::println;

global_asm!(include_str!("user_program.s"), options(att_syntax));
global_asm!(include_str!("user_entry.s"), options(att_syntax));

extern "C" {
    static user_program_start: u8;
    static user_program_end: u8;
    fn user_mode_entry(entry: u64, stack: u64, cs: u64, ds: u64);
    fn user_mode_start(entry: u64, stack: u64, cs: u64, ds: u64) -> !;
    fn user_mode_start_arg(entry: u64, stack: u64, cs: u64, ds: u64, argument: u64) -> !;
    fn user_mode_resume();
}

pub const USER_CODE: u64 = paging::HIGHER_HALF;
pub const USER_STACK: u64 = paging::HIGHER_HALF + paging::PAGE_SIZE;
pub const USER_SIZE: u64 = 64 * 1024 * 1024;
/// Anonymous per-process heap window (PML4 slot 320).  `SYS_MMAP` bumps a
/// pointer through this range; code and stack stay in slot 256.
pub const USER_HEAP: u64 = 0xFFFF_A000_0000_0000;
pub const USER_HEAP_SIZE: u64 = 2 * 1024 * 1024 * 1024;
/// Per-thread user stacks live in their own window so helper threads can run
/// on APs with the process's CR3.
pub const USER_THREAD_STACKS: u64 = 0xFFFF_B000_0000_0000;
pub const USER_THREAD_STACK_SIZE: u64 = 4 * 1024 * 1024;
/// One slot per possible CPU: the Stockfish helper pool creates at most one
/// helper per online AP.
pub const USER_THREAD_STACK_SLOTS: usize = 64;

static THREAD_STACK_SLOTS: AtomicU64 = AtomicU64::new(0);

pub fn alloc_thread_stack_slot() -> Option<usize> {
    loop {
        let used = THREAD_STACK_SLOTS.load(Ordering::Acquire);
        let free = (!used).trailing_zeros() as usize;
        if free >= USER_THREAD_STACK_SLOTS {
            return None;
        }
        let bit = 1u64 << free;
        if THREAD_STACK_SLOTS
            .compare_exchange_weak(used, used | bit, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return Some(free);
        }
    }
}

pub fn free_thread_stack_slot(slot: usize) {
    if slot < USER_THREAD_STACK_SLOTS {
        THREAD_STACK_SLOTS.fetch_and(!(1u64 << slot), Ordering::AcqRel);
    }
}

/// Run the embedded init binary in ring 3.  Returns true when it exits through
/// the syscall gate and control returns to the kernel shell.
pub fn run() -> bool {
    let start = unsafe { &user_program_start as *const u8 as usize };
    let end = unsafe { &user_program_end as *const u8 as usize };
    if end <= start || end - start > paging::PAGE_SIZE as usize {
        return false;
    }
    let size = end - start;

    let code_frame = match frames::alloc_frame() {
        Some(frame) => frame,
        None => return false,
    };
    let stack_frame = match frames::alloc_frame() {
        Some(frame) => frame,
        None => {
            frames::free_frame(code_frame);
            return false;
        }
    };

    unsafe {
        ptr::write_bytes(code_frame as *mut u8, 0, paging::PAGE_SIZE as usize);
        ptr::write_bytes(stack_frame as *mut u8, 0, paging::PAGE_SIZE as usize);
        ptr::copy_nonoverlapping(start as *const u8, code_frame as *mut u8, size);
    }

    if paging::map_user_page(USER_CODE, code_frame, false).is_err() {
        frames::free_frame(code_frame);
        frames::free_frame(stack_frame);
        return false;
    }
    if paging::map_user_page(USER_STACK, stack_frame, true).is_err() {
        let _ = paging::unmap_page(USER_CODE);
        frames::free_frame(code_frame);
        frames::free_frame(stack_frame);
        return false;
    }

    println!("init: entering ring 3");
    unsafe {
        user_mode_entry(
            USER_CODE,
            USER_STACK + paging::PAGE_SIZE,
            gdt::USER_CODE_SELECTOR as u64,
            gdt::USER_DATA_SELECTOR as u64,
        );
    }
    println!("init: returned to ring 0");

    let _ = paging::unmap_page(USER_CODE);
    let _ = paging::unmap_page(USER_STACK);
    frames::free_frame(code_frame);
    frames::free_frame(stack_frame);
    true
}

/// Called from the syscall handler; abandons the user interrupt frame and
/// restores the kernel state saved by user_mode_entry.
pub fn exit_to_kernel() -> ! {
    unsafe {
        asm!("jmp {}", sym user_mode_resume, options(noreturn));
    }
}

/// Start a scheduled user task and never return to the kernel trampoline.
/// TSS.rsp0 must already point at this task's kernel stack.
pub fn start(entry: u64, stack: u64) -> ! {
    unsafe {
        user_mode_start(
            entry,
            stack,
            gdt::USER_CODE_SELECTOR as u64,
            gdt::USER_DATA_SELECTOR as u64,
        );
    }
}

/// Start a user thread and pass `argument` in RDI to its entry function.
pub fn start_with_arg(entry: u64, stack: u64, argument: u64) -> ! {
    unsafe {
        user_mode_start_arg(
            entry,
            stack,
            gdt::USER_CODE_SELECTOR as u64,
            gdt::USER_DATA_SELECTOR as u64,
            argument,
        );
    }
}

pub fn self_test() -> bool {
    run()
}
