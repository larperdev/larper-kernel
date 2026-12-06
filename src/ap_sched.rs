//! Preemptive round-robin scheduler for application processors.
//!
//! Tasks are pinned to one CPU.  APs run the idle loop on their boot stack;
//! the LAPIC timer vector 0x40 preempts them and switches between kernel
//! threads.  CPU 0 remains owned by the original scheduler.

use core::ptr;
use core::sync::atomic::{compiler_fence, AtomicBool, AtomicU64, AtomicUsize, Ordering};

use crate::acpi::MAX_CPUS;
use crate::arch::{apic, cpu, gdt, interrupts};
use crate::sync::{IrqSpinLock, SyncUnsafeCell};

/// One scheduler slot per possible application processor.  The engine may
/// create one helper thread per online AP.
const MAX_AP_TASKS: usize = crate::acpi::MAX_CPUS;
const STACK_SIZE: usize = 16 * 1024;
const NAME_SIZE: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Unused,
    Ready,
    Running,
    Parked,
    Dead,
}

impl State {
    fn label(self) -> &'static str {
        match self {
            Self::Unused => "unused",
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Parked => "parked",
            Self::Dead => "dead",
        }
    }
}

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

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct ApTask {
    fx: FxArea,
    saved_rsp: u64,
    id: u64,
    cpu: u8,
    switches: u64,
    work: u64,
    name: [u8; NAME_SIZE],
    name_len: usize,
    entry: Option<fn()>,
    state: State,
    user: bool,
    cr3: u64,
    user_entry: u64,
    user_stack: u64,
    user_arg: u64,
    stack_base: u64,
    stack_pages: u64,
    stack_slot: u8,
    owns_stack: bool,
    runtime_ticks: u64,
    exit_status: u64,
    wake_pending: bool,
}

impl ApTask {
    const fn new() -> Self {
        Self {
            fx: FxArea::new(),
            saved_rsp: 0,
            id: 0,
            cpu: 0,
            switches: 0,
            work: 0,
            name: [0; NAME_SIZE],
            name_len: 0,
            entry: None,
            state: State::Unused,
            user: false,
            cr3: 0,
            user_entry: 0,
            user_stack: 0,
            user_arg: 0,
            stack_base: 0,
            stack_pages: 0,
            stack_slot: 0xFF,
            owns_stack: false,
            runtime_ticks: 0,
            exit_status: 0,
            wake_pending: false,
        }
    }

    fn set_name(&mut self, name: &[u8]) {
        let length = name.len().min(NAME_SIZE);
        self.name = [0; NAME_SIZE];
        self.name[..length].copy_from_slice(&name[..length]);
        self.name_len = length;
    }
}

#[repr(align(16))]
struct StackArena {
    bytes: [[u8; STACK_SIZE]; MAX_AP_TASKS],
}

static STACKS: SyncUnsafeCell<StackArena> = SyncUnsafeCell::new(StackArena {
    bytes: [[0; STACK_SIZE]; MAX_AP_TASKS],
});
static TASKS: IrqSpinLock<[ApTask; MAX_AP_TASKS]> =
    IrqSpinLock::new([const { ApTask::new() }; MAX_AP_TASKS]);
static CPU_CURRENT: [AtomicUsize; MAX_CPUS] = [const { AtomicUsize::new(usize::MAX) }; MAX_CPUS];
static CPU_TICKS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static IDLE_RSP: SyncUnsafeCell<[u64; MAX_CPUS]> = SyncUnsafeCell::new([0; MAX_CPUS]);
static IDLE_FX: SyncUnsafeCell<[FxArea; MAX_CPUS]> = SyncUnsafeCell::new([FxArea::new(); MAX_CPUS]);
static STARTED: AtomicBool = AtomicBool::new(false);
static NEXT_ID: AtomicU64 = AtomicU64::new(0x1000);
static EXIT_PENDING: [AtomicUsize; MAX_CPUS] = [const { AtomicUsize::new(usize::MAX) }; MAX_CPUS];
static KERNEL_CR3: AtomicU64 = AtomicU64::new(0);

extern "C" {
    fn task_switch(old_rsp: *mut u64, new_rsp: u64, old_fx: *mut u8, new_fx: *const u8);
}

fn stack_top(index: usize) -> u64 {
    let arena = STACKS.get();
    unsafe {
        let base = ptr::addr_of_mut!((*arena).bytes) as *mut u8;
        base.add((index + 1) * STACK_SIZE) as u64 & !15
    }
}

fn prepare_fx(fx: &mut FxArea) {
    fx.bytes.fill(0);
    fx.bytes[0..2].copy_from_slice(&0x037Fu16.to_le_bytes());
    fx.bytes[24..28].copy_from_slice(&0x1F80u32.to_le_bytes());
}

unsafe fn prepare_stack(index: usize) -> u64 {
    let top = stack_top(index);
    let return_slot = top - 16;
    let frame = (return_slot - 48) as *mut u64;
    ptr::write_bytes(frame as *mut u8, 0, 64);
    frame
        .add(6)
        .write_volatile(ap_task_entry as *const () as u64);
    frame as u64
}

pub fn spawn_on(cpu: usize, name: &[u8], entry: fn()) -> Option<u64> {
    if cpu == 0 || cpu >= MAX_CPUS || !crate::smp::is_online(cpu) {
        return None;
    }
    let enabled = interrupts::disable();
    let mut tasks = TASKS.lock();
    let slot = tasks.iter().position(|task| task.state == State::Unused)?;
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let task = &mut tasks[slot];
    task.id = id;
    task.cpu = cpu as u8;
    task.entry = Some(entry);
    task.state = State::Ready;
    task.user = false;
    task.user_entry = 0;
    task.user_stack = 0;
    task.user_arg = 0;
    task.stack_base = 0;
    task.stack_pages = 0;
    task.stack_slot = 0xFF;
    task.owns_stack = false;
    task.runtime_ticks = 0;
    task.exit_status = 0;
    task.wake_pending = false;
    task.cr3 = KERNEL_CR3.load(Ordering::Acquire);
    task.switches = 0;
    task.work = 0;
    task.set_name(name);
    prepare_fx(&mut task.fx);
    task.saved_rsp = unsafe { prepare_stack(slot) };
    drop(tasks);
    if enabled {
        interrupts::enable();
    }
    Some(id)
}

pub fn spawn_user_on(cpu: usize, name: &[u8], entry: u64, stack: u64, cr3: u64) -> Option<u64> {
    spawn_user_thread_on(cpu, name, entry, stack, cr3, 0)
}

pub fn spawn_user_thread_on(
    cpu: usize,
    name: &[u8],
    entry: u64,
    stack: u64,
    cr3: u64,
    argument: u64,
) -> Option<u64> {
    spawn_user_thread_inner(cpu, name, entry, stack, cr3, argument, 0, 0, 0xFF, false)
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_user_thread_stack_on(
    cpu: usize,
    name: &[u8],
    entry: u64,
    stack: u64,
    cr3: u64,
    argument: u64,
    base: u64,
    pages: u64,
    slot: u8,
) -> Option<u64> {
    spawn_user_thread_inner(
        cpu, name, entry, stack, cr3, argument, base, pages, slot, true,
    )
}

#[allow(clippy::too_many_arguments)]
fn spawn_user_thread_inner(
    cpu: usize,
    name: &[u8],
    entry: u64,
    stack: u64,
    cr3: u64,
    argument: u64,
    stack_base: u64,
    stack_pages: u64,
    stack_slot: u8,
    owns_stack: bool,
) -> Option<u64> {
    if cpu == 0 || cpu >= MAX_CPUS || !crate::smp::is_online(cpu) {
        return None;
    }
    let enabled = interrupts::disable();
    let mut tasks = TASKS.lock();
    let slot = tasks.iter().position(|task| task.state == State::Unused)?;
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let task = &mut tasks[slot];
    task.id = id;
    task.cpu = cpu as u8;
    task.entry = None;
    task.state = State::Ready;
    task.user = true;
    task.cr3 = cr3;
    task.user_entry = entry;
    task.user_stack = stack;
    task.user_arg = argument;
    task.stack_base = stack_base;
    task.stack_pages = stack_pages;
    task.stack_slot = stack_slot;
    task.owns_stack = owns_stack;
    task.runtime_ticks = 0;
    task.exit_status = 0;
    task.wake_pending = false;
    task.switches = 0;
    task.work = 0;
    task.set_name(name);
    prepare_fx(&mut task.fx);
    task.saved_rsp = unsafe { prepare_stack(slot) };
    if crate::process::attach_thread(cr3).is_none() {
        task.state = State::Unused;
        drop(tasks);
        if enabled {
            interrupts::enable();
        }
        return None;
    }
    drop(tasks);
    if enabled {
        interrupts::enable();
    }
    Some(id)
}

pub fn exit_current_user(status: u64) -> ! {
    let cpu = crate::smp::current_index();
    let index = CPU_CURRENT[cpu].load(Ordering::Acquire);
    if index < MAX_AP_TASKS {
        let mut tasks = TASKS.lock();
        tasks[index].exit_status = status;
    }
    exit_current(cpu, index)
}

pub fn yield_now() {
    let cpu = crate::smp::current_index();
    if STARTED.load(Ordering::Acquire) {
        schedule(cpu);
    }
}

pub fn dispatch(frame: &mut crate::arch::idt::InterruptFrame) {
    frame.rax = match frame.rax {
        2 => exit_current_user(frame.rdi),
        3 => crate::arch::pit::ticks(),
        8 => {
            yield_now();
            0
        }
        26 => {
            park_current();
            0
        }
        24 => crate::syscall::debug_write_user(frame.rdi, frame.rsi as usize),
        27 => unpark(frame.rdi) as u64,
        28 => crate::smp::online_count() as u64,
        _ => u64::MAX,
    };
}

pub fn park_current() {
    let cpu = crate::smp::current_index();
    if cpu == 0 || cpu >= MAX_CPUS {
        return;
    }
    let index = CPU_CURRENT[cpu].load(Ordering::Acquire);
    if index >= MAX_AP_TASKS {
        return;
    }
    {
        let mut tasks = TASKS.lock();
        if tasks[index].wake_pending {
            tasks[index].wake_pending = false;
            return;
        }
        tasks[index].state = State::Parked;
    }
    schedule(cpu);
}

pub fn unpark(id: u64) -> bool {
    let mut target_cpu = None;
    let mut found = false;
    let mut send_ipi = false;
    {
        let mut tasks = TASKS.lock();
        for task in tasks.iter_mut() {
            if task.id != id || task.state == State::Dead || task.state == State::Unused {
                continue;
            }
            found = true;
            if task.state == State::Parked {
                task.state = State::Ready;
                task.wake_pending = false;
                target_cpu = Some(task.cpu as usize);
                send_ipi = true;
            } else {
                task.wake_pending = true;
            }
            break;
        }
    }
    if send_ipi {
        if let Some(apic) = target_cpu.and_then(crate::smp::apic_id) {
            crate::arch::apic::send_reschedule(apic);
        }
    }
    found
}

pub fn on_reschedule() {
    let cpu = crate::smp::current_index();
    if cpu == 0
        || cpu >= MAX_CPUS
        || !STARTED.load(Ordering::Acquire)
        || crate::smp::preempt_count() != 0
    {
        return;
    }
    schedule(cpu);
}

extern "C" fn ap_task_entry() -> ! {
    interrupts::enable();
    let cpu = crate::smp::current_index();
    let index = CPU_CURRENT[cpu].load(Ordering::Acquire);
    let entry = {
        let tasks = TASKS.lock();
        tasks.get(index).and_then(|task| task.entry)
    };
    let (user, user_entry, user_stack) = {
        let tasks = TASKS.lock();
        match tasks.get(index) {
            Some(task) if task.user => (true, task.user_entry, task.user_stack),
            _ => (false, 0, 0),
        }
    };
    if user {
        let argument = {
            let tasks = TASKS.lock();
            tasks.get(index).map(|task| task.user_arg).unwrap_or(0)
        };
        crate::user::start_with_arg(user_entry, user_stack, argument);
    }
    if let Some(entry) = entry {
        entry();
    }
    exit_current(cpu, index)
}

fn exit_current(cpu: usize, index: usize) -> ! {
    interrupts::disable();
    let (old_rsp, old_fx) = {
        let mut tasks = TASKS.lock();
        if let Some(task) = tasks.get_mut(index) {
            task.state = State::Dead;
            EXIT_PENDING[cpu].store(index, Ordering::Release);
            (
                ptr::addr_of_mut!(task.saved_rsp),
                ptr::addr_of_mut!(task.fx.bytes) as *mut u8,
            )
        } else {
            cpu::halt_forever();
        }
    };
    CPU_CURRENT[cpu].store(usize::MAX, Ordering::Release);
    let idle_rsp = unsafe { ptr::addr_of_mut!((*IDLE_RSP.get())[cpu]) };
    gdt::set_rsp0(cpu, gdt::privilege_stack_top(cpu));
    crate::arch::cpu::write_cr3(KERNEL_CR3.load(Ordering::Acquire));
    crate::process::note_cpu_root(cpu, KERNEL_CR3.load(Ordering::Acquire));
    let idle_fx = unsafe { ptr::addr_of_mut!((*IDLE_FX.get())[cpu].bytes) as *mut u8 };
    unsafe {
        task_switch(old_rsp, *idle_rsp, old_fx, idle_fx);
    }
    loop {
        interrupts::halt();
    }
}

fn reap_pending(cpu: usize) {
    let index = EXIT_PENDING[cpu].swap(usize::MAX, Ordering::AcqRel);
    if index >= MAX_AP_TASKS {
        return;
    }
    let (cr3, base, pages, stack_slot, owns_stack) = {
        let tasks = TASKS.lock();
        let Some(task) = tasks.get(index) else {
            return;
        };
        if task.state != State::Dead {
            return;
        }
        (
            task.cr3,
            task.stack_base,
            task.stack_pages,
            task.stack_slot,
            task.owns_stack,
        )
    };
    if owns_stack {
        let mut page = 0u64;
        while page < pages {
            let address = base + page * crate::memory::paging::PAGE_SIZE;
            if let Some(frame) = crate::memory::paging::unmap_page_in(cr3, address) {
                crate::memory::frames::free_frame(frame);
            }
            page += 1;
        }
        crate::user::free_thread_stack_slot(stack_slot as usize);
    }
    crate::process::detach_thread(cr3);
    let mut tasks = TASKS.lock();
    if let Some(task) = tasks.get_mut(index) {
        if task.state == State::Dead {
            task.id = 0;
            task.saved_rsp = 0;
            task.cr3 = 0;
            task.cpu = 0;
            task.entry = None;
            task.user = false;
            task.user_entry = 0;
            task.user_stack = 0;
            task.user_arg = 0;
            task.stack_base = 0;
            task.stack_pages = 0;
            task.stack_slot = 0xFF;
            task.owns_stack = false;
            task.exit_status = 0;
            task.wake_pending = false;
            task.switches = 0;
            task.work = 0;
            task.name = [0; NAME_SIZE];
            task.name_len = 0;
            task.state = State::Unused;
        }
    }
}

pub fn exit_test_main() {}

pub fn on_timer() {
    let cpu = crate::smp::current_index();
    if cpu == 0 || cpu >= MAX_CPUS {
        return;
    }
    CPU_TICKS[cpu].fetch_add(1, Ordering::Relaxed);
    crate::smp::note_heartbeat(cpu);
    let current = CPU_CURRENT[cpu].load(Ordering::Acquire);
    if current < MAX_AP_TASKS {
        let mut tasks = TASKS.lock();
        tasks[current].runtime_ticks = tasks[current].runtime_ticks.wrapping_add(1);
    }
    if !STARTED.load(Ordering::Acquire) || crate::smp::preempt_count() != 0 {
        return;
    }
    schedule(cpu);
}

fn schedule(cpu: usize) {
    if CPU_CURRENT[cpu].load(Ordering::Acquire) == usize::MAX {
        reap_pending(cpu);
    }
    let mut tasks = TASKS.lock();
    let current = CPU_CURRENT[cpu].load(Ordering::Acquire);
    if current < MAX_AP_TASKS {
        let task = &mut tasks[current];
        if task.state == State::Running {
            task.state = State::Ready;
        }
    }
    let start = if current < MAX_AP_TASKS {
        (current + 1) % MAX_AP_TASKS
    } else {
        0
    };
    let mut next = None;
    for offset in 0..MAX_AP_TASKS {
        let index = (start + offset) % MAX_AP_TASKS;
        let task = &tasks[index];
        if index != current && task.state == State::Ready && task.cpu as usize == cpu {
            next = Some(index);
            break;
        }
    }
    let Some(next) = next else {
        if current < MAX_AP_TASKS {
            let task = &mut tasks[current];
            if task.state == State::Ready {
                task.state = State::Running;
            } else {
                CPU_CURRENT[cpu].store(usize::MAX, Ordering::Release);
                let old_rsp = ptr::addr_of_mut!(task.saved_rsp);
                let old_fx = ptr::addr_of_mut!(task.fx.bytes) as *mut u8;
                let idle_rsp = unsafe { ptr::addr_of_mut!((*IDLE_RSP.get())[cpu]) };
                let idle_fx = unsafe { ptr::addr_of_mut!((*IDLE_FX.get())[cpu].bytes) as *mut u8 };
                gdt::set_rsp0(cpu, gdt::privilege_stack_top(cpu));
                crate::arch::cpu::write_cr3(KERNEL_CR3.load(Ordering::Acquire));
                crate::process::note_cpu_root(cpu, KERNEL_CR3.load(Ordering::Acquire));
                drop(tasks);
                unsafe {
                    task_switch(old_rsp, *idle_rsp, old_fx, idle_fx);
                }
                return;
            }
        }
        return;
    };

    let next_rsp = tasks[next].saved_rsp;
    let next_fx = ptr::addr_of!(tasks[next].fx.bytes) as *const u8;
    let (old_rsp, old_fx) = if current < MAX_AP_TASKS {
        (
            ptr::addr_of_mut!(tasks[current].saved_rsp),
            ptr::addr_of_mut!(tasks[current].fx.bytes) as *mut u8,
        )
    } else {
        (
            unsafe { ptr::addr_of_mut!((*IDLE_RSP.get())[cpu]) },
            unsafe { ptr::addr_of_mut!((*IDLE_FX.get())[cpu].bytes) as *mut u8 },
        )
    };
    tasks[next].state = State::Running;
    tasks[next].switches = tasks[next].switches.wrapping_add(1);
    CPU_CURRENT[cpu].store(next, Ordering::Release);
    if tasks[next].user {
        gdt::set_rsp0(cpu, stack_top(next));
    } else {
        gdt::set_rsp0(cpu, gdt::privilege_stack_top(cpu));
    }
    crate::arch::cpu::write_cr3(tasks[next].cr3);
    crate::process::note_cpu_root(cpu, tasks[next].cr3);
    drop(tasks);
    compiler_fence(Ordering::SeqCst);
    unsafe {
        task_switch(old_rsp, next_rsp, old_fx, next_fx);
    }
}

pub fn start(cpu: usize) -> ! {
    KERNEL_CR3.store(crate::arch::cpu::read_cr3() & !0xFFF, Ordering::Release);
    crate::process::note_cpu_root(cpu, KERNEL_CR3.load(Ordering::Acquire));
    CPU_CURRENT[cpu].store(usize::MAX, Ordering::Release);
    CPU_TICKS[cpu].store(0, Ordering::Relaxed);
    unsafe {
        (*IDLE_RSP.get())[cpu] = 0;
    }
    gdt::set_rsp0(cpu, gdt::privilege_stack_top(cpu));
    apic::start_periodic_timer();
    STARTED.store(true, Ordering::SeqCst);
    interrupts::enable();
    loop {
        reap_pending(cpu);
        interrupts::halt();
    }
}

pub fn worker_main() {
    loop {
        add_work(1);
        for _ in 0..4096 {
            core::hint::spin_loop();
        }
    }
}

pub fn add_work(amount: u64) {
    let enabled = interrupts::disable();
    let cpu = crate::smp::current_index();
    let index = CPU_CURRENT[cpu].load(Ordering::Acquire);
    if index < MAX_AP_TASKS {
        let mut tasks = TASKS.lock();
        tasks[index].work = tasks[index].work.saturating_add(amount);
    }
    if enabled {
        interrupts::enable();
    }
}

#[derive(Clone, Copy)]
pub struct Stats {
    pub tasks: usize,
    pub ticks: u64,
    pub switches: u64,
}

pub fn stats() -> Stats {
    let mut ticks = 0u64;
    for counter in CPU_TICKS.iter().skip(1) {
        ticks = ticks.saturating_add(counter.load(Ordering::Relaxed));
    }
    let tasks = TASKS.lock();
    let mut count = 0usize;
    let mut switches = 0u64;
    for task in tasks.iter() {
        if task.state == State::Unused || task.state == State::Dead {
            continue;
        }
        count += 1;
        switches = switches.saturating_add(task.switches);
    }
    Stats {
        tasks: count,
        ticks,
        switches,
    }
}

pub fn cpu_ticks(cpu: usize) -> u64 {
    if cpu < MAX_CPUS {
        CPU_TICKS[cpu].load(Ordering::Relaxed)
    } else {
        0
    }
}

#[derive(Clone, Copy)]
pub struct ApTaskInfo {
    pub id: u64,
    pub cpu: u8,
    pub state: &'static str,
    pub name: [u8; NAME_SIZE],
    pub name_len: usize,
    pub work: u64,
    pub switches: u64,
    pub runtime_ticks: u64,
    pub user: bool,
    pub exit_status: u64,
}

pub fn for_each_task(mut visit: impl FnMut(&ApTaskInfo)) {
    let enabled = interrupts::disable();
    let tasks = TASKS.lock();
    for task in tasks.iter() {
        if task.state == State::Unused {
            continue;
        }
        visit(&ApTaskInfo {
            id: task.id,
            cpu: task.cpu,
            state: task.state.label(),
            name: task.name,
            name_len: task.name_len,
            work: task.work,
            switches: task.switches,
            runtime_ticks: task.runtime_ticks,
            user: task.user,
            exit_status: task.exit_status,
        });
    }
    drop(tasks);
    if enabled {
        interrupts::enable();
    }
}
