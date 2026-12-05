//! Launcher for the persistent Stockfish engine service.
//!
//! The service lives in its own ring-3 address space and never returns while
//! the machine is up.  The embedded image and its frames are intentionally
//! kept for the lifetime of the process; only one service is started.

use crate::println;
use crate::process;

const ENGINE_ELF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stockfish_engine.elf"));

pub fn running() -> bool {
    crate::ipc::lookup(b"engine").is_some()
}

pub fn start() -> bool {
    if running() {
        println!("engine: already running");
        return true;
    }
    if !crate::syscall::nnue_module_present() {
        println!("engine: no NNUE module");
        return false;
    }
    let Some(image) = process::load(ENGINE_ELF) else {
        println!("engine: failed to load ELF");
        return false;
    };
    let Some(_) =
        crate::sched::spawn_user_background(b"engine", image.entry, image.stack_top, image.root)
    else {
        println!("engine: no free scheduler slot");
        process::destroy(&image);
        return false;
    };
    println!("engine: service starting");
    true
}
