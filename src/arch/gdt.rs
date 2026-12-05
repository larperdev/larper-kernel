use core::arch::asm;
use core::mem::{offset_of, size_of, MaybeUninit};
use core::ptr;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::sync::SyncUnsafeCell;

const _: () = assert!(size_of::<TaskStateSegment>() == 104);
const _: () = assert!(offset_of!(TaskStateSegment, rsp0) == 4);
const _: () = assert!(offset_of!(TaskStateSegment, ist) == 36);
const _: () = assert!(offset_of!(TaskStateSegment, iomap_base) == 102);

#[repr(C, packed)]
struct DescriptorTablePointer {
    limit: u16,
    base: u64,
}

#[repr(C, packed)]
struct TaskStateSegment {
    reserved0: u32,
    rsp0: u64,
    rsp1: u64,
    rsp2: u64,
    reserved1: u64,
    ist: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    iomap_base: u16,
}

impl TaskStateSegment {
    const fn new() -> Self {
        Self {
            reserved0: 0,
            rsp0: 0,
            rsp1: 0,
            rsp2: 0,
            reserved1: 0,
            ist: [0; 7],
            reserved2: 0,
            reserved3: 0,
            iomap_base: size_of::<Self>() as u16,
        }
    }
}

const GDT_LEN: usize = 7;

pub const USER_DATA_SELECTOR: u16 = 0x1B;
pub const USER_CODE_SELECTOR: u16 = 0x23;
pub const TSS_SELECTOR: u16 = 0x28;

static TSS: SyncUnsafeCell<TaskStateSegment> = SyncUnsafeCell::new(TaskStateSegment::new());
static GDT: SyncUnsafeCell<[u64; GDT_LEN]> = SyncUnsafeCell::new([0; GDT_LEN]);
static PRIVILEGE_TOP: AtomicU64 = AtomicU64::new(0);

#[repr(align(16))]
struct Stack {
    bytes: [u8; 8192],
}

#[repr(align(16))]
struct DoubleFaultStack {
    bytes: [u8; 16384],
}

static PRIVILEGE_STACK: SyncUnsafeCell<Stack> = SyncUnsafeCell::new(Stack { bytes: [0; 8192] });
static DOUBLE_FAULT_STACK: SyncUnsafeCell<DoubleFaultStack> =
    SyncUnsafeCell::new(DoubleFaultStack { bytes: [0; 16384] });

fn make_tss_descriptor(base: u64, limit: u16) -> (u64, u64) {
    let limit = limit as u64;
    let low = (limit & 0xFFFF)
        | ((base & 0x00FF_FFFF) << 16)
        | (0x89u64 << 40) // present, DPL 0, 64-bit available TSS
        | (((limit >> 16) & 0xF) << 48)
        | (((base >> 24) & 0xFF) << 56);
    let high = base >> 32;
    (low, high)
}

/// Point the TSS at the kernel stack used for the next ring-3 entry.
/// Callers must ensure interrupts are disabled.
pub fn set_rsp0(value: u64) {
    unsafe {
        (*TSS.get()).rsp0 = value;
    }
}

/// The static kernel stack used before a user task owns its own TSS stack.
pub fn privilege_stack_top() -> u64 {
    PRIVILEGE_TOP.load(Ordering::Acquire)
}

pub fn init() {
    unsafe {
        asm!("cli", options(nomem, nostack, preserves_flags));

        let tss = TSS.get();
        let privilege = PRIVILEGE_STACK.get();
        let double_fault = DOUBLE_FAULT_STACK.get();
        let privilege_top = core::ptr::addr_of!((*privilege).bytes)
            .cast::<u8>()
            .add(8192) as u64;
        let double_fault_top = core::ptr::addr_of!((*double_fault).bytes)
            .cast::<u8>()
            .add(16384) as u64;

        (*tss).rsp0 = privilege_top;
        PRIVILEGE_TOP.store(privilege_top, Ordering::Release);
        (*tss).ist[0] = double_fault_top; // IST1
        (*tss).iomap_base = size_of::<TaskStateSegment>() as u16;

        let tss_base = tss as u64;
        let tss_limit = (size_of::<TaskStateSegment>() - 1) as u16;
        let (tss_low, tss_high) = make_tss_descriptor(tss_base, tss_limit);

        let gdt = GDT.get();
        (*gdt)[0] = 0;
        (*gdt)[1] = 0x00AF_9A00_0000_FFFF; // ring-0 64-bit code
        (*gdt)[2] = 0x00CF_9200_0000_FFFF; // ring-0 data
        (*gdt)[3] = 0x00CF_F200_0000_FFFF; // ring-3 data
        (*gdt)[4] = 0x00AF_FA00_0000_FFFF; // ring-3 64-bit code
        (*gdt)[5] = tss_low;
        (*gdt)[6] = tss_high;

        let pointer = DescriptorTablePointer {
            limit: (GDT_LEN * size_of::<u64>() - 1) as u16,
            base: gdt as u64,
        };
        asm!(
            "lgdt [{}]",
            in(reg) &pointer,
            options(readonly, nostack, preserves_flags)
        );

        // Reload the data segment registers from the new GDT.  CS is already
        // selector 0x08 from the boot trampoline and stays valid.
        asm!(
            "mov ax, 0x10",
            "mov ds, ax",
            "mov es, ax",
            "mov ss, ax",
            "mov fs, ax",
            "mov gs, ax",
            out("ax") _,
            options(nostack, preserves_flags)
        );

        asm!(
            "ltr ax",
            in("ax") TSS_SELECTOR,
            options(nostack, preserves_flags)
        );
    }
}

pub fn self_test() -> bool {
    let tr: u16;
    let mut pointer = MaybeUninit::<DescriptorTablePointer>::uninit();
    unsafe {
        asm!(
            "str {tr:x}",
            tr = out(reg) tr,
            options(nomem, nostack, preserves_flags)
        );
        asm!(
            "sgdt [{}]",
            in(reg) pointer.as_mut_ptr(),
            options(nostack, preserves_flags)
        );
    }

    let pointer = unsafe { pointer.assume_init() };
    let gdt_base = pointer.base;
    let gdt_limit = pointer.limit;
    if tr != TSS_SELECTOR || gdt_base == 0 || gdt_limit != (GDT_LEN * 8 - 1) as u16 {
        return false;
    }

    unsafe {
        let code = ptr::read_unaligned((gdt_base + 8) as *const u64);
        let data = ptr::read_unaligned((gdt_base + 16) as *const u64);
        let user_data = ptr::read_unaligned((gdt_base + 24) as *const u64);
        let user_code = ptr::read_unaligned((gdt_base + 32) as *const u64);
        // Loading a segment makes the CPU set the accessed bit in its
        // descriptor, so mask bit 40 before comparing.
        let accessed = 1u64 << 40;
        if code & !accessed != 0x00AF_9A00_0000_FFFF
            || data & !accessed != 0x00CF_9200_0000_FFFF
            || user_data & !accessed != 0x00CF_F200_0000_FFFF
            || user_code & !accessed != 0x00AF_FA00_0000_FFFF
        {
            return false;
        }

        let descriptor_low = ptr::read_unaligned((gdt_base + 40) as *const u64);
        let descriptor_high = ptr::read_unaligned((gdt_base + 48) as *const u64);
        let tss_type = (descriptor_low >> 40) & 0xFF;
        if (tss_type != 0x89 && tss_type != 0x8B)
            || descriptor_low & 0xFFFF != (size_of::<TaskStateSegment>() - 1) as u64
        {
            return false;
        }

        let base = ((descriptor_low >> 16) & 0x00FF_FFFF)
            | (((descriptor_low >> 56) & 0xFF) << 24)
            | (descriptor_high << 32);
        if base == 0 {
            return false;
        }
        let rsp0 = ptr::read_unaligned((base + 4) as *const u64);
        let ist1 = ptr::read_unaligned((base + 36) as *const u64);
        let iomap = ptr::read_unaligned((base + 102) as *const u16);
        rsp0 != 0 && rsp0.is_multiple_of(16) && ist1 != 0 && ist1.is_multiple_of(16) && iomap >= 104
    }
}
