//! One background user process, loaded from an embedded ELF image.
//!
//! The shell starts it with `uspawn`; a later poll reaps its address space once
//! the scheduler task has exited.  This is intentionally one job: it is a
//! stepping stone to a real process table, not a process manager.

use crate::process::{self, Image};
use crate::sched;
use crate::sync::SyncUnsafeCell;

const WORKER_ELF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/worker.elf"));

struct Job {
    id: u64,
    image: Image,
}

static JOB: SyncUnsafeCell<Option<Job>> = SyncUnsafeCell::new(None);

pub fn worker_image() -> &'static [u8] {
    WORKER_ELF
}

pub fn spawn() -> Result<u64, &'static str> {
    let job = unsafe { &mut *JOB.get() };
    if let Some(existing) = job {
        if !sched::task_finished(existing.id) {
            return Err("a background worker is already running");
        }
        process::destroy(&existing.image);
        *job = None;
    }

    let image = process::load(WORKER_ELF).ok_or("failed to load worker ELF")?;
    match sched::spawn_user_background(b"worker", image.entry, image.stack_top, image.root) {
        Some(id) => {
            *job = Some(Job { id, image });
            Ok(id)
        }
        None => {
            process::destroy(&image);
            Err("no free task slot")
        }
    }
}

/// Free the job's address space after its task has exited.
pub fn poll() {
    let job = unsafe { &mut *JOB.get() };
    let finished = match job {
        Some(existing) => sched::task_finished(existing.id),
        None => return,
    };
    if finished {
        if let Some(existing) = job.take() {
            process::destroy(&existing.image);
        }
    }
}
