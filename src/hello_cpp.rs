//! Demo C++ application using the freestanding C runtime and header-only STL.

use crate::println;
use crate::process;

const HELLO_CPP_ELF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hello_cpp.elf"));

pub fn run() -> bool {
    let Some(image) = process::load(HELLO_CPP_ELF) else {
        println!("hellocpp: failed to load C++ ELF");
        return false;
    };
    if crate::sched::spawn_user(b"hellocpp", image.entry, image.stack_top, image.root).is_none() {
        println!("hellocpp: no free scheduler slot");
        process::destroy(&image);
        return false;
    }
    let status = crate::sched::wait_for_user_exit();
    println!("hellocpp: C++ process exited with status {}", status);
    process::destroy(&image);
    true
}
