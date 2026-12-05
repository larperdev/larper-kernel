use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::alloc::Layout;

use crate::arch::{cpu, gdt, idt, interrupts, keyboard, pit, rtc};
use crate::drivers::{ata, pci};
use crate::ipc;
use crate::memory::{frames, heap, paging};
use crate::println;
use crate::ramfs;
use crate::sched;
use crate::user;

pub fn run(automatic: bool) -> bool {
    println!();
    println!("=== larper kernel self-test ===");
    let mut failures = 0usize;
    let heap_baseline = heap::stats().allocated;

    test(
        &mut failures,
        "keyboard scan-code translation",
        keyboard::self_test(),
    );
    test(&mut failures, "cpuid leaves", cpu::self_test());
    test(&mut failures, "CMOS RTC", rtc::self_test());
    test(&mut failures, "PCI enumeration", pci::self_test());
    test(&mut failures, "ATA PIO sector read", ata::self_test());
    test(&mut failures, "GDT and TSS", gdt::self_test());
    test(&mut failures, "IDT", idt::self_test());

    if !interrupts::are_enabled() {
        test(&mut failures, "interrupts enabled", false);
    } else {
        let before = pit::ticks();
        let advanced = pit::wait_ticks(2);
        test(
            &mut failures,
            "PIT timer interrupt",
            advanced && pit::ticks() > before,
        );
    }

    test(
        &mut failures,
        "preemptive kernel threads",
        sched::self_test(),
    );

    test(&mut failures, "heap starts consistent", heap::check());
    test(&mut failures, "heap alignment and contents", heap_test());
    test(&mut failures, "heap coalescing", coalescing_test());
    test(&mut failures, "heap ends consistent", heap::check());
    test(
        &mut failures,
        "heap fully released",
        heap::stats().allocated == heap_baseline,
    );

    test(&mut failures, "frame allocator", frame_test());
    test(
        &mut failures,
        "4 KiB higher-half paging",
        paging::self_test(),
    );
    test(&mut failures, "alloc types", alloc_types_test());
    test(
        &mut failures,
        "heap consistent after alloc types",
        heap::check() && heap::stats().allocated == heap_baseline,
    );
    test(
        &mut failures,
        "breakpoint exception returns",
        breakpoint_test(),
    );
    test(&mut failures, "ramfs", ramfs::self_test());
    test(&mut failures, "kernel IPC channels", ipc::self_test());
    test(&mut failures, "ring-3 init round trip", user::self_test());

    let passed = failures == 0;
    if passed {
        println!("SELFTEST: PASS");
    } else {
        println!("SELFTEST: FAIL ({} failure(s))", failures);
    }

    if automatic {
        cpu::qemu_exit(if passed { 0 } else { 1 });
    }
    passed
}

fn test(failures: &mut usize, name: &str, passed: bool) {
    if passed {
        println!("[ ok ] {}", name);
    } else {
        println!("[FAIL] {}", name);
        *failures += 1;
    }
}

fn heap_test() -> bool {
    let cases = [
        (1usize, 1usize),
        (8, 8),
        (16, 16),
        (17, 16),
        (64, 64),
        (4096, 4096),
        (777, 32),
    ];

    for &(size, align) in &cases {
        let layout = match Layout::from_size_align(size, align) {
            Ok(layout) => layout,
            Err(_) => return false,
        };
        let pointer = unsafe { alloc::alloc::alloc(layout) };
        if pointer.is_null() || !(pointer as usize).is_multiple_of(align) {
            return false;
        }
        unsafe {
            for offset in 0..size {
                pointer
                    .add(offset)
                    .write((offset as u8).wrapping_mul(37).wrapping_add(11));
            }
            for offset in 0..size {
                if pointer.add(offset).read() != (offset as u8).wrapping_mul(37).wrapping_add(11) {
                    return false;
                }
            }
            alloc::alloc::dealloc(pointer, layout);
        }
    }

    let mut boxes: Vec<Box<[u8; 128]>> = Vec::new();
    for i in 0..64 {
        boxes.push(Box::new([i as u8; 128]));
    }
    for (i, item) in boxes.iter().enumerate() {
        if item.iter().any(|&byte| byte != i as u8) {
            return false;
        }
    }
    drop(boxes);

    heap::check()
}

fn coalescing_test() -> bool {
    let initial_largest = heap::stats().largest_free;
    if initial_largest < 512 * 1024 {
        return false;
    }

    // Eat almost the entire arena, then carve four adjacent 16 KiB blocks out
    // of the remaining tail.  Consume what is left with a guard allocation so
    // the only way a later 32 KiB request can succeed is by coalescing two
    // adjacent 16 KiB holes.
    let filler_size = initial_largest.saturating_sub(128 * 1024);
    let filler = alloc::vec![0u8; filler_size];
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    for i in 0..4 {
        blocks.push(alloc::vec![i as u8; 16 * 1024]);
    }

    let tail = heap::stats().largest_free;
    let guard = if tail > 4096 {
        Some(alloc::vec![0u8; tail - 4096])
    } else {
        None
    };

    let before_free = heap::stats();
    if before_free.largest_free >= 24 * 1024 {
        return false;
    }

    blocks.remove(1);
    blocks.remove(1); // now blocks holds A and D; B and C are adjacent holes

    let after_free = heap::stats();
    if after_free.largest_free < 24 * 1024 {
        return false;
    }

    let combined = alloc::vec![0xAAu8; 24 * 1024];
    if combined.iter().any(|&byte| byte != 0xAA) {
        return false;
    }

    drop(combined);
    drop(guard);
    drop(blocks);
    drop(filler);

    heap::check()
}

fn frame_test() -> bool {
    let before = frames::stats();
    if before.free_frames < 64 {
        return false;
    }

    let mut allocated = [0u64; 32];
    for slot in allocated.iter_mut() {
        let frame = match frames::alloc_frame() {
            Some(frame) => frame,
            None => return false,
        };
        if frame % frames::FRAME_SIZE != 0 {
            return false;
        }
        *slot = frame;
    }

    for (index, &frame) in allocated.iter().enumerate() {
        let pointer = frame as *mut u64;
        unsafe {
            pointer.write((index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            pointer.add(511).write(!(index as u64));
        }
    }
    for (index, &frame) in allocated.iter().enumerate() {
        let pointer = frame as *const u64;
        unsafe {
            if pointer.read() != (index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                || pointer.add(511).read() != !(index as u64)
            {
                return false;
            }
        }
    }

    for &frame in &allocated {
        if !frames::free_frame(frame) {
            return false;
        }
    }
    if frames::free_frame(allocated[0]) {
        return false; // double free must be rejected
    }

    let after = frames::stats();
    after.free_frames == before.free_frames
}

fn alloc_types_test() -> bool {
    let mut values: Vec<u32> = (0..100).rev().collect();
    values.sort_unstable();
    if values
        .iter()
        .enumerate()
        .any(|(i, &value)| i as u32 != value)
    {
        return false;
    }

    let mut text = String::new();
    for i in 0..20 {
        text.push(char::from(b'a' + i));
    }
    if text != "abcdefghijklmnopqrst" {
        return false;
    }

    let formatted = alloc::format!("{}-{}", "rust", 2026);
    formatted == "rust-2026"
}

fn breakpoint_test() -> bool {
    // The #BP handler is the only exception handler that returns to the
    // interrupted instruction stream; the others deliberately halt.
    unsafe {
        core::arch::asm!("int3", options(nomem, nostack, preserves_flags));
    }
    true
}
