use crate::arch::{cpu, pit, rtc};
use crate::console;
use crate::drivers::{ata, pci};
use crate::memory::{frames, heap};
use crate::ramfs;
use crate::{print, println};

const ART: &str = include_str!("larpfetch_art.txt");

pub fn run() {
    let vendor = cpu::vendor();
    let vendor = core::str::from_utf8(&vendor).unwrap_or("unknown");

    let brand_bytes = cpu::brand();
    let brand = brand_bytes
        .as_ref()
        .and_then(|bytes| {
            let end = bytes
                .iter()
                .position(|&byte| byte == 0)
                .unwrap_or(bytes.len());
            core::str::from_utf8(&bytes[..end]).ok()
        })
        .unwrap_or("unknown")
        .trim();
    let model = if brand.starts_with("QEMU Virtual CPU") {
        "QEMU Virtual CPU"
    } else {
        brand.get(..21).unwrap_or(brand)
    };

    let memory = frames::stats();
    let heap = heap::stats();
    let uptime = pit::uptime_ms();
    let disk_mib = ata::first_disk().map(|disk| disk.sectors / 2048);
    let pci_count = pci::count();
    let clock = rtc::read();
    let (files, used, capacity) = ramfs::stats();

    for (index, line) in ART.lines().enumerate() {
        print!("{:<52}", line.trim_end());
        match index {
            0 => println!("larper kernel {}", env!("CARGO_PKG_VERSION")),
            1 => println!("-------------------"),
            2 => println!("os:    larper kernel"),
            3 => println!("arch:  x86_64"),
            4 => println!("cpu:   {}", vendor),
            5 => println!("model: {}", model),
            6 => println!("uptime: {}s {}ms", uptime / 1000, uptime % 1000),
            7 => println!(
                "mem:   {}/{} MiB",
                memory.free_frames as u64 * frames::FRAME_SIZE / (1024 * 1024),
                memory.total_frames as u64 * frames::FRAME_SIZE / (1024 * 1024)
            ),
            8 => println!("heap:  {}B/{}K", heap.allocated, heap.heap_size / 1024),
            9 => println!("fs:    {}B/{}K {} files", used, capacity / 1024, files),
            10 => match disk_mib {
                Some(mib) => println!("disk:  {} MiB", mib),
                None => println!("disk:  none"),
            },
            11 => println!("pci:   {} devices", pci_count),
            12 => match clock {
                Some(time) => println!(
                    "rtc:   {:04}-{:02}-{:02} {:02}:{:02}",
                    time.year, time.month, time.day, time.hour, time.minute
                ),
                None => println!("rtc:   unavailable"),
            },
            13 => println!("mode:  ring3 init"),
            14 => match console::framebuffer_dimensions() {
                Some((width, height)) => println!("disp:  {}x{} fb", width, height),
                None => println!("disp:  80x25 vga"),
            },
            15 => println!("shell: larp-sh"),
            _ => println!(),
        }
    }
}
