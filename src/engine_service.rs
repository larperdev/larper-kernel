//! Launcher for the persistent Stockfish engine service.
//!
//! The service lives in its own ring-3 address space and never returns while
//! the machine is up.  The embedded image and its frames are intentionally
//! kept for the lifetime of the process; only one service is started.

use alloc::string::String;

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

fn service_info(channel: u64) -> Option<String> {
    let reply_channel = crate::ipc::create(sched::current_id())?;
    let request = alloc::format!("info {} gate", reply_channel);
    if crate::ipc::send(channel, request.as_bytes()).is_err() {
        crate::ipc::close(reply_channel, sched::current_id());
        return None;
    }
    wait_reply(reply_channel, 6000)
}

fn service_search(channel: u64, depth: u32, movetime: u32, timeout: u64) -> Option<String> {
    let reply_channel = crate::ipc::create(sched::current_id())?;
    let request = alloc::format!(
        "search {} 9 {} {} rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        reply_channel,
        depth,
        movetime
    );
    if crate::ipc::send(channel, request.as_bytes()).is_err() {
        crate::ipc::close(reply_channel, sched::current_id());
        return None;
    }
    wait_reply(reply_channel, timeout)
}

fn wait_reply(reply_channel: u64, timeout: u64) -> Option<String> {
    let mut reply = [0u8; 256];
    let start = crate::arch::pit::ticks();
    let result = loop {
        if let Ok(length) = crate::ipc::receive(reply_channel, &mut reply) {
            break Some(alloc::string::String::from(
                core::str::from_utf8(&reply[..length]).unwrap_or("<binary>"),
            ));
        }
        if crate::arch::pit::ticks().saturating_sub(start) >= timeout {
            break None;
        }
        sched::sleep_ticks(1);
    };
    crate::ipc::close(reply_channel, sched::current_id());
    result
}

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut words = text.split(' ');
    while let Some(word) = words.next() {
        if word == key {
            return words.next();
        }
    }
    None
}

/// Boot-time multicore gate: start the service, run a depth-12 search, then a
/// 500 ms time-only search, and require the AP workers to have run.
pub fn multicore_self_test() -> bool {
    if !running() {
        start();
    }
    let mut channel = None;
    for _ in 0..9000 {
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

    let online = crate::smp::online_count();
    let Some(info) = service_info(channel) else {
        println!("engine: multicore FAIL (info timeout)");
        return false;
    };
    println!("engine: {}", info);
    let threads = field(&info, "threads").and_then(|value| value.parse::<usize>().ok());
    let threads_ok = threads == Some(online);
    println!(
        "engine: threads {} of {} online {}",
        threads.unwrap_or(0),
        online,
        if threads_ok { "PASS" } else { "FAIL" }
    );

    // A depth-12 probe is fast on native hardware but can take minutes when
    // many TCG vCPUs share a small build host, so scale the deadline.
    let depth_timeout = 12000 + online as u64 * 1000;
    let Some(result) = service_search(channel, 12, 0, depth_timeout) else {
        println!("engine: multicore FAIL (depth search)");
        return false;
    };
    println!("engine: {}", result);
    let ap = crate::ap_sched::stats();
    println!(
        "engine: AP tasks {} switches {} ticks {}",
        ap.tasks, ap.switches, ap.ticks
    );
    let depth_ok = result.starts_with("bestmove ")
        && result.contains("nodes")
        && ap.tasks >= online.saturating_sub(1)
        && ap.switches > 0;

    let Some(time_result) = service_search(channel, 0, 500, 6000) else {
        println!("engine: time control FAIL (timeout)");
        return false;
    };
    println!("engine: {}", time_result);
    let time_ok = time_result.starts_with("bestmove ") && time_result.contains("nodes");
    println!(
        "engine: time control {}",
        if time_ok { "PASS" } else { "FAIL" }
    );
    println!(
        "engine: multicore {}",
        if depth_ok { "PASS" } else { "FAIL" }
    );
    depth_ok && time_ok && threads_ok
}
