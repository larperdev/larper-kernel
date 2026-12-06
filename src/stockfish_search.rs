//! Launcher for the Stockfish 17 search-core harness.

use crate::println;
use crate::process;

const SEARCH_ELF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stockfish_search.elf"));

pub fn run() -> bool {
    let Some(image) = process::load(SEARCH_ELF) else {
        println!("sfsearch: failed to load ELF");
        return false;
    };
    if crate::sched::spawn_user(b"sfsearch", image.entry, image.stack_top, image.root).is_none() {
        println!("sfsearch: no free scheduler slot");
        process::destroy(&image);
        return false;
    }
    let status = crate::sched::wait_for_user_exit();
    println!("sfsearch: exited with status {}", status);
    process::destroy(&image);
    status == 0
}
