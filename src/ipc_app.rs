//! Launcher for the C IPC client.

use crate::println;
use crate::process;

const IPC_ELF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ipc.elf"));

pub fn run() -> bool {
    let Some(image) = process::load(IPC_ELF) else {
        println!("ipc: failed to load C ELF");
        return false;
    };
    if crate::sched::spawn_user(b"ipc", image.entry, image.stack_top, image.root).is_none() {
        println!("ipc: no free scheduler slot");
        process::destroy(&image);
        return false;
    }
    let status = crate::sched::wait_for_user_exit();
    println!("ipc: client exited with status {}", status);
    process::destroy(&image);
    true
}
