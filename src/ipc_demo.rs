//! Kernel echo service used to test cross-task channels and discovery.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::{ipc, sched};

static STARTED: AtomicBool = AtomicBool::new(false);

pub fn start() -> bool {
    if STARTED.swap(true, Ordering::AcqRel) {
        return true;
    }
    if sched::spawn(b"echo", echo_main).is_none() {
        STARTED.store(false, Ordering::Release);
        return false;
    }
    true
}

fn echo_main() {
    let owner = sched::current_id();
    let Some(channel) = ipc::create(owner) else {
        return;
    };
    if !ipc::register(b"echo", channel) {
        return;
    }
    let mut buffer = [0u8; ipc::MESSAGE_SIZE];
    loop {
        match ipc::receive(channel, &mut buffer) {
            Ok(length) => {
                let _ = ipc::send(channel, &buffer[..length]);
            }
            Err(_) => sched::sleep_ticks(1),
        }
    }
}
