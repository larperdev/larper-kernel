//! Launcher for the Stockfish perft demo.

use crate::println;
use crate::process;

const STOCKFISH_ELF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stockfish.elf"));

pub fn run() -> bool {
    let Some(image) = process::load(STOCKFISH_ELF) else {
        println!("stockfish: failed to load ELF");
        return false;
    };
    if crate::sched::spawn_user(b"stockfish", image.entry, image.stack_top, image.root).is_none() {
        println!("stockfish: no free scheduler slot");
        process::destroy(&image);
        return false;
    }
    let status = crate::sched::wait_for_user_exit();
    println!("stockfish: exited with status {}", status);
    process::destroy(&image);
    true
}
