//! Launcher for the persistent Stockfish engine service.
//!
//! The service lives in its own ring-3 address space and never returns while
//! the machine is up.  The embedded image and its frames are intentionally
//! kept for the lifetime of the process; only one service is started.

use crate::println;
use crate::process;
use crate::sched;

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

/// Boot-time multicore gate: start the service, run a depth-12 start-position
/// search, and require the AP workers to have run.
pub fn multicore_self_test() -> bool {
    if !running() {
        start();
    }
    let mut channel = None;
    for _ in 0..3000 {
        if let Some(found) = crate::ipc::lookup(b"engine") {
            channel = Some(found);
            break;
        }
        sched::sleep_ticks(1);
    }
    let Some(channel) = channel else {
        println!("engine: multicore FAIL (service did not register)");
        return false;
    };

    let Some(reply_channel) = crate::ipc::create(sched::current_id()) else {
        println!("engine: multicore FAIL (no reply channel)");
        return false;
    };
    let request = alloc::format!(
        "search {} 9 12 0 rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        reply_channel
    );
    if crate::ipc::send(channel, request.as_bytes()).is_err() {
        println!("engine: multicore FAIL (send)");
        crate::ipc::close(reply_channel, sched::current_id());
        return false;
    }

    let mut reply = [0u8; 256];
    let start = crate::arch::pit::ticks();
    let mut result = None;
    while crate::arch::pit::ticks().saturating_sub(start) < 12000 {
        if let Ok(length) = crate::ipc::receive(reply_channel, &mut reply) {
            result = Some(alloc::string::String::from(
                core::str::from_utf8(&reply[..length]).unwrap_or("<binary>"),
            ));
            break;
        }
        sched::sleep_ticks(1);
    }
    crate::ipc::close(reply_channel, sched::current_id());

    let Some(result) = result else {
        println!("engine: multicore FAIL (timeout)");
        return false;
    };
    println!("engine: {}", result);
    let ap = crate::ap_sched::stats();
    println!(
        "engine: AP tasks {} switches {} ticks {}",
        ap.tasks, ap.switches, ap.ticks
    );
    let passed = result.starts_with("bestmove ")
        && result.contains("nodes")
        && ap.tasks >= 1
        && ap.switches > 0;
    println!("engine: multicore {}", if passed { "PASS" } else { "FAIL" });
    passed
}
