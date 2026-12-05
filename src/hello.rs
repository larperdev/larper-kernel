//! Demo C application: freestanding runtime, per-process heap, and printf.

use crate::println;
use crate::process;

const HELLO_ELF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hello.elf"));

pub fn run() -> bool {
    let Some(image) = process::load(HELLO_ELF) else {
        println!("hello: failed to load C ELF");
        return false;
    };
    if crate::sched::spawn_user(b"hello", image.entry, image.stack_top, image.root).is_none() {
        println!("hello: no free scheduler slot");
        process::destroy(&image);
        return false;
    }
    let status = crate::sched::wait_for_user_exit();
    println!("hello: C process exited with status {}", status);
    process::destroy(&image);
    true
}
