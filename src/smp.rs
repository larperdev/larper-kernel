//! Application-processor startup and online-CPU bookkeeping.
//!
//! The BSP copies a tiny real-mode/protected-mode/long-mode trampoline to
//! 0x8000 and sends INIT-SIPI-SIPI to every enabled CPU in the MADT.  APs
//! currently run a heartbeat loop; scheduler takeover comes next.

use core::arch::asm;
use core::ptr;
use core::sync::atomic::{compiler_fence, AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use crate::acpi::{self, MAX_CPUS};
use crate::arch::{apic, cpu, gdt, idt, interrupts, pit};
use crate::sync::SyncUnsafeCell;

const AP_STACK_SIZE: usize = 16 * 1024;
const TRAMPOLINE_BASE: u64 = 0x8000;
const MAILBOX_BASE: u64 = 0x9000;

#[repr(align(16))]
struct ApStacks {
    bytes: [[u8; AP_STACK_SIZE]; MAX_CPUS],
}

static AP_STACKS: SyncUnsafeCell<ApStacks> = SyncUnsafeCell::new(ApStacks {
    bytes: [[0; AP_STACK_SIZE]; MAX_CPUS],
});
static AP_ONLINE: [AtomicBool; MAX_CPUS] = [const { AtomicBool::new(false) }; MAX_CPUS];
static AP_HEARTBEAT: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
static AP_INDEX: SyncUnsafeCell<[u8; 256]> = SyncUnsafeCell::new([0xFF; 256]);
static ONLINE_COUNT: AtomicUsize = AtomicUsize::new(0);
static BSP_APIC_ID: AtomicU64 = AtomicU64::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
static INDEX_READY: AtomicBool = AtomicBool::new(false);
static PREEMPT_COUNT: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(0) }; MAX_CPUS];

/// Keeps the local scheduler from switching tasks while a short kernel
/// critical section is in progress.  Interrupts stay enabled, so timer
/// deadlines and device IRQs keep working; only task switching is deferred.
pub struct PreemptGuard {
    cpu: usize,
}

impl Drop for PreemptGuard {
    fn drop(&mut self) {
        self::PREEMPT_COUNT[self.cpu].fetch_sub(1, Ordering::Release);
    }
}

pub fn preempt_disable() -> PreemptGuard {
    let cpu = if INDEX_READY.load(Ordering::Acquire) {
        current_index()
    } else {
        0
    };
    PREEMPT_COUNT[cpu].fetch_add(1, Ordering::AcqRel);
    PreemptGuard { cpu }
}

pub fn preempt_count() -> u32 {
    let cpu = if INDEX_READY.load(Ordering::Acquire) {
        current_index()
    } else {
        0
    };
    PREEMPT_COUNT[cpu].load(Ordering::Acquire)
}

core::arch::global_asm!(include_str!("ap_trampoline.s"), options(att_syntax));

extern "C" {
    static ap_trampoline_start: u8;
    static ap_trampoline_end: u8;
}

fn busy_delay(microseconds: u64) {
    let iterations = microseconds.saturating_mul(100);
    for _ in 0..iterations {
        core::hint::spin_loop();
    }
}

fn delay_ms(milliseconds: u64) {
    if interrupts::are_enabled() {
        let ticks = (milliseconds / 10).max(1);
        for _ in 0..ticks {
            pit::wait_ticks(1);
        }
    } else {
        busy_delay(milliseconds * 1000);
    }
}

fn ap_index(apic_id: u8) -> Option<usize> {
    let table = unsafe { &*AP_INDEX.get() };
    let index = table[apic_id as usize];
    if index == 0xFF {
        None
    } else {
        Some(index as usize)
    }
}

fn ap_stack_top(index: usize) -> Option<u64> {
    if index >= MAX_CPUS {
        return None;
    }
    let stacks = AP_STACKS.get();
    let base = unsafe { core::ptr::addr_of_mut!((*stacks).bytes[index]) } as *mut u8;
    Some(unsafe { base.add(AP_STACK_SIZE) } as u64)
}

#[no_mangle]
pub extern "C" fn ap_entry() -> ! {
    apic::enable_local();
    let id = apic::id();
    let index = match ap_index(id) {
        Some(index) => index,
        None => cpu::halt_forever(),
    };
    let stack = match ap_stack_top(index) {
        Some(stack) => stack,
        None => cpu::halt_forever(),
    };
    unsafe {
        asm!(
            "mov rsp, {stack}",
            "call {entry}",
            stack = in(reg) stack,
            entry = in(reg) ap_main as *const () as usize,
            in("rdi") index,
            options(noreturn),
            clobber_abi("C"),
        );
    }
}

extern "C" fn ap_main(index: usize) -> ! {
    gdt::init_ap(index);
    idt::load();
    AP_ONLINE[index].store(true, Ordering::SeqCst);
    crate::ap_sched::start(index)
}

pub fn note_heartbeat(index: usize) {
    if index < MAX_CPUS {
        AP_HEARTBEAT[index].fetch_add(1, Ordering::Relaxed);
    }
}

pub fn current_index() -> usize {
    ap_index(apic::id()).unwrap_or(0)
}

pub fn init() {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(info) = acpi::info() else {
        return;
    };
    let Some(bsp) = apic::init() else {
        crate::println!("smp: local APIC unavailable");
        return;
    };
    crate::println!("smp: local APIC {} enabled", bsp);
    if apic::calibrate_timer() {
        crate::println!("smp: LAPIC timer calibrated");
    } else {
        crate::println!("smp: LAPIC timer calibration failed");
    }
    BSP_APIC_ID.store(bsp as u64, Ordering::SeqCst);

    {
        let table = unsafe { &mut *AP_INDEX.get() };
        for index in 0..info.cpu_count {
            let cpu = info.cpus[index];
            if cpu.enabled {
                table[cpu.apic_id as usize] = index as u8;
                AP_ONLINE[index].store(cpu.apic_id == bsp, Ordering::SeqCst);
                AP_HEARTBEAT[index].store(0, Ordering::SeqCst);
            }
        }
    }
    INDEX_READY.store(true, Ordering::Release);

    let start = ptr::addr_of!(ap_trampoline_start) as usize;
    let end = ptr::addr_of!(ap_trampoline_end) as usize;
    let size = end.saturating_sub(start);
    if size == 0 || size > 0x1000 {
        crate::println!("smp: invalid AP trampoline size {}", size);
        return;
    }
    unsafe {
        ptr::copy_nonoverlapping(start as *const u8, TRAMPOLINE_BASE as *mut u8, size);
        let mailbox = MAILBOX_BASE as *mut u64;
        mailbox.write_volatile(cpu::read_cr3() & !0xFFF);
        mailbox.add(1).write_volatile(0x6FF8);
        mailbox.add(2).write_volatile(ap_entry as *const () as u64);
    }
    compiler_fence(Ordering::SeqCst);

    let mut online = 1usize;
    for index in 0..info.cpu_count {
        let cpu = info.cpus[index];
        if !cpu.enabled || cpu.apic_id == bsp {
            continue;
        }
        crate::println!("smp: starting CPU {} APIC {}", index, cpu.apic_id);
        apic::send_init(cpu.apic_id);
        delay_ms(10);
        apic::send_sipi(cpu.apic_id, 0x08);
        busy_delay(200);
        apic::send_sipi(cpu.apic_id, 0x08);
        busy_delay(200);

        let mut up = false;
        for _ in 0..20 {
            if AP_ONLINE[index].load(Ordering::Acquire) {
                up = true;
                break;
            }
            delay_ms(10);
        }
        if up {
            online += 1;
            crate::println!(
                "cpu {}: APIC {} online, heartbeat {}",
                index,
                cpu.apic_id,
                AP_HEARTBEAT[index].load(Ordering::Relaxed)
            );
        } else {
            crate::println!("cpu {}: APIC {} failed to start", index, cpu.apic_id);
        }
    }
    ONLINE_COUNT.store(online, Ordering::SeqCst);
}

pub fn online_count() -> usize {
    ONLINE_COUNT.load(Ordering::Acquire)
}

pub fn bsp_apic_id() -> u8 {
    BSP_APIC_ID.load(Ordering::Acquire) as u8
}

pub fn is_online(index: usize) -> bool {
    index < MAX_CPUS && AP_ONLINE[index].load(Ordering::Acquire)
}

pub fn apic_id(index: usize) -> Option<u8> {
    let info = acpi::info()?;
    info.cpus
        .get(index)
        .filter(|cpu| cpu.enabled)
        .map(|cpu| cpu.apic_id)
}

pub fn heartbeat(index: usize) -> u64 {
    if index < MAX_CPUS {
        AP_HEARTBEAT[index].load(Ordering::Relaxed)
    } else {
        0
    }
}
