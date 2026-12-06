#![no_std]
#![no_main]

extern crate alloc;

use core::arch::global_asm;

global_asm!(include_str!("boot.s"), options(att_syntax));

mod acpi;
mod ap_sched;
mod arch;
mod console;
mod desktop;
mod drivers;
mod engine_service;
mod hello;
mod hello_cpp;
mod input;
mod ipc;
mod ipc_app;
mod ipc_demo;
mod job;
mod larpfetch;
mod memory;
mod multiboot;
mod process;
mod ramfs;
mod sched;
mod selftest;
mod shell;
mod smp;
mod stockfish;
mod stockfish_search;
mod sync;
mod syscall;
mod ui;
mod user;

use drivers::serial;
use multiboot::{available_memory, BootInfo, MULTIBOOT2_BOOTLOADER_MAGIC};

#[no_mangle]
pub extern "C" fn kernel_main(boot_info_address: u64, magic: u32) -> ! {
    serial::init();

    let boot_info = if magic == MULTIBOOT2_BOOTLOADER_MAGIC {
        BootInfo::new(boot_info_address)
    } else {
        None
    };
    console::init(boot_info.as_ref().and_then(|info| info.framebuffer()));

    if magic != MULTIBOOT2_BOOTLOADER_MAGIC {
        console::emergency_line("invalid Multiboot2 magic");
        console::emergency_print(format_args!(
            "expected {:#x}, got {:#x}\n",
            MULTIBOOT2_BOOTLOADER_MAGIC, magic
        ));
        arch::cpu::halt_forever();
    }

    let boot_info = match boot_info {
        Some(info) => info,
        None => {
            console::emergency_line("invalid Multiboot2 boot information");
            arch::cpu::halt_forever();
        }
    };

    memory::paging::extend_identity();

    arch::gdt::init();
    arch::idt::init();
    arch::pic::init();
    arch::pit::init();
    arch::keyboard::init();
    let mouse_ready = arch::mouse::init();

    memory::frames::init(&boot_info);
    memory::heap::init();
    let _ = acpi::init(&boot_info);
    let nnue_module = boot_info
        .module("nnue")
        .or_else(|| boot_info.first_module());
    if let Some((start, end)) = nnue_module {
        syscall::set_nnue_module(start, end);
        println!(
            "nnue: module at {:#x}..{:#x} ({} MiB)",
            start,
            end,
            (end - start) / (1024 * 1024)
        );
    }
    ramfs::init();
    sched::init();
    ui::init();

    println!("larper kernel {}", env!("CARGO_PKG_VERSION"));
    println!("x86_64 | no_std Rust | Multiboot2 | 64 GiB identity map");
    match console::framebuffer_dimensions() {
        Some((width, height)) => println!("display: {}x{} framebuffer", width, height),
        None => println!("display: vga text / serial"),
    }
    println!(
        "bootloader: {}",
        boot_info.bootloader_name.unwrap_or("unknown")
    );
    if let Some(cmdline) = boot_info.cmdline {
        if !cmdline.is_empty() {
            println!("command line: {}", cmdline);
        }
    }
    boot_info.for_each_module(|start, end, name| {
        println!(
            "module: '{}' {:#x}..{:#x} ({} MiB)",
            name.unwrap_or("?"),
            start,
            end,
            (end - start) / (1024 * 1024)
        );
    });
    println!(
        "cpu: GDT, TSS, IDT, PIC, PIT ready (mouse: {})",
        if mouse_ready { "yes" } else { "no" }
    );

    let (usable, largest) = available_memory(&boot_info);
    let frame_stats = memory::frames::stats();
    println!(
        "memory: {} MiB usable, largest region {} MiB, {} MiB free in frames",
        usable / (1024 * 1024),
        largest / (1024 * 1024),
        frame_stats.free_frames as u64 * memory::frames::FRAME_SIZE / (1024 * 1024)
    );
    println!(
        "heap: {} KiB static arena, {} bytes free",
        memory::heap::stats().heap_size / 1024,
        memory::heap::stats().free
    );

    arch::interrupts::enable();
    if !arch::cpu::calibrate_tsc() {
        println!("tsc: calibration failed; using PIT deadlines");
    }
    smp::init();
    if arch::apic::start_periodic_timer() {
        // Use the calibrated BSP LAPIC timer; laptop PCH firmware commonly
        // routes the PIT through the IOAPIC, leaving PIC IRQ0 silent.
        arch::pic::mask_irq(0);
    }
    ui::refresh();
    println!("interrupts: enabled (timer {} Hz)", arch::pit::FREQUENCY_HZ);
    match acpi::info() {
        Some(info) => {
            println!(
                "acpi: {} CPU(s), LAPIC at {:#x}, {} online (BSP APIC {})",
                info.cpu_count,
                info.local_apic,
                smp::online_count(),
                smp::bsp_apic_id()
            );
            if let Some(ioapic) = info.ioapic {
                println!(
                    "ioapic: id {} at {:#x}, GSI base {}, RSDP {:#x}",
                    ioapic.id, ioapic.address, ioapic.gsi_base, info.rsdp
                );
            }
        }
        None => println!("acpi: no MADT; running uniprocessor"),
    }
    println!();

    if boot_info.has_arg("selftest") {
        selftest::run(true);
    }

    sched::start();
    if boot_info.has_arg("sfmulticore") {
        let passed = engine_service::multicore_self_test();
        arch::cpu::qemu_exit(if passed { 0 } else { 1 });
    }
    if boot_info.has_arg("sfbench") {
        let passed = stockfish_search::run();
        arch::cpu::qemu_exit(if passed { 0 } else { 1 });
    }
    if nnue_module.is_some() {
        engine_service::start();
    }
    if boot_info.has_arg("shell") {
        println!("boot: desktop skipped (shell)");
    } else {
        println!("boot: launching userspace desktop");
        if !desktop::run() {
            println!("boot: desktop failed; falling back to kernel shell");
        }
    }
    ui::init();
    println!("desktop: returned to kernel");
    println!();

    shell::run()
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    arch::interrupts::disable();
    console::emergency_line("KERNEL PANIC");
    console::emergency_print(format_args!("\n{}\n", info));
    arch::cpu::halt_forever()
}
