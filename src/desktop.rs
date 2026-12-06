//! Launcher for the ring-3 graphical desktop.

use crate::println;
use crate::process;

const DESKTOP_ELF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/desktop.elf"));

pub fn run() -> bool {
    let Some(image) = process::load(DESKTOP_ELF) else {
        println!("desktop: failed to load user ELF");
        return false;
    };
    println!("desktop: entering ring 3");
    crate::console::set_graphics(true);
    if crate::sched::spawn_user(b"desktop", image.entry, image.stack_top, image.root).is_none() {
        crate::console::set_graphics(false);
        println!("desktop: no free scheduler slot for the user task");
        process::destroy(&image);
        return false;
    }
    let status = crate::sched::wait_for_user_exit();
    crate::console::set_graphics(false);
    println!("desktop: returned to ring 0 (status {})", status);
    process::destroy(&image);
    true
}
