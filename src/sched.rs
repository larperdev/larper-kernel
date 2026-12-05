//! Preemptive round-robin scheduler for kernel threads.
//!
//! Every task owns a kernel stack, a saved register frame, and an FXSAVE area.
//! The timer interrupt reschedules after acknowledging the PIT, so a thread
//! that never yields is still preempted.  The current task can also block
//! itself with `sleep_ticks`, yield explicitly, or exit.
//!
//! The ring-3 desktop is still outside this scheduler: interrupts taken from
//! ring 3 are not preempted yet.  Userland `SYS_YIELD` does call into the
//! scheduler, so kernel threads still get CPU time while the desktop is up.

use core::ptr;

use crate::arch::{interrupts, pit};
use crate::sync::SyncUnsafeCell;

core::arch::global_asm!(include_str!("switch.s"), options(att_syntax));

pub const MAX_TASKS: usize = 12;
const STACK_SIZE: usize = 16 * 1024;
const NAME_SIZE: usize = 16;
const IDLE_ID: u64 = 2;

#[repr(align(16))]
struct StackArena {
    bytes: [u8; MAX_TASKS * STACK_SIZE],
}

static STACKS: SyncUnsafeCell<StackArena> = SyncUnsafeCell::new(StackArena {
    bytes: [0; MAX_TASKS * STACK_SIZE],
});

#[repr(align(16))]
#[derive(Clone, Copy)]
struct FxArea {
    bytes: [u8; 512],
}

impl FxArea {
    const fn new() -> Self {
        Self { bytes: [0; 512] }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Unused,
    Ready,
    Running,
    Blocked,
    Dead,
}

impl State {
    fn label(self) -> &'static str {
        match self {
            State::Unused => "unused",
            State::Ready => "ready",
            State::Running => "running",
            State::Blocked => "blocked",
            State::Dead => "dead",
        }
    }
}

pub type TaskEntry = fn();

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Task {
    fx: FxArea,
    id: u64,
    saved_rsp: u64,
    wake_tick: u64,
    runtime_ticks: u64,
    switches: u64,
    work: u64,
    name: [u8; NAME_SIZE],
    name_len: usize,
    entry: Option<TaskEntry>,
    state: State,
    present: bool,
    is_idle: bool,
}

impl Task {
    const fn new() -> Self {
        Self {
            fx: FxArea::new(),
            id: 0,
            saved_rsp: 0,
            wake_tick: 0,
            runtime_ticks: 0,
            switches: 0,
            work: 0,
            name: [0; NAME_SIZE],
            name_len: 0,
            entry: None,
            state: State::Unused,
            present: false,
            is_idle: false,
        }
    }

    fn set_name(&mut self, name: &[u8]) {
        let length = name.len().min(NAME_SIZE);
        self.name = [0; NAME_SIZE];
        self.name[..length].copy_from_slice(&name[..length]);
        self.name_len = length;
    }
}

#[derive(Clone, Copy)]
pub struct TaskInfo {
    pub id: u64,
    pub name: [u8; NAME_SIZE],
    pub name_len: usize,
    pub state: &'static str,
    pub runtime_ticks: u64,
    pub switches: u64,
    pub work: u64,
}

impl TaskInfo {
    pub const fn empty() -> Self {
        Self {
            id: 0,
            name: [0; NAME_SIZE],
            name_len: 0,
            state: "unused",
            runtime_ticks: 0,
            switches: 0,
            work: 0,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Stats {
    pub tasks: usize,
    pub switches: u64,
    pub preemptions: u64,
    pub timer_ticks: u64,
    pub started: bool,
}

struct Scheduler {
    tasks: [Task; MAX_TASKS],
    current: usize,
    next_id: u64,
    switches: u64,
    preemptions: u64,
    timer_ticks: u64,
    initialized: bool,
    started: bool,
}

impl Scheduler {
    const fn new() -> Self {
        Self {
            tasks: [Task::new(); MAX_TASKS],
            current: 0,
            next_id: 2,
            switches: 0,
            preemptions: 0,
            timer_ticks: 0,
            initialized: false,
            started: false,
        }
    }
}

static SCHEDULER: SyncUnsafeCell<Scheduler> = SyncUnsafeCell::new(Scheduler::new());

extern "C" {
    fn task_switch(old_rsp: *mut u64, new_rsp: u64, old_fx: *mut u8, new_fx: *const u8);
}

fn scheduler() -> *mut Scheduler {
    SCHEDULER.get()
}

fn prepare_fx(fx: &mut FxArea) {
    fx.bytes.fill(0);
    fx.bytes[0..2].copy_from_slice(&0x037Fu16.to_le_bytes()); // x87 control word
    fx.bytes[24..28].copy_from_slice(&0x1F80u32.to_le_bytes()); // MXCSR
}

/// Register the boot thread as task 0.  Must run before the scheduler starts.
pub fn init() {
    let enabled = interrupts::disable();
    unsafe {
        let sched = scheduler();
        if !(*sched).initialized {
            let task = &mut (*sched).tasks[0];
            task.present = true;
            task.id = 1;
            task.set_name(b"main");
            task.state = State::Running;
            task.saved_rsp = 0;
            prepare_fx(&mut task.fx);
            (*sched).current = 0;
            (*sched).next_id = IDLE_ID;
            (*sched).initialized = true;
        }
    }
    if enabled {
        interrupts::enable();
    }
}

/// Start timer preemption and create the idle task.  Safe to call twice.
pub fn start() {
    let enabled = interrupts::disable();
    unsafe {
        let sched = scheduler();
        if (*sched).initialized && !(*sched).started {
            (*sched).started = true;
            let _ = spawn_locked(sched, b"idle", idle_main, true);
        }
    }
    if enabled {
        interrupts::enable();
    }
}

pub fn started() -> bool {
    let enabled = interrupts::disable();
    let value = unsafe { (*scheduler()).started };
    if enabled {
        interrupts::enable();
    }
    value
}

fn task_entry() -> ! {
    interrupts::enable();
    let entry = unsafe {
        let sched = scheduler();
        (*sched).tasks[(*sched).current].entry
    };
    if let Some(entry) = entry {
        entry();
    }
    exit_current()
}

fn exit_current() -> ! {
    interrupts::disable();
    unsafe {
        let sched = scheduler();
        if (*sched).started {
            let current = (*sched).current;
            (*sched).tasks[current].state = State::Dead;
            schedule_locked(false);
        }
    }
    loop {
        interrupts::halt();
    }
}

unsafe fn prepare_stack(index: usize) -> u64 {
    let arena = STACKS.get();
    let base = ptr::addr_of_mut!((*arena).bytes) as *mut u8;
    let top = base.add((index + 1) * STACK_SIZE) as u64 & !15;
    let return_slot = top - 16;
    let frame = (return_slot - 48) as *mut u64;
    ptr::write_bytes(frame as *mut u8, 0, 64);
    let entry: fn() -> ! = task_entry;
    frame.add(6).write_volatile(entry as usize as u64);
    frame as u64
}

unsafe fn spawn_locked(
    sched: *mut Scheduler,
    name: &[u8],
    entry: TaskEntry,
    is_idle: bool,
) -> Option<u64> {
    if !(*sched).initialized {
        return None;
    }
    let mut slot = None;
    for index in 0..MAX_TASKS {
        if index == (*sched).current {
            continue;
        }
        let task = &(*sched).tasks[index];
        if !task.present || task.state == State::Dead {
            slot = Some(index);
            break;
        }
    }
    let index = slot?;
    let id = (*sched).next_id;
    (*sched).next_id = id.wrapping_add(1);
    let task = &mut (*sched).tasks[index];
    task.present = true;
    task.id = id;
    task.state = State::Ready;
    task.entry = Some(entry);
    task.saved_rsp = prepare_stack(index);
    task.wake_tick = 0;
    task.runtime_ticks = 0;
    task.switches = 0;
    task.work = 0;
    task.is_idle = is_idle;
    task.set_name(name);
    prepare_fx(&mut task.fx);
    Some(id)
}

pub fn spawn(name: &[u8], entry: TaskEntry) -> Option<u64> {
    let enabled = interrupts::disable();
    let id = unsafe { spawn_locked(scheduler(), name, entry, false) };
    if enabled {
        interrupts::enable();
    }
    id
}

/// A demo kernel thread: increments its work counter forever.  The timer
/// preempts it, so it never needs to yield.
pub fn worker_main() {
    loop {
        add_work(1);
        for _ in 0..256 {
            core::hint::spin_loop();
        }
    }
}

fn idle_main() {
    interrupts::enable();
    loop {
        interrupts::halt();
    }
}

pub fn add_work(amount: u64) {
    let enabled = interrupts::disable();
    unsafe {
        let sched = scheduler();
        let index = (*sched).current;
        let task = &mut (*sched).tasks[index];
        task.work = task.work.saturating_add(amount);
    }
    if enabled {
        interrupts::enable();
    }
}

/// Called by IRQ0 after the PIT and PIC have been acknowledged.  Interrupts are
/// already disabled by the interrupt gate.
pub fn on_timer_tick() {
    unsafe {
        let sched = scheduler();
        if !(*sched).started {
            return;
        }
        (*sched).timer_ticks = (*sched).timer_ticks.wrapping_add(1);
        let current = (*sched).current;
        (*sched).tasks[current].runtime_ticks =
            (*sched).tasks[current].runtime_ticks.wrapping_add(1);
        let now = pit::ticks();
        for index in 0..MAX_TASKS {
            let task = &mut (*sched).tasks[index];
            if task.present && task.state == State::Blocked && task.wake_tick <= now {
                task.state = State::Ready;
                task.wake_tick = 0;
            }
        }
        schedule_locked(true);
    }
}

unsafe fn schedule_locked(preempting: bool) -> bool {
    let sched = scheduler();
    if !(*sched).started {
        return false;
    }
    let current = (*sched).current;
    let current_state = (*sched).tasks[current].state;

    let mut next = None;
    for offset in 1..=MAX_TASKS {
        let index = (current + offset) % MAX_TASKS;
        let task = &(*sched).tasks[index];
        if task.present && task.state == State::Ready && !task.is_idle {
            next = Some(index);
            break;
        }
    }
    if next.is_none() && current_state != State::Running {
        for offset in 1..=MAX_TASKS {
            let index = (current + offset) % MAX_TASKS;
            let task = &(*sched).tasks[index];
            if task.present && task.state == State::Ready && task.is_idle {
                next = Some(index);
                break;
            }
        }
    }
    let Some(next) = next else {
        if current_state == State::Ready {
            (*sched).tasks[current].state = State::Running;
        }
        return false;
    };

    if current_state == State::Running {
        (*sched).tasks[current].state = State::Ready;
    }
    (*sched).tasks[next].state = State::Running;
    (*sched).current = next;
    (*sched).tasks[next].switches = (*sched).tasks[next].switches.wrapping_add(1);
    (*sched).switches = (*sched).switches.wrapping_add(1);
    if preempting {
        (*sched).preemptions = (*sched).preemptions.wrapping_add(1);
    }

    let old_rsp = ptr::addr_of_mut!((*sched).tasks[current].saved_rsp);
    let new_rsp = (*sched).tasks[next].saved_rsp;
    let old_fx = ptr::addr_of_mut!((*sched).tasks[current].fx.bytes) as *mut u8;
    let new_fx = ptr::addr_of!((*sched).tasks[next].fx.bytes) as *const u8;
    task_switch(old_rsp, new_rsp, old_fx, new_fx);
    true
}

/// Give other ready tasks a chance to run.  Returns true if a context switch
/// happened before control came back to the caller.
pub fn yield_now() -> bool {
    let enabled = interrupts::disable();
    let switched = unsafe {
        let sched = scheduler();
        if (*sched).started {
            schedule_locked(false)
        } else {
            false
        }
    };
    if enabled {
        interrupts::enable();
    }
    switched
}

/// Block the current task until `ticks` timer interrupts have elapsed.
pub fn sleep_ticks(ticks: u64) {
    let enabled = interrupts::disable();
    unsafe {
        let sched = scheduler();
        if (*sched).started {
            let current = (*sched).current;
            (*sched).tasks[current].state = State::Blocked;
            (*sched).tasks[current].wake_tick = pit::ticks().saturating_add(ticks.max(1));
            schedule_locked(false);
        }
    }
    if enabled {
        interrupts::enable();
    }
}

pub fn sleep_ms(milliseconds: u64) {
    let ticks = milliseconds
        .saturating_mul(pit::FREQUENCY_HZ)
        .saturating_add(999)
        / 1000;
    sleep_ticks(ticks);
}

/// Mark a task dead.  The current task and the idle task cannot be killed.
pub fn kill(id: u64) -> bool {
    let enabled = interrupts::disable();
    let mut killed = false;
    unsafe {
        let sched = scheduler();
        let current = (*sched).current;
        for index in 0..MAX_TASKS {
            if index == current {
                continue;
            }
            let task = &mut (*sched).tasks[index];
            if task.present && task.id == id && !task.is_idle && task.state != State::Dead {
                task.state = State::Dead;
                killed = true;
                break;
            }
        }
    }
    if enabled {
        interrupts::enable();
    }
    killed
}

pub fn snapshot(out: &mut [TaskInfo]) -> usize {
    let enabled = interrupts::disable();
    let mut count = 0;
    unsafe {
        let sched = scheduler();
        for index in 0..MAX_TASKS {
            let task = &(*sched).tasks[index];
            if !task.present || task.state == State::Dead || task.state == State::Unused {
                continue;
            }
            if count >= out.len() {
                break;
            }
            out[count] = TaskInfo {
                id: task.id,
                name: task.name,
                name_len: task.name_len,
                state: task.state.label(),
                runtime_ticks: task.runtime_ticks,
                switches: task.switches,
                work: task.work,
            };
            count += 1;
        }
    }
    if enabled {
        interrupts::enable();
    }
    count
}

pub fn stats() -> Stats {
    let enabled = interrupts::disable();
    let stats = unsafe {
        let sched = scheduler();
        let mut tasks = 0;
        for task in &(*sched).tasks {
            if task.present && task.state != State::Dead {
                tasks += 1;
            }
        }
        Stats {
            tasks,
            switches: (*sched).switches,
            preemptions: (*sched).preemptions,
            timer_ticks: (*sched).timer_ticks,
            started: (*sched).started,
        }
    };
    if enabled {
        interrupts::enable();
    }
    stats
}

fn find_work(infos: &[TaskInfo], id: u64) -> Option<u64> {
    infos
        .iter()
        .find(|info| info.id == id)
        .map(|info| info.work)
}

/// Spawn three workers, let the timer preempt between them, and verify that all
/// of them made progress.  The shell's `schedtest` command and the boot
/// self-test both use this.
pub fn self_test() -> bool {
    start();
    let names: [&[u8]; 3] = [b"test-a", b"test-b", b"test-c"];
    let mut ids = [0u64; 3];
    for (index, name) in names.iter().enumerate() {
        match spawn(name, worker_main) {
            Some(id) => ids[index] = id,
            None => return false,
        }
    }

    sleep_ticks(60);

    let mut infos = [TaskInfo::empty(); MAX_TASKS];
    let count = snapshot(&mut infos);
    let mut passed = true;
    for id in ids {
        match find_work(&infos[..count], id) {
            Some(work) if work > 0 => {}
            _ => passed = false,
        }
    }
    for id in ids {
        if !kill(id) {
            passed = false;
        }
    }
    passed
}
