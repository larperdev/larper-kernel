use crate::arch::{cpu, interrupts, pit, rtc};
use crate::console;
use crate::drivers::{ata, pci, vga};
use crate::input;
use crate::larpfetch;
use crate::memory::{frames, heap, paging};
use crate::selftest;
use crate::user;
use crate::{print, println};

const LINE_SIZE: usize = 256;

pub fn run() -> ! {
    println!();
    println!("Type 'help' for a list of commands.");
    println!();

    let mut line = [0u8; LINE_SIZE];
    loop {
        let length = read_line(&mut line);
        if length == 0 {
            continue;
        }
        let command = core::str::from_utf8(&line[..length]).unwrap_or("").trim();
        if command.is_empty() {
            continue;
        }
        execute(command);
    }
}

fn read_line(buffer: &mut [u8; LINE_SIZE]) -> usize {
    let mut length = 0usize;
    let mut escape_state = 0u8;
    prompt();

    loop {
        let byte = loop {
            if let Some(byte) = input::read_byte() {
                break byte;
            }
            interrupts::halt();
        };

        if escape_state != 0 {
            escape_state = match (escape_state, byte) {
                (1, b'[') => 2,
                (1, _) => 0,
                (2, b'0'..=b'9') | (2, b';') => 2,
                _ => 0,
            };
            continue;
        }

        match byte {
            b'\r' | b'\n' => {
                println!();
                return length;
            }
            0x7F | 0x08 => {
                if length > 0 {
                    length -= 1;
                    print!("\x08 \x08");
                }
            }
            0x03 => {
                println!("^C");
                length = 0;
                prompt();
            }
            0x1B => {
                // Swallow the rest of an ANSI arrow/function-key sequence.
                escape_state = 1;
            }
            byte if (0x20..0x7F).contains(&byte) && length + 1 < LINE_SIZE => {
                buffer[length] = byte;
                length += 1;
                print!("{}", byte as char);
            }
            _ => {}
        }
    }
}

fn prompt() {
    console::set_color(vga::COLOR_INFO);
    print!("larper> ");
    console::set_color(vga::COLOR_DEFAULT);
}

fn execute(command: &str) {
    let mut parts = command.splitn(2, |c: char| c.is_ascii_whitespace());
    let name = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("").trim();

    match name {
        "help" => help(),
        "echo" => println!("{}", rest),
        "clear" => {
            console::clear();
        }
        "version" => {
            println!("larper kernel {}", env!("CARGO_PKG_VERSION"));
            println!("built with Rust for x86_64, no_std, Multiboot2");
        }
        "uptime" => {
            let milliseconds = pit::uptime_ms();
            let seconds = milliseconds / 1000;
            let remainder = milliseconds % 1000;
            println!(
                "uptime: {}s {}ms ({} timer ticks at {} Hz)",
                seconds,
                remainder,
                pit::ticks(),
                pit::FREQUENCY_HZ
            );
        }
        "date" => date(),
        "larpfetch" => larpfetch::run(),
        "mem" => memory_info(),
        "heap" => heap_info(),
        "pci" | "lspci" => pci_info(),
        "disks" => disk_info(),
        "hexdump" => hexdump(rest),
        "vm" => vm_info(),
        "cpu" => cpu::print_info(),
        "ticks" => println!("{}", pit::ticks()),
        "test" => {
            let passed = selftest::run(false);
            if passed {
                println!("All tests passed.");
            } else {
                println!("Some tests FAILED.");
            }
        }
        "ring3" | "user" => {
            if user::run() {
                println!("ring-3 program exited cleanly");
            } else {
                println!("ring-3 program failed to launch");
            }
        }
        "reboot" => {
            println!("rebooting...");
            cpu::reboot();
        }
        "shutdown" | "poweroff" => {
            println!("shutting down...");
            cpu::shutdown();
        }
        "halt" => {
            println!("system halted; press Ctrl+Alt+Q in QEMU to quit");
            interrupts::halt_forever();
        }
        "panic" => {
            panic!("manual panic requested from shell");
        }
        "" => {}
        other => println!("unknown command '{}'; try 'help'", other),
    }
}

fn memory_info() {
    let stats = frames::stats();
    println!(
        "physical memory: {} MiB usable, largest region {} MiB",
        stats.usable_bytes / (1024 * 1024),
        stats.largest_region / (1024 * 1024)
    );
    println!(
        "frames: {} usable, {} free, {} used ({} MiB free)",
        stats.total_frames,
        stats.free_frames,
        stats.used_frames,
        stats.free_frames as u64 * frames::FRAME_SIZE / (1024 * 1024)
    );
    let heap = heap::stats();
    println!(
        "kernel heap: {} KiB static, {} bytes free in {} free blocks",
        heap.heap_size / 1024,
        heap.free,
        heap.free_blocks
    );
    println!(
        "page tables: identity-mapped 0..4 GiB, 2 MiB pages, active CR3={:#x}",
        cpu::read_cr3()
    );
}

fn heap_info() {
    let stats = heap::stats();
    println!(
        "heap: {} KiB total, {} bytes allocated, {} bytes free",
        stats.heap_size / 1024,
        stats.allocated,
        stats.free
    );
    println!(
        "allocations: {}, deallocations: {}, peak: {} bytes",
        stats.allocations, stats.deallocations, stats.peak
    );
    println!(
        "free list: {} blocks, largest block {} bytes",
        stats.free_blocks, stats.largest_free
    );
    println!(
        "consistency: {}",
        if heap::check() { "ok" } else { "CORRUPT" }
    );
}

fn date() {
    match rtc::read() {
        Some(datetime) => println!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} (CMOS RTC)",
            datetime.year,
            datetime.month,
            datetime.day,
            datetime.hour,
            datetime.minute,
            datetime.second
        ),
        None => println!("RTC unavailable"),
    }
}

fn pci_info() {
    let mut count = 0usize;
    pci::for_each(|device| {
        println!(
            "{:02x}:{:02x}.{} {:04x}:{:04x} {} [{:02x}:{:02x} if{:02x}]",
            device.bus,
            device.device,
            device.function,
            device.vendor,
            device.device_id,
            pci::class_name(device.class, device.subclass),
            device.class,
            device.subclass,
            device.prog_if
        );
        count += 1;
    });
    println!("{} PCI device(s)", count);
}

fn disk_info() {
    let slots = ata::probe_all();
    let names = [
        "primary master",
        "primary slave",
        "secondary master",
        "secondary slave",
    ];
    let mut found = 0usize;
    for (index, disk) in slots.iter().enumerate() {
        if let Some(disk) = disk {
            let model = ata::model_string(disk);
            let model = core::str::from_utf8(&model).unwrap_or("unknown").trim();
            println!(
                "{}: {} ({} sectors, {} MiB)",
                names[index],
                model,
                disk.sectors,
                disk.sectors / 2048
            );
            found += 1;
        }
    }
    if found == 0 {
        println!("no ATA disks detected");
    }
}

fn hexdump(argument: &str) {
    let lba = argument.parse::<u32>().unwrap_or(0);
    let Some(disk) = ata::first_disk() else {
        println!("no ATA disk detected");
        return;
    };
    let mut sector = [0u8; 512];
    if !ata::read_sector(&disk, lba, &mut sector) {
        println!("failed to read LBA {}", lba);
        return;
    }

    println!("LBA {} ({} bytes)", lba, sector.len());
    for row in 0..32 {
        let offset = row * 16;
        print!("{:04x}: ", offset);
        for column in 0..16 {
            print!("{:02x} ", sector[offset + column]);
        }
        print!(" |");
        for column in 0..16 {
            let byte = sector[offset + column];
            let character = if (0x20..0x7F).contains(&byte) {
                byte as char
            } else {
                '.'
            };
            print!("{}", character);
        }
        println!("|");
    }
}

fn vm_info() {
    println!("CR3: {:#x}", cpu::read_cr3());
    println!(
        "higher-half window: {:#x} (4 KiB pages)",
        paging::HIGHER_HALF
    );
    match paging::translate(paging::HIGHER_HALF) {
        Some(physical) => println!("window mapping: {:#x}", physical),
        None => println!("window mapping: not present (run 'test' for a mapping round trip)"),
    }
}

fn help() {
    println!("commands:");
    println!("  help              show this help");
    println!("  echo <text>       print text");
    println!("  clear             clear the screen");
    println!("  version           kernel version and build info");
    println!("  uptime            time since boot");
    println!("  date              read the CMOS real-time clock");
    println!("  larpfetch         show the larper badge and system info");
    println!("  mem               physical memory and paging info");
    println!("  heap              kernel heap statistics");
    println!("  pci / lspci       enumerate PCI devices");
    println!("  disks             probe ATA disks");
    println!("  hexdump [lba]     hex dump a 512-byte ATA sector");
    println!("  vm                page-table and higher-half info");
    println!("  cpu               CPU vendor, model and features");
    println!("  ticks             raw PIT tick counter");
    println!("  test              run kernel self-tests");
    println!("  ring3             run the embedded ring-3 init program");
    println!("  reboot            reboot the machine");
    println!("  shutdown          power off (QEMU)");
    println!("  halt              halt the CPU");
}
