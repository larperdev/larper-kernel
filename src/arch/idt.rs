use core::arch::{asm, global_asm};
use core::mem::{offset_of, size_of, MaybeUninit};

use crate::arch::{interrupts, keyboard, pic, pit};
use crate::console;
use crate::sync::SyncUnsafeCell;

global_asm!(include_str!("interrupts.s"), options(att_syntax));

const _: () = assert!(size_of::<IdtEntry>() == 16);
const _: () = assert!(offset_of!(InterruptFrame, vector) == 120);
const _: () = assert!(offset_of!(InterruptFrame, error) == 128);
const _: () = assert!(offset_of!(InterruptFrame, rip) == 136);

#[derive(Clone, Copy)]
#[repr(C)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

impl IdtEntry {
    const fn missing() -> Self {
        Self {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            reserved: 0,
        }
    }
}

#[repr(C, packed)]
struct DescriptorTablePointer {
    limit: u16,
    base: u64,
}

static IDT: SyncUnsafeCell<[IdtEntry; 256]> = SyncUnsafeCell::new([IdtEntry::missing(); 256]);

extern "C" {
    fn isr_0();
    fn isr_1();
    fn isr_2();
    fn isr_3();
    fn isr_4();
    fn isr_5();
    fn isr_6();
    fn isr_7();
    fn isr_8();
    fn isr_9();
    fn isr_10();
    fn isr_11();
    fn isr_12();
    fn isr_13();
    fn isr_14();
    fn isr_15();
    fn isr_16();
    fn isr_17();
    fn isr_18();
    fn isr_19();
    fn isr_20();
    fn isr_21();
    fn isr_22();
    fn isr_23();
    fn isr_24();
    fn isr_25();
    fn isr_26();
    fn isr_27();
    fn isr_28();
    fn isr_29();
    fn isr_30();
    fn isr_31();

    fn irq_32();
    fn irq_33();
    fn irq_34();
    fn irq_35();
    fn irq_36();
    fn irq_37();
    fn irq_38();
    fn irq_39();
    fn irq_40();
    fn irq_41();
    fn irq_42();
    fn irq_43();
    fn irq_44();
    fn irq_45();
    fn irq_46();
    fn irq_47();
    fn irq_64();
    fn irq_65();

    fn isr_128();
}

const EXCEPTION_HANDLERS: [unsafe extern "C" fn(); 32] = [
    isr_0, isr_1, isr_2, isr_3, isr_4, isr_5, isr_6, isr_7, isr_8, isr_9, isr_10, isr_11, isr_12,
    isr_13, isr_14, isr_15, isr_16, isr_17, isr_18, isr_19, isr_20, isr_21, isr_22, isr_23, isr_24,
    isr_25, isr_26, isr_27, isr_28, isr_29, isr_30, isr_31,
];

const IRQ_HANDLERS: [unsafe extern "C" fn(); 16] = [
    irq_32, irq_33, irq_34, irq_35, irq_36, irq_37, irq_38, irq_39, irq_40, irq_41, irq_42, irq_43,
    irq_44, irq_45, irq_46, irq_47,
];

fn set_gate(idt: *mut [IdtEntry; 256], vector: usize, handler: u64, ist: u8, dpl: u8) {
    let entry = unsafe { &mut (*idt)[vector] };
    entry.offset_low = handler as u16;
    entry.selector = 0x08;
    entry.ist = ist & 0x7;
    // Present, interrupt gate, with the requested privilege level.
    entry.type_attr = 0x80 | ((dpl & 0x3) << 5) | 0x0E;
    entry.offset_mid = (handler >> 16) as u16;
    entry.offset_high = (handler >> 32) as u32;
    entry.reserved = 0;
}

pub fn init() {
    unsafe {
        asm!("cli", options(nomem, nostack, preserves_flags));
        let idt = IDT.get();

        for (vector, handler) in EXCEPTION_HANDLERS.iter().enumerate() {
            // Double fault gets its own IST stack so a bad kernel stack cannot
            // turn a fault into a triple fault.
            let ist = if vector == 8 { 1 } else { 0 };
            set_gate(idt, vector, *handler as usize as u64, ist, 0);
        }
        for (index, handler) in IRQ_HANDLERS.iter().enumerate() {
            set_gate(idt, 32 + index, *handler as usize as u64, 0, 0);
        }
        set_gate(
            idt,
            crate::arch::apic::timer_vector() as usize,
            irq_64 as *const () as usize as u64,
            0,
            0,
        );
        set_gate(
            idt,
            crate::arch::apic::RESCHEDULE_VECTOR as usize,
            irq_65 as *const () as usize as u64,
            0,
            0,
        );
        set_gate(idt, 0x80, isr_128 as *const () as usize as u64, 0, 3);
    }
    load();
}

/// Load the shared kernel IDT on the current CPU.
pub fn load() {
    let idt = IDT.get();
    let pointer = DescriptorTablePointer {
        limit: (256 * size_of::<IdtEntry>() - 1) as u16,
        base: idt as u64,
    };
    unsafe {
        asm!(
            "lidt [{}]",
            in(reg) &pointer,
            options(readonly, nostack, preserves_flags)
        );
    }
}

pub fn self_test() -> bool {
    let mut pointer = MaybeUninit::<DescriptorTablePointer>::uninit();
    unsafe {
        asm!(
            "sidt [{}]",
            in(reg) pointer.as_mut_ptr(),
            options(nostack, preserves_flags)
        );
        let pointer = pointer.assume_init();
        let syscall_gate = &(*IDT.get())[0x80];
        pointer.limit == (256 * size_of::<IdtEntry>() - 1) as u16
            && pointer.base != 0
            && syscall_gate.type_attr == 0xEE
            && syscall_gate.selector == 0x08
    }
}

#[repr(C)]
pub struct InterruptFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

const EXCEPTION_NAMES: [&str; 32] = [
    "divide error",
    "debug",
    "non-maskable interrupt",
    "breakpoint",
    "overflow",
    "bound range exceeded",
    "invalid opcode",
    "device not available",
    "double fault",
    "coprocessor segment overrun",
    "invalid TSS",
    "segment not present",
    "stack-segment fault",
    "general protection fault",
    "page fault",
    "reserved",
    "x87 floating-point exception",
    "alignment check",
    "machine check",
    "SIMD floating-point exception",
    "virtualization exception",
    "control protection exception",
    "reserved",
    "reserved",
    "reserved",
    "reserved",
    "reserved",
    "reserved",
    "hypervisor injection exception",
    "VMM communication exception",
    "security exception",
    "reserved",
];

#[no_mangle]
pub extern "C" fn interrupt_dispatch(frame: *mut InterruptFrame) {
    let vector = unsafe { (*frame).vector as usize };
    if vector == 0x80 {
        crate::syscall::dispatch(frame);
        return;
    }

    let frame = unsafe { &*frame };

    if vector < 32 {
        if vector == 3 {
            return;
        }

        let name = EXCEPTION_NAMES[vector];
        console::emergency_line("KERNEL EXCEPTION");
        console::emergency_print(format_args!(
            "\n*** {} (vector {}) ***\n  error={:#x} rip={:#x} cs={:#x} rflags={:#x}\n  rsp={:#x} ss={:#x}\n",
            name, vector, frame.error, frame.rip, frame.cs, frame.rflags, frame.rsp, frame.ss
        ));

        if vector == 14 {
            let cr2 = crate::arch::cpu::read_cr2();
            let error = frame.error;
            console::emergency_print(format_args!(
                "  cr2={:#x} [present={} write={} user={} reserved={} instruction={}]\n",
                cr2,
                error & 1 != 0,
                (error >> 1) & 1 != 0,
                (error >> 2) & 1 != 0,
                (error >> 3) & 1 != 0,
                (error >> 4) & 1 != 0
            ));
        }

        interrupts::halt_forever();
    }

    match vector {
        32 => {
            pit::on_interrupt();
            if crate::arch::ioapic::active() {
                crate::arch::apic::eoi();
            } else {
                pic::eoi(0);
            }
            let from_user = frame.cs & 3 == 3;
            if !from_user || crate::sched::current_is_user() {
                crate::sched::on_timer_tick(from_user);
            }
        }
        33 => {
            keyboard::on_interrupt();
            if crate::arch::ioapic::active() {
                crate::arch::apic::eoi();
            } else {
                pic::eoi(1);
            }
        }
        44 => {
            crate::arch::mouse::on_interrupt();
            if crate::arch::ioapic::active() {
                crate::arch::apic::eoi();
            } else {
                pic::eoi(12);
            }
        }
        39 => {
            // Spurious IRQ7: do not send an EOI.
        }
        47 => {
            // Spurious IRQ15: acknowledge the cascade on the master PIC only.
            pic::eoi(2);
        }
        64 => {
            crate::arch::apic::eoi();
            let cpu = crate::smp::current_index();
            if cpu == 0 {
                // The BSP uses its LAPIC timer rather than PIT IRQ0; the PIT
                // line stays masked when firmware routes ISA IRQs via IOAPIC.
                crate::arch::pit::on_interrupt();
                let from_user = frame.cs & 3 == 3;
                crate::sched::on_timer_tick(from_user);
            } else {
                crate::ap_sched::on_timer();
            }
        }
        65 => {
            crate::arch::apic::eoi();
            crate::ap_sched::on_reschedule();
        }
        _ => {
            console::emergency_print(format_args!("unexpected interrupt vector {}\n", vector));
            pic::eoi((vector - 32) as u8);
        }
    }
}
