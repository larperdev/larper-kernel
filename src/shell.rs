use crate::acpi;
use crate::ap_sched;
use crate::arch::{cpu, interrupts, mouse, pit, rtc};
use crate::console;
use crate::desktop;
use crate::drivers::{ahci, ata, block, fat32, pci, vga, xhci};
use crate::engine_service;
use crate::hello;
use crate::hello_cpp;
use crate::input;
use crate::ipc;
use crate::ipc_app;
use crate::ipc_demo;
use crate::job;
use crate::larpfetch;
use crate::memory::{frames, heap, paging};
use crate::process;
use crate::ramfs;
use crate::sched;
use crate::selftest;
use crate::smp;
use crate::stockfish;
use crate::stockfish_search;
use crate::sync::SyncUnsafeCell;
use crate::ui;
use crate::user;
use crate::{print, println};

const LINE_SIZE: usize = 256;
static BLOCK_BUFFER: SyncUnsafeCell<[u8; 65536]> = SyncUnsafeCell::new([0; 65536]);

const HISTORY_SIZE: usize = 16;
const COMMANDS: &[&str] = &[
    "help",
    "echo",
    "clear",
    "version",
    "uptime",
    "date",
    "larpfetch",
    "ls",
    "cat",
    "write",
    "rm",
    "df",
    "mem",
    "heap",
    "pci",
    "lspci",
    "disks",
    "ahci",
    "usb",
    "smp",
    "apspawn",
    "apexit",
    "apsched",
    "apuspawn",
    "storage",
    "fat",
    "fatls",
    "fatcat",
    "hexdump",
    "blockread",
    "blockstress",
    "vm",
    "cpu",
    "ticks",
    "test",
    "desktop",
    "ps",
    "spawn",
    "kill",
    "yield",
    "sleep",
    "sched",
    "schedtest",
    "uspawn",
    "hello",
    "hellocpp",
    "echoserver",
    "ipc",
    "stockfish",
    "sfsearch",
    "sfserve",
    "sfprobe",
    "ring3",
    "user",
    "history",
    "reboot",
    "shutdown",
    "poweroff",
    "halt",
    "panic",
];

struct History {
    entries: [[u8; LINE_SIZE]; HISTORY_SIZE],
    lengths: [usize; HISTORY_SIZE],
    count: usize,
    next: usize,
}

impl History {
    const fn new() -> Self {
        Self {
            entries: [[0; LINE_SIZE]; HISTORY_SIZE],
            lengths: [0; HISTORY_SIZE],
            count: 0,
            next: 0,
        }
    }

    fn add(&mut self, line: &[u8]) {
        if line.is_empty() {
            return;
        }
        let length = line.len().min(LINE_SIZE - 1);
        self.entries[self.next][..length].copy_from_slice(&line[..length]);
        self.lengths[self.next] = length;
        self.next = (self.next + 1) % HISTORY_SIZE;
        self.count = (self.count + 1).min(HISTORY_SIZE);
    }

    fn get(&self, from_newest: usize) -> Option<&[u8]> {
        if from_newest >= self.count {
            return None;
        }
        let index = (self.next + HISTORY_SIZE - 1 - from_newest) % HISTORY_SIZE;
        Some(&self.entries[index][..self.lengths[index]])
    }

    fn print(&self) {
        for index in (0..self.count).rev() {
            if let Some(entry) = self.get(index) {
                print!("{:2}  ", self.count - index);
                console::write_bytes(entry);
                println!();
            }
        }
    }
}

pub fn run() -> ! {
    println!();
    println!("Type 'help' for a list of commands.");
    println!();

    let mut line = [0u8; LINE_SIZE];
    let mut history = History::new();
    loop {
        job::poll();
        crate::process::reap();
        let length = read_line(&mut line, &mut history);
        if length == 0 {
            continue;
        }
        let command = core::str::from_utf8(&line[..length]).unwrap_or("").trim();
        if command.is_empty() {
            continue;
        }
        execute(command, &history);
        ui::refresh();
    }
}

fn read_line(buffer: &mut [u8; LINE_SIZE], history: &mut History) -> usize {
    let mut length = 0usize;
    let mut escape_state = 0u8;
    let mut history_position = 0usize;
    let mut cursor_on = true;
    let mut blink_phase = pit::ticks() / 50;
    prompt();
    console::set_text_cursor(true);

    loop {
        let byte = loop {
            if let Some(byte) = input::read_byte() {
                break byte;
            }
            ui::tick();
            job::poll();
            crate::process::reap();
            let phase = pit::ticks() / 50;
            if phase != blink_phase {
                blink_phase = phase;
                cursor_on = !cursor_on;
                console::set_text_cursor(cursor_on);
            }
            interrupts::halt();
        };

        console::set_text_cursor(false);
        cursor_on = true;
        blink_phase = pit::ticks() / 50;

        if escape_state != 0 {
            match (escape_state, byte) {
                (1, b'[') => escape_state = 2,
                (2, b'A') => {
                    escape_state = 0;
                    history_previous(history, &mut history_position, buffer, &mut length);
                }
                (2, b'B') => {
                    escape_state = 0;
                    history_next(history, &mut history_position, buffer, &mut length);
                }
                (2, b'C') | (2, b'D') => {
                    escape_state = 0;
                }
                (2, b'0'..=b'9') | (2, b';') => {}
                _ => escape_state = 0,
            }
            continue;
        }

        match byte {
            b'\r' | b'\n' => {
                println!();
                history.add(&buffer[..length]);
                return length;
            }
            0x7F | 0x08 => {
                if length > 0 {
                    length -= 1;
                    print!("\x08 \x08");
                }
                history_position = 0;
            }
            0x03 => {
                println!("^C");
                length = 0;
                history_position = 0;
                prompt();
            }
            0x0C => {
                console::clear();
                prompt();
                console::write_bytes(&buffer[..length]);
            }
            0x15 => {
                replace_line(buffer, &mut length, b"");
                history_position = 0;
            }
            0x09 => {
                complete_command(buffer, &mut length);
            }
            0x1B => {
                escape_state = 1;
            }
            byte if (0x20..0x7F).contains(&byte) && length + 1 < LINE_SIZE => {
                buffer[length] = byte;
                length += 1;
                history_position = 0;
                print!("{}", byte as char);
            }
            _ => {}
        }
        console::set_text_cursor(true);
    }
}

fn replace_line(buffer: &mut [u8; LINE_SIZE], length: &mut usize, new: &[u8]) {
    for _ in 0..*length {
        print!("\x08 \x08");
    }
    *length = new.len().min(LINE_SIZE - 1);
    buffer[..*length].copy_from_slice(&new[..*length]);
    console::write_bytes(&buffer[..*length]);
}

fn history_previous(
    history: &History,
    position: &mut usize,
    buffer: &mut [u8; LINE_SIZE],
    length: &mut usize,
) {
    if *position < history.count {
        *position += 1;
        if let Some(entry) = history.get(*position - 1) {
            replace_line(buffer, length, entry);
        }
    }
}

fn history_next(
    history: &History,
    position: &mut usize,
    buffer: &mut [u8; LINE_SIZE],
    length: &mut usize,
) {
    if *position > 0 {
        *position -= 1;
        if *position == 0 {
            replace_line(buffer, length, b"");
        } else if let Some(entry) = history.get(*position - 1) {
            replace_line(buffer, length, entry);
        }
    }
}

fn complete_command(buffer: &mut [u8; LINE_SIZE], length: &mut usize) {
    let prefix_length = *length;
    let prefix = &buffer[..prefix_length];
    if prefix.iter().any(|byte| byte.is_ascii_whitespace()) {
        return;
    }
    let mut matches = 0usize;
    let mut first = "";
    let mut common: &[u8] = &[];
    for command in COMMANDS {
        if command.as_bytes().starts_with(prefix) {
            if matches == 0 {
                first = command;
                common = command.as_bytes();
            } else {
                let shared = common
                    .iter()
                    .zip(command.as_bytes())
                    .take_while(|(left, right)| left == right)
                    .count();
                common = &common[..shared];
            }
            matches += 1;
        }
    }

    if matches == 1 {
        append_bytes(buffer, length, &first.as_bytes()[prefix_length..]);
        append_bytes(buffer, length, b" ");
    } else if matches > 1 && common.len() > prefix_length {
        append_bytes(buffer, length, &common[prefix_length..]);
    }
}

fn append_bytes(buffer: &mut [u8; LINE_SIZE], length: &mut usize, bytes: &[u8]) {
    for &byte in bytes {
        if *length + 1 >= LINE_SIZE {
            break;
        }
        buffer[*length] = byte;
        *length += 1;
        print!("{}", byte as char);
    }
}

fn prompt() {
    console::set_color(vga::COLOR_DEFAULT);
    print!("larper> ");
    console::set_color(vga::COLOR_DEFAULT);
}

fn execute(command: &str, history: &History) {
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
        "ls" => list_files(),
        "cat" => cat_file(rest),
        "write" => write_file(rest),
        "rm" => remove_file(rest),
        "df" => filesystem_info(),
        "history" => history.print(),
        "about" => ui::open_about(),
        "mem" => memory_info(),
        "ps" => list_tasks(),
        "spawn" => spawn_task(rest),
        "kill" => kill_task(rest),
        "yield" => {
            sched::yield_now();
        }
        "sleep" => sleep_task(rest),
        "sched" => scheduler_stats(),
        "hello" => {
            hello::run();
        }
        "hellocpp" => {
            hello_cpp::run();
        }
        "echoserver" => {
            if ipc_demo::start() {
                println!("echo service started");
            } else {
                println!("echo service failed to start");
            }
        }
        "ipc" => {
            ipc_app::run();
        }
        "sfsearch" => {
            stockfish_search::run();
        }
        "sfserve" => {
            engine_service::start();
        }
        "sfprobe" => {
            let mut parts = rest.split_whitespace();
            let depth = parts
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(6);
            let movetime = parts
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            sf_probe(depth.min(24), movetime.min(600_000));
        }
        "stockfish" => {
            stockfish::run();
        }
        "uspawn" => match job::spawn() {
            Ok(id) => println!("started background user task {}", id),
            Err(error) => println!("uspawn: {}", error),
        },
        "schedtest" => {
            if sched::self_test() {
                println!("scheduler self-test: PASS");
            } else {
                println!("scheduler self-test: FAIL");
            }
        }
        "mouse" => {
            if rest == "clear" {
                mouse::clear_trace();
                println!("mouse trace cleared");
            } else {
                mouse::dump_trace();
            }
        }
        "heap" => heap_info(),
        "pci" | "lspci" => pci_info(),
        "disks" => disk_info(),
        "ahci" => ahci_info(),
        "usb" => usb_info(),
        "smp" => smp_info(),
        "apspawn" => ap_spawn(),
        "apexit" => ap_exit_test(),
        "apsched" => ap_sched_info(),
        "apuspawn" => ap_user_spawn(),
        "storage" => storage_info(),
        "fat" => fat_info(),
        "fatls" => fat_list(rest),
        "fatcat" => fat_cat(rest),
        "fatstat" => fat_stat(rest),
        "fatwrite" => fat_write(rest),
        "fatmkdir" => fat_mkdir(rest),
        "fatrm" => fat_remove(rest),
        "fattest" => fat_self_test(),
        "hexdump" => hexdump(rest),
        "blockread" => block_read(rest),
        "blockstress" => block_stress(rest),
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
        "desktop" => {
            if desktop::run() {
                ui::init();
                println!("desktop exited to kernel");
            } else {
                println!("desktop failed to launch");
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
        "page tables: identity-mapped 0..64 GiB, 2 MiB pages, active CR3={:#x}",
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

fn list_files() {
    let count = ramfs::for_each(|path, size| println!("{:>6}  {}", size, path));
    if count == 0 {
        println!("ramfs is empty");
    }
}

fn cat_file(path: &str) {
    if path.is_empty() {
        println!("usage: cat <path>");
        return;
    }
    if !ramfs::cat(path) {
        println!("no such file: {}", path);
    }
}

fn write_file(arguments: &str) {
    let split = arguments
        .find(|character: char| character.is_ascii_whitespace())
        .unwrap_or(arguments.len());
    let path = &arguments[..split];
    let text = arguments[split..].trim_start();
    if path.is_empty() {
        println!("usage: write <path> <text>");
        return;
    }
    match ramfs::write(path, text.as_bytes()) {
        Ok(()) => println!("wrote {} bytes to {}", text.len(), path),
        Err(error) => println!("write failed: {}", error),
    }
}

fn remove_file(path: &str) {
    if path.is_empty() {
        println!("usage: rm <path>");
        return;
    }
    if ramfs::remove(path) {
        println!("removed {}", path);
    } else {
        println!("no such file: {}", path);
    }
}

fn filesystem_info() {
    let (files, used, total) = ramfs::stats();
    println!(
        "ramfs: {} file(s), {} bytes used, {} bytes capacity",
        files, used, total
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

fn block_stress(argument: &str) {
    let mut parts = argument.split_whitespace();
    let lba = parts
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let count = parts
        .next()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(8)
        .clamp(1, 128);
    let iterations = parts
        .next()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50)
        .clamp(1, 1000);
    let delay = parts
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
        .min(100);
    let buffer = unsafe { &mut *BLOCK_BUFFER.get() };
    let start = pit::ticks();
    let mut completed = 0usize;
    for index in 0..iterations {
        let address = lba + index as u64 * count as u64;
        if !block::read_sectors(address, count as u16, &mut buffer[..count * 512]) {
            println!("blockstress: failed at iteration {} lba {}", index, address);
            break;
        }
        completed += 1;
        if delay > 0 {
            let until = pit::uptime_ms().saturating_add(delay);
            while pit::uptime_ms() < until {
                core::hint::spin_loop();
            }
        }
    }
    let elapsed = pit::ticks().saturating_sub(start) * 10;
    println!(
        "blockstress: {}/{} reads of {} sectors, {} ms, delay {} ms",
        completed, iterations, count, elapsed, delay
    );
}

fn block_read(argument: &str) {
    let mut parts = argument.split_whitespace();
    let lba = parts
        .next()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let count = parts
        .next()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 128);
    let buffer = unsafe { &mut *BLOCK_BUFFER.get() };
    let start = pit::ticks();
    let result = block::read_sectors(lba, count as u16, &mut buffer[..count * 512]);
    let elapsed = pit::ticks().saturating_sub(start) * 10;
    if result {
        println!(
            "blockread: {} sectors at {} ok ({} ms, first {:02x} {:02x} {:02x} {:02x})",
            count, lba, elapsed, buffer[0], buffer[1], buffer[2], buffer[3]
        );
    } else {
        println!(
            "blockread: {} sectors at {} failed ({} ms)",
            count, lba, elapsed
        );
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

fn list_tasks() {
    let mut tasks = [sched::TaskInfo::empty(); sched::MAX_TASKS];
    let count = sched::snapshot(&mut tasks);
    println!("ID  NAME       KIND   STATE     TICKS SWITCH    WORK");
    for task in &tasks[..count] {
        let name = core::str::from_utf8(&task.name[..task.name_len]).unwrap_or("?");
        let kind = if task.user { "user" } else { "kernel" };
        println!(
            "{:>2}  {:<10} {:<6} {:<8} {:>6} {:>6} {:>7}",
            task.id, name, kind, task.state, task.runtime_ticks, task.switches, task.work
        );
    }
}

fn spawn_task(name: &str) {
    let name = if name.is_empty() { "worker" } else { name };
    match sched::spawn(name.as_bytes(), sched::worker_main) {
        Some(id) => println!("spawned task {} ({})", id, name),
        None => println!("no free task slot (max {})", sched::MAX_TASKS),
    }
}

fn kill_task(argument: &str) {
    let Ok(id) = argument.parse::<u64>() else {
        println!("usage: kill <id>");
        return;
    };
    if sched::kill(id) {
        println!("killed task {}", id);
    } else {
        println!("cannot kill task {} (unknown, idle, or current)", id);
    }
}

fn sleep_task(argument: &str) {
    let Ok(milliseconds) = argument.parse::<u64>() else {
        println!("usage: sleep <ms>");
        return;
    };
    let start = pit::ticks();
    sched::sleep_ms(milliseconds);
    let ticks = pit::ticks().saturating_sub(start);
    println!("slept {} ms ({} ticks)", milliseconds, ticks);
}

fn scheduler_stats() {
    let stats = sched::stats();
    println!(
        "scheduler: {} tasks, {} switches, {} ticks",
        stats.tasks, stats.switches, stats.timer_ticks
    );
    println!(
        "preemptions: {} total, {} from ring 3, {} user exits",
        stats.preemptions, stats.user_preemptions, stats.user_exits
    );
    if stats.foreground_active {
        println!("scheduler: a foreground user task is active");
    }
    if !stats.started {
        println!("scheduler is not started");
    }
}

fn ahci_info() {
    match ahci::probe() {
        Some(info) => {
            let model = ahci::model_string(&info.model);
            let model = core::str::from_utf8(&model).unwrap_or("unknown");
            println!(
                "ahci: {} sectors ({} MiB)",
                info.sectors,
                info.sectors / 2048
            );
            println!("model: {}", model.trim_end());
            let mut sector = [0u8; 512];
            if ahci::read_sectors(0, 1, &mut sector) {
                println!("lba0: {:02x}{:02x} signature", sector[510], sector[511]);
                if sector[510] == 0x55 && sector[511] == 0xAA {
                    let start =
                        u32::from_le_bytes([sector[454], sector[455], sector[456], sector[457]]);
                    println!("mbr: first partition starts at LBA {}", start);
                } else {
                    println!("volume: bare filesystem at LBA 0");
                }
            } else {
                println!("ahci: sector read failed");
            }
        }
        None => println!("ahci: no AHCI disk found"),
    }
}

fn ap_exit_test() {
    let Some(info) = acpi::info() else {
        println!("apexit: no ACPI MADT");
        return;
    };
    let mut target = None;
    for cpu in 1..info.cpu_count {
        if smp::is_online(cpu) {
            target = Some(cpu);
            break;
        }
    }
    let Some(cpu) = target else {
        println!("apexit: no APs online");
        return;
    };
    let mut spawned = 0;
    for _ in 0..70 {
        if ap_sched::spawn_on(cpu, b"exit", ap_sched::exit_test_main).is_some() {
            spawned += 1;
        } else {
            break;
        }
        sched::sleep_ticks(2);
    }
    sched::sleep_ticks(5);
    let stats = ap_sched::stats();
    println!(
        "apexit: {}/70 spawned, {} live AP task(s)",
        spawned, stats.tasks
    );
}

fn ap_spawn() {
    let Some(info) = acpi::info() else {
        println!("apspawn: no ACPI MADT");
        return;
    };
    let mut spawned = 0usize;
    for cpu in 1..info.cpu_count {
        if !smp::is_online(cpu) {
            continue;
        }
        match ap_sched::spawn_on(cpu, b"worker", ap_sched::worker_main) {
            Some(id) => {
                println!("apspawn: cpu {} task {} 'worker'", cpu, id);
                spawned += 1;
            }
            None => println!("apspawn: cpu {} has no free task slot", cpu),
        }
    }
    if spawned == 0 {
        println!("apspawn: no APs available");
    }
}

fn ap_user_spawn() {
    let Some(info) = acpi::info() else {
        println!("apuspawn: no ACPI MADT");
        return;
    };
    let mut spawned = 0usize;
    for cpu in 1..info.cpu_count {
        if !smp::is_online(cpu) {
            continue;
        }
        let Some(image) = process::load(job::worker_image()) else {
            println!("apuspawn: failed to load worker ELF for cpu {}", cpu);
            continue;
        };
        match ap_sched::spawn_user_on(cpu, b"uworker", image.entry, image.stack_top, image.root) {
            Some(id) => {
                // The attached AP thread now owns the process lifetime.
                process::destroy(&image);
                println!("apuspawn: cpu {} task {} 'uworker'", cpu, id);
                spawned += 1;
            }
            None => {
                process::destroy(&image);
                println!("apuspawn: cpu {} has no free task slot", cpu);
            }
        }
    }
    if spawned == 0 {
        println!("apuspawn: no APs available");
    }
}

fn ap_sched_info() {
    let Some(info) = acpi::info() else {
        println!("apsched: no ACPI MADT");
        return;
    };
    for cpu in 0..info.cpu_count {
        if cpu == 0 {
            continue;
        }
        println!(
            "cpu {}: {} ticks, heartbeat {}",
            cpu,
            ap_sched::cpu_ticks(cpu),
            smp::heartbeat(cpu)
        );
    }
    ap_sched::for_each_task(|task| {
        let name = core::str::from_utf8(&task.name[..task.name_len]).unwrap_or("?");
        println!(
            "  task {} cpu {} {} '{}' user {} work {} switches {} ticks {} exit {}",
            task.id,
            task.cpu,
            task.state,
            name,
            task.user,
            task.work,
            task.switches,
            task.runtime_ticks,
            task.exit_status
        );
    });
}

fn smp_info() {
    match acpi::info() {
        Some(info) => {
            println!(
                "smp: {} CPU(s), {} online, BSP APIC {}, LAPIC {:#x}",
                info.cpu_count,
                smp::online_count(),
                smp::bsp_apic_id(),
                info.local_apic
            );
            for index in 0..info.cpu_count {
                let cpu = info.cpus[index];
                if !cpu.enabled {
                    continue;
                }
                let role = if cpu.apic_id == smp::bsp_apic_id() {
                    "bsp"
                } else if smp::is_online(index) {
                    "online"
                } else {
                    "offline"
                };
                if role == "bsp" {
                    println!(
                        "  cpu {} apic {} acpi {} {}",
                        index, cpu.apic_id, cpu.acpi_id, role
                    );
                } else {
                    println!(
                        "  cpu {} apic {} acpi {} {} heartbeats {}",
                        index,
                        cpu.apic_id,
                        cpu.acpi_id,
                        role,
                        smp::heartbeat(index)
                    );
                }
            }
        }
        None => println!("smp: no ACPI MADT"),
    }
}

fn usb_info() {
    match xhci::probe() {
        Some(info) => {
            let model = core::str::from_utf8(&info.model).unwrap_or("?");
            println!(
                "usb: {} sectors ({} MiB), port {}, speed {}",
                info.sectors,
                info.sectors / 2048,
                info.port,
                info.speed
            );
            println!("model: {}", model.trim_end());
        }
        None => println!("usb: no xHCI mass-storage device found"),
    }
}

fn storage_info() {
    match block::info() {
        Some(info) => {
            let model = core::str::from_utf8(&info.model).unwrap_or("?");
            println!(
                "storage: {} backend, {} sectors ({} MiB)",
                info.backend.name(),
                info.sectors,
                info.sectors / 2048
            );
            println!("model: {}", model.trim_end());
        }
        None => println!("storage: no block device found"),
    }
}

fn fat_info() {
    match fat32::info() {
        Ok(info) => {
            println!(
                "fat32: {} MiB total, {} MiB free, {} clusters of {} bytes",
                info.total_bytes / (1024 * 1024),
                info.free_bytes / (1024 * 1024),
                info.cluster_count,
                info.cluster_bytes
            );
            println!("root cluster: {}", info.root_cluster);
        }
        Err(error) => println!("fat32: {}", error.message()),
    }
}

fn fat_list(path: &str) {
    let path = if path.is_empty() { "/" } else { path };
    if let Err(error) = fat32::list(path) {
        println!("fatls: {}: {}", path, error.message());
    }
}

fn fat_stat(path: &str) {
    if path.is_empty() {
        println!("usage: fatstat <path>");
        return;
    }
    match fat32::stat_path(path) {
        Ok(entry) => println!(
            "fat32: {} entry, {} bytes, first cluster {}",
            if entry.is_dir() { "directory" } else { "file" },
            entry.size,
            entry.cluster
        ),
        Err(error) => println!("fatstat: {}: {}", path, error.message()),
    }
}

fn fat_write(arguments: &str) {
    let split = arguments
        .find(|character: char| character.is_ascii_whitespace())
        .unwrap_or(arguments.len());
    let path = &arguments[..split];
    let text = arguments[split..].trim_start();
    if path.is_empty() {
        println!("usage: fatwrite <path> <text>");
        return;
    }
    match fat32::write_file(path, text.as_bytes()) {
        Ok(entry) => println!(
            "wrote {} bytes to {} (cluster {})",
            entry.size, path, entry.cluster
        ),
        Err(error) => println!("fatwrite: {}: {}", path, error.message()),
    }
}

fn fat_mkdir(path: &str) {
    if path.is_empty() {
        println!("usage: fatmkdir <path>");
        return;
    }
    match fat32::create_dir(path) {
        Ok(entry) => println!("created directory {} (cluster {})", path, entry.cluster),
        Err(error) => println!("fatmkdir: {}: {}", path, error.message()),
    }
}

fn fat_remove(path: &str) {
    if path.is_empty() {
        println!("usage: fatrm <path>");
        return;
    }
    match fat32::remove(path) {
        Ok(()) => println!("removed {}", path),
        Err(error) => println!("fatrm: {}: {}", path, error.message()),
    }
}

fn fat_self_test() {
    match fat32::self_test() {
        Ok(()) => println!("fat32 self-test: PASS"),
        Err(error) => println!("fat32 self-test: FAIL: {}", error.message()),
    }
}

fn fat_cat(path: &str) {
    if path.is_empty() {
        println!("usage: fatcat <path>");
        return;
    }
    if let Err(error) = fat32::cat(path) {
        println!("fatcat: {}: {}", path, error.message());
    }
}

fn sf_probe(depth: u64, movetime: u64) {
    let Some(channel) = ipc::lookup(b"engine") else {
        println!("engine: service not running");
        return;
    };
    println!("engine: channel {}; sending search", channel);
    let Some(reply_channel) = ipc::create(sched::current_id()) else {
        println!("engine: no reply channel");
        return;
    };
    let request = alloc::format!(
        "search {} 9 {} {} rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        reply_channel,
        depth,
        movetime
    );
    let start = pit::ticks();
    if ipc::send(channel, request.as_bytes()).is_err() {
        println!("engine: send failed");
        ipc::close(reply_channel, sched::current_id());
        return;
    }
    let mut reply = [0u8; 256];
    while pit::ticks().saturating_sub(start) < 60_000 {
        if let Ok(length) = ipc::receive(reply_channel, &mut reply) {
            let text = core::str::from_utf8(&reply[..length]).unwrap_or("<binary>");
            let elapsed = pit::ticks().saturating_sub(start) * 10;
            println!("engine: {} ({} ms)", text, elapsed);
            ipc::close(reply_channel, sched::current_id());
            return;
        }
        sched::sleep_ticks(1);
    }
    ipc::close(reply_channel, sched::current_id());
    println!("engine: probe timed out");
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
    println!("  ls                list ramfs files");
    println!("  cat <path>        print a ramfs file");
    println!("  write <path> <t>  create or overwrite a ramfs file");
    println!("  rm <path>         delete a ramfs file");
    println!("  df                show ramfs usage");
    println!("  history           show command history");
    println!("  about             open the floating about window");
    println!("  mem               physical memory and paging info");
    println!("  heap              kernel heap statistics");
    println!("  pci / lspci       enumerate PCI devices");
    println!("  disks             probe ATA disks");
    println!("  ahci              probe the AHCI SATA controller");
    println!("  usb               probe the xHCI USB storage device");
    println!("  smp               show CPU/APIC topology and AP heartbeats");
    println!("  apspawn           start one kernel worker on every AP");
    println!("  apuspawn          start a ring-3 worker process on every AP");
    println!("  apsched           show AP scheduler tasks and per-CPU ticks");
    println!("  storage           show the selected persistent block device");
    println!("  fat               show the mounted FAT32 volume");
    println!("  fatls [path]      list a FAT32 directory");
    println!("  fatcat <path>     print a FAT32 file");
    println!("  fatstat <path>    show FAT32 file metadata");
    println!("  fatwrite <p> <t>  create or overwrite a FAT32 file");
    println!("  fatmkdir <path>   create a FAT32 directory");
    println!("  fatrm <path>      delete a FAT32 file or empty directory");
    println!("  fattest           run the FAT32/LFN read-write self-test");
    println!("  hexdump [lba]     hex dump a 512-byte ATA sector");
    println!("  blockread <lba> <n>   read up to 128 sectors and show the first bytes");
    println!("  blockstress <lba> <n> <iterations> [ms]  repeated block-read stress");
    println!("  vm                page-table and higher-half info");
    println!("  cpu               CPU vendor, model and features");
    println!("  ticks             raw PIT tick counter");
    println!("  test              run kernel self-tests");
    println!("  ring3             run the embedded ring-3 init program");
    println!("  desktop           launch the ring-3 graphical desktop");
    println!("  ps                list scheduler tasks");
    println!("  spawn [name]      start a preemptible kernel worker thread");
    println!("  kill <id>         stop a task created with spawn");
    println!("  yield             yield the current kernel thread");
    println!("  sleep <ms>        block the current kernel thread");
    println!("  sched             scheduler statistics");
    println!("  schedtest         run the multitasking self-test");
    println!("  uspawn            start the background ring-3 worker process");
    println!("  hello             run the demo C app with its own mmap heap");
    println!("  hellocpp          run the demo C++ app (vector/sort/optional)");
    println!("  echoserver        start the kernel echo IPC service");
    println!("  ipc               run the C IPC client against echo");
    println!("  stockfish         run the Stockfish core perft demo");
    println!("  sfsearch          run the single-thread Stockfish 17 search core");
    println!("  sfserve           start the persistent Stockfish engine service");
    println!("  sfprobe [depth] [ms]  send a search to the engine service and wait");
    println!("  reboot            reboot the machine");
    println!("  shutdown          power off (QEMU)");
    println!("  halt              halt the CPU");
}
