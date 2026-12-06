//! Preemptive round-robin scheduler for kernel threads.
//!
//! Every task owns a kernel stack, a saved register frame, and an FXSAVE area.
//! The timer interrupt reschedules after acknowledging the PIT, so a thread
//! that never yields is still preempted.  The current task can also block
//! itself with `sleep_ticks`, yield explicitly, or exit.
//!
//! User tasks are scheduler tasks too, each with its own PML4/CR3.  A timer
//! interrupt taken from user mode runs on that task's own kernel stack
//! (TSS.rsp0), so it can switch to other user processes or kernel threads and
//! later resume the user context with iretq.

use core::ptr;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{cpu, gdt, interrupts, pit};
use crate::ipc;
use crate::memory::{frames, paging};
use crate::ramfs;
use crate::sync::SyncUnsafeCell;
use crate::user;

core::arch::global_asm!(include_str!("switch.s"), options(att_syntax));

pub const MAX_TASKS: usize = 12;
const STACK_SIZE: usize = 16 * 1024;
const NAME_SIZE: usize = 16;
const IDLE_ID: u64 = 2;
pub const MAX_FILES: usize = 8;
const PATH_SIZE: usize = 128;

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

#[derive(Clone, Copy)]
struct OpenFile {
    open: bool,
    path_len: u8,
    offset: u32,
    path: [u8; PATH_SIZE],
}

impl OpenFile {
    const fn closed() -> Self {
        Self {
            open: false,
            path_len: 0,
            offset: 0,
            path: [0; PATH_SIZE],
        }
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
    cr3: u64,
    heap_break: u64,
    wake_tick: u64,
    runtime_ticks: u64,
    switches: u64,
    work: u64,
    name: [u8; NAME_SIZE],
    name_len: usize,
    entry: Option<TaskEntry>,
    files: [OpenFile; MAX_FILES],
    user_entry: u64,
    user_stack: u64,
    state: State,
    present: bool,
    is_idle: bool,
    user: bool,
    foreground: bool,
}

impl Task {
    const fn new() -> Self {
        Self {
            fx: FxArea::new(),
            id: 0,
            saved_rsp: 0,
            cr3: 0,
            heap_break: 0,
            wake_tick: 0,
            runtime_ticks: 0,
            switches: 0,
            work: 0,
            name: [0; NAME_SIZE],
            name_len: 0,
            entry: None,
            files: [OpenFile::closed(); MAX_FILES],
            user_entry: 0,
            user_stack: 0,
            state: State::Unused,
            present: false,
            is_idle: false,
            user: false,
            foreground: false,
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
    pub user: bool,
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
            user: false,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Stats {
    pub tasks: usize,
    pub idle_ticks: u64,
    pub switches: u64,
    pub preemptions: u64,
    pub timer_ticks: u64,
    pub user_preemptions: u64,
    pub user_exits: u64,
    pub foreground_active: bool,
    pub started: bool,
}

struct Scheduler {
    tasks: [Task; MAX_TASKS],
    current: usize,
    next_id: u64,
    switches: u64,
    preemptions: u64,
    timer_ticks: u64,
    user_preemptions: u64,
    user_exits: u64,
    foreground_active: bool,
    user_exited: bool,
    user_status: u64,
    user_waiter: usize,
    kernel_cr3: u64,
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
            user_preemptions: 0,
            user_exits: 0,
            foreground_active: false,
            user_exited: false,
            user_status: 0,
            user_waiter: usize::MAX,
            kernel_cr3: 0,
            initialized: false,
            started: false,
        }
    }
}

static SCHEDULER: SyncUnsafeCell<Scheduler> = SyncUnsafeCell::new(Scheduler::new());
static IDLE_TICKS: AtomicU64 = AtomicU64::new(0);

extern "C" {
    fn task_switch(old_rsp: *mut u64, new_rsp: u64, old_fx: *mut u8, new_fx: *const u8);
}

fn scheduler() -> *mut Scheduler {
    SCHEDULER.get()
}

fn stack_top(index: usize) -> u64 {
    let arena = STACKS.get();
    unsafe {
        let base = ptr::addr_of_mut!((*arena).bytes) as *mut u8;
        base.add((index + 1) * STACK_SIZE) as u64 & !15
    }
}

fn set_task_rsp0(index: usize) {
    let sched = scheduler();
    unsafe {
        if (*sched).tasks[index].user {
            gdt::set_rsp0(0, stack_top(index));
        } else {
            gdt::set_rsp0(0, gdt::privilege_stack_top(0));
        }
    }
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
            task.cr3 = cpu::read_cr3() & !0xFFF;
            prepare_fx(&mut task.fx);
            (*sched).current = 0;
            (*sched).next_id = IDLE_ID;
            (*sched).foreground_active = false;
            (*sched).user_exited = false;
            (*sched).user_waiter = usize::MAX;
            (*sched).kernel_cr3 = cpu::read_cr3() & !0xFFF;
            crate::process::note_cpu_root(0, (*sched).kernel_cr3);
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
            let id = (*sched).tasks[current].id;
            ipc::close_owned(id);
            (*sched).tasks[current].state = State::Dead;
            schedule_locked(false, false);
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
) -> Option<usize> {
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
    task.files = [OpenFile::closed(); MAX_FILES];
    task.user_entry = 0;
    task.user_stack = 0;
    task.saved_rsp = prepare_stack(index);
    task.cr3 = (*sched).kernel_cr3;
    task.wake_tick = 0;
    task.runtime_ticks = 0;
    task.switches = 0;
    task.work = 0;
    task.is_idle = is_idle;
    task.user = false;
    task.foreground = false;
    task.set_name(name);
    prepare_fx(&mut task.fx);
    Some(index)
}

pub fn spawn(name: &[u8], entry: TaskEntry) -> Option<u64> {
    let enabled = interrupts::disable();
    let index = unsafe { spawn_locked(scheduler(), name, entry, false) };
    let id = index.map(|index| unsafe { (*scheduler()).tasks[index].id });
    if enabled {
        interrupts::enable();
    }
    id
}

fn user_task_entry() {
    interrupts::enable();
    let (entry, stack) = unsafe {
        let sched = scheduler();
        let task = &(*sched).tasks[(*sched).current];
        (task.user_entry, task.user_stack)
    };
    crate::user::start(entry, stack)
}

/// Start a ring-3 task in the shared user address space.  Only one user task
/// can be active at a time; the caller waits with `wait_for_user_exit`.
pub fn spawn_user(name: &[u8], entry: u64, stack: u64, cr3: u64) -> Option<u64> {
    let enabled = interrupts::disable();
    let id = unsafe {
        let sched = scheduler();
        if !(*sched).started || (*sched).foreground_active {
            None
        } else if let Some(index) = spawn_locked(sched, name, user_task_entry, false) {
            let task = &mut (*sched).tasks[index];
            task.user = true;
            task.foreground = true;
            task.user_entry = entry;
            task.user_stack = stack;
            task.cr3 = cr3;
            task.heap_break = user::USER_HEAP;
            if crate::process::attach_thread(cr3).is_none() {
                task.state = State::Dead;
                None
            } else {
                (*sched).foreground_active = true;
                (*sched).user_exited = false;
                (*sched).user_status = 0;
                (*sched).user_waiter = usize::MAX;
                Some(task.id)
            }
        } else {
            None
        }
    };
    if enabled {
        interrupts::enable();
    }
    id
}

/// Start a background ring-3 task in its own address space.  It is not waited
/// on by the foreground desktop waiter; the creator owns the image lifetime.
pub fn spawn_user_background(name: &[u8], entry: u64, stack: u64, cr3: u64) -> Option<u64> {
    let enabled = interrupts::disable();
    let id = unsafe {
        let sched = scheduler();
        if !(*sched).started {
            None
        } else if let Some(index) = spawn_locked(sched, name, user_task_entry, false) {
            let task = &mut (*sched).tasks[index];
            task.user = true;
            task.foreground = false;
            task.user_entry = entry;
            task.user_stack = stack;
            task.cr3 = cr3;
            task.heap_break = user::USER_HEAP;
            if crate::process::attach_thread(cr3).is_none() {
                task.state = State::Dead;
                None
            } else {
                Some(task.id)
            }
        } else {
            None
        }
    };
    if enabled {
        interrupts::enable();
    }
    id
}

/// True when no live task owns `id` anymore.
pub fn task_finished(id: u64) -> bool {
    let enabled = interrupts::disable();
    let mut finished = true;
    unsafe {
        let sched = scheduler();
        for task in &(*sched).tasks {
            if task.present && task.id == id {
                finished = task.state == State::Dead || task.state == State::Unused;
                break;
            }
        }
    }
    if enabled {
        interrupts::enable();
    }
    finished
}

pub fn note_idle(ticks: u64) {
    IDLE_TICKS.fetch_add(ticks, Ordering::Relaxed);
}

pub fn current_id() -> u64 {
    let enabled = interrupts::disable();
    let id = unsafe {
        let sched = scheduler();
        (*sched).tasks[(*sched).current].id
    };
    if enabled {
        interrupts::enable();
    }
    id
}

pub fn current_cr3() -> Option<u64> {
    let enabled = interrupts::disable();
    let cr3 = unsafe {
        let sched = scheduler();
        let current = (*sched).current;
        let task = &(*sched).tasks[current];
        if task.present && task.user {
            Some(task.cr3)
        } else {
            None
        }
    };
    if enabled {
        interrupts::enable();
    }
    cr3
}

pub fn current_is_user() -> bool {
    let enabled = interrupts::disable();
    let user = unsafe {
        let sched = scheduler();
        (*sched).tasks[(*sched).current].user
    };
    if enabled {
        interrupts::enable();
    }
    user
}

/// Block the caller until the active user task exits, then return its status.
pub fn wait_for_user_exit() -> u64 {
    let enabled = interrupts::disable();
    let status = unsafe {
        let sched = scheduler();
        if (*sched).user_exited {
            (*sched).user_exited = false;
            (*sched).user_status
        } else {
            let current = (*sched).current;
            (*sched).user_waiter = current;
            (*sched).tasks[current].state = State::Blocked;
            (*sched).tasks[current].wake_tick = u64::MAX;
            schedule_locked(false, false);
            (*sched).user_exited = false;
            (*sched).user_status
        }
    };
    if enabled {
        interrupts::enable();
    }
    status
}

/// Terminate the current ring-3 task and hand control back to its waiter.
pub fn exit_current_user(status: u64) -> ! {
    interrupts::disable();
    unsafe {
        let sched = scheduler();
        let current = (*sched).current;
        let foreground = (*sched).tasks[current].foreground;
        let id = (*sched).tasks[current].id;
        let cr3 = (*sched).tasks[current].cr3;
        ipc::close_owned(id);
        (*sched).tasks[current].state = State::Dead;
        crate::process::detach_thread(cr3);
        (*sched).user_exits = (*sched).user_exits.wrapping_add(1);
        if foreground {
            (*sched).foreground_active = false;
            (*sched).user_exited = true;
            (*sched).user_status = status;
            let waiter = (*sched).user_waiter;
            if waiter != usize::MAX {
                if (*sched).tasks[waiter].present && (*sched).tasks[waiter].state == State::Blocked
                {
                    (*sched).tasks[waiter].state = State::Ready;
                    (*sched).tasks[waiter].wake_tick = 0;
                }
                (*sched).user_waiter = usize::MAX;
            }
        }
        schedule_locked(false, false);
    }
    loop {
        interrupts::halt();
    }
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
pub fn on_timer_tick(from_user: bool) {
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
        if crate::smp::preempt_count() == 0 {
            schedule_locked(true, from_user);
        }
    }
}

unsafe fn schedule_locked(preempting: bool, from_user: bool) -> bool {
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
    if from_user {
        (*sched).user_preemptions = (*sched).user_preemptions.wrapping_add(1);
    }
    set_task_rsp0(next);
    cpu::write_cr3((*sched).tasks[next].cr3);
    crate::process::note_cpu_root(0, (*sched).tasks[next].cr3);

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
            schedule_locked(false, false)
        } else {
            false
        }
    };
    if enabled {
        interrupts::enable();
    }
    switched
}

/// Open a ramfs file for the current user task.  Returns fd >= 3 or u64::MAX.
pub fn open_file(path: &str) -> u64 {
    if !ramfs::exists(path) || path.len() > PATH_SIZE - 1 {
        return u64::MAX;
    }
    let enabled = interrupts::disable();
    let result = unsafe {
        let sched = scheduler();
        let current = (*sched).current;
        let task = &mut (*sched).tasks[current];
        if !task.user {
            u64::MAX
        } else {
            let mut slot = None;
            for fd in 3..MAX_FILES {
                if !task.files[fd].open {
                    slot = Some(fd);
                    break;
                }
            }
            if let Some(fd) = slot {
                let file = &mut task.files[fd];
                file.open = true;
                file.offset = 0;
                file.path_len = path.len() as u8;
                file.path[..path.len()].copy_from_slice(path.as_bytes());
                fd as u64
            } else {
                u64::MAX
            }
        }
    };
    if enabled {
        interrupts::enable();
    }
    result
}

/// Read from an open file at its current offset.
pub fn read_file(fd: u64, destination: &mut [u8]) -> u64 {
    if fd < 3 || fd as usize >= MAX_FILES {
        return u64::MAX;
    }
    let enabled = interrupts::disable();
    let (path, length, offset) = unsafe {
        let sched = scheduler();
        let current = (*sched).current;
        let task = &(*sched).tasks[current];
        let file = &task.files[fd as usize];
        if !task.user || !file.open {
            ([0u8; PATH_SIZE], 0, 0)
        } else {
            (file.path, file.path_len as usize, file.offset as usize)
        }
    };
    if enabled {
        interrupts::enable();
    }
    if length == 0 {
        return u64::MAX;
    }
    let Ok(path) = core::str::from_utf8(&path[..length]) else {
        return u64::MAX;
    };
    let Some(read) = ramfs::read_at(path, offset, destination) else {
        return u64::MAX;
    };
    let enabled = interrupts::disable();
    unsafe {
        let sched = scheduler();
        let current = (*sched).current;
        let file = &mut (*sched).tasks[current].files[fd as usize];
        if file.open {
            file.offset = file.offset.saturating_add(read as u32);
        }
    }
    if enabled {
        interrupts::enable();
    }
    read as u64
}

pub fn close_file(fd: u64) -> u64 {
    if fd < 3 || fd as usize >= MAX_FILES {
        return u64::MAX;
    }
    let enabled = interrupts::disable();
    let result = unsafe {
        let sched = scheduler();
        let current = (*sched).current;
        let file = &mut (*sched).tasks[current].files[fd as usize];
        if file.open {
            *file = OpenFile::closed();
            0
        } else {
            u64::MAX
        }
    };
    if enabled {
        interrupts::enable();
    }
    result
}

/// Allocate `length` zeroed bytes in the current user task's anonymous heap.
/// Returns the virtual base, or `u64::MAX` on failure.  This is a bump
/// allocator; `process::destroy` frees the whole heap window when the task
/// exits.
pub fn mmap(length: u64) -> u64 {
    const MAX_ALLOCATION: u64 = 512 * 1024 * 1024;
    let enabled = interrupts::disable();
    let reservation = unsafe {
        let sched = scheduler();
        let current = (*sched).current;
        let task = &mut (*sched).tasks[current];
        if !task.user || !task.present {
            None
        } else {
            let length = length.max(1).div_ceil(paging::PAGE_SIZE) * paging::PAGE_SIZE;
            let end = task.heap_break.saturating_add(length);
            if length > MAX_ALLOCATION || end > user::USER_HEAP + user::USER_HEAP_SIZE {
                None
            } else {
                let start = task.heap_break;
                task.heap_break = end;
                Some((task.cr3, start, end))
            }
        }
    };
    if enabled {
        interrupts::enable();
    }
    let Some((cr3, start, end)) = reservation else {
        return u64::MAX;
    };

    // Map and zero one page at a time with interrupts enabled.  The heap
    // break is already reserved, so a timer switch cannot hand this range to
    // another allocation while the pages are being prepared.
    let mut virt = start;
    while virt < end {
        let Some(frame) = frames::alloc_frame() else {
            break;
        };
        unsafe {
            core::ptr::write_bytes(frame as *mut u8, 0, paging::PAGE_SIZE as usize);
        }
        if paging::map_user_page_in(cr3, virt, frame, true).is_err() {
            frames::free_frame(frame);
            break;
        }
        virt += paging::PAGE_SIZE;
    }

    if virt == end {
        return start;
    }

    let mut undo = start;
    while undo < virt {
        if let Some(frame) = paging::unmap_page_in(cr3, undo) {
            frames::free_frame(frame);
        }
        undo += paging::PAGE_SIZE;
    }
    let enabled = interrupts::disable();
    unsafe {
        let sched = scheduler();
        let current = (*sched).current;
        let task = &mut (*sched).tasks[current];
        if task.cr3 == cr3 && task.heap_break == end {
            task.heap_break = start;
        }
    }
    if enabled {
        interrupts::enable();
    }
    u64::MAX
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
            schedule_locked(false, false);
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
                if task.user {
                    crate::process::detach_thread(task.cr3);
                }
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
                user: task.user,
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
            idle_ticks: IDLE_TICKS.load(Ordering::Relaxed),
            switches: (*sched).switches,
            preemptions: (*sched).preemptions,
            timer_ticks: (*sched).timer_ticks,
            user_preemptions: (*sched).user_preemptions,
            user_exits: (*sched).user_exits,
            foreground_active: (*sched).foreground_active,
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
