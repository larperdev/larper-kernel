//! ELF loader for per-process user address spaces.
//!
//! User images are linked at `user::USER_CODE` in the higher-half window.  Each
//! process gets its own PML4 containing only the kernel identity-map entry, so
//! every process can use the same virtual addresses without sharing pages.

use alloc::vec::Vec;
use core::ptr;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::acpi::MAX_CPUS;
use crate::memory::{frames, paging};
use crate::sync::{IrqSpinLock, SyncUnsafeCell};
use crate::user;

const USER_BASE: u64 = user::USER_CODE;
const USER_LIMIT: u64 = USER_BASE + user::USER_SIZE;
const STACK_BASE: u64 = USER_BASE + 0x0020_0000;
const STACK_PAGES: usize = 1024;
const MAX_PROCESSES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProcState {
    Free,
    Live,
    Dead,
}

struct Process {
    state: ProcState,
    root: u64,
    mappings: Vec<(u64, u64)>,
    owner_refs: u16,
    threads: u16,
    pending: bool,
}

impl Process {
    const fn new() -> Self {
        Self {
            state: ProcState::Free,
            root: 0,
            mappings: Vec::new(),
            owner_refs: 0,
            threads: 0,
            pending: false,
        }
    }
}

static PROCESSES: SyncUnsafeCell<[Process; MAX_PROCESSES]> =
    SyncUnsafeCell::new([const { Process::new() }; MAX_PROCESSES]);
static PROCESS_LOCK: IrqSpinLock<()> = IrqSpinLock::new(());
/// Last CR3 published by each CPU.  A process root is freed only when no
/// online CPU has it loaded.
static CPU_ROOT: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

pub fn note_cpu_root(cpu: usize, root: u64) {
    if cpu < MAX_CPUS {
        CPU_ROOT[cpu].store(root, Ordering::Release);
    }
}

fn cpu_on_root(root: u64) -> bool {
    (0..MAX_CPUS)
        .any(|cpu| crate::smp::is_online(cpu) && CPU_ROOT[cpu].load(Ordering::Acquire) == root)
}

fn register(root: u64, mappings: Vec<(u64, u64)>) -> Result<usize, Vec<(u64, u64)>> {
    let _guard = PROCESS_LOCK.lock();
    let table = unsafe { &mut *PROCESSES.get() };
    for (index, process) in table.iter_mut().enumerate() {
        if process.state == ProcState::Free {
            process.state = ProcState::Live;
            process.root = root;
            process.mappings = mappings;
            process.owner_refs = 1;
            process.threads = 0;
            process.pending = false;
            return Ok(index);
        }
    }
    Err(mappings)
}

/// Attach a user thread to the process owning `root`.
pub fn attach_thread(root: u64) -> Option<usize> {
    let _guard = PROCESS_LOCK.lock();
    let table = unsafe { &mut *PROCESSES.get() };
    for (index, process) in table.iter_mut().enumerate() {
        if process.state == ProcState::Live && process.root == root {
            process.threads = process.threads.saturating_add(1);
            return Some(index);
        }
    }
    None
}

/// Detach a user thread after it has switched off the process root.
pub fn detach_thread(root: u64) {
    let _guard = PROCESS_LOCK.lock();
    let table = unsafe { &mut *PROCESSES.get() };
    for process in table.iter_mut() {
        if process.state != ProcState::Free && process.root == root {
            process.threads = process.threads.saturating_sub(1);
            if process.threads == 0 && process.state == ProcState::Dead {
                process.pending = true;
            }
            return;
        }
    }
}

pub struct Image {
    process: usize,
    pub root: u64,
    pub entry: u64,
    pub stack_top: u64,
}

fn abort_load(root: u64, mappings: &[(u64, u64)]) {
    for &(_virt, frame) in mappings {
        frames::free_frame(frame);
    }
    paging::destroy_address_space(root);
}

/// Free process roots that have no owner, no threads, and no CPU on them.
/// Called from the BSP shell/idle path; finalization never runs on an AP.
pub fn reap() {
    if crate::smp::current_index() != 0 {
        return;
    }
    loop {
        let taken = {
            let _guard = PROCESS_LOCK.lock();
            let table = unsafe { &mut *PROCESSES.get() };
            let mut found = None;
            for process in table.iter_mut() {
                if process.pending
                    && process.state == ProcState::Dead
                    && process.owner_refs == 0
                    && process.threads == 0
                    && !cpu_on_root(process.root)
                {
                    let mappings = core::mem::take(&mut process.mappings);
                    let root = process.root;
                    process.root = 0;
                    process.pending = false;
                    process.state = ProcState::Free;
                    found = Some((root, mappings));
                    break;
                }
            }
            found
        };
        let Some((root, mappings)) = taken else {
            break;
        };
        for &(_virt, frame) in mappings.iter() {
            frames::free_frame(frame);
        }
        paging::free_user_range(root, user::USER_HEAP, user::USER_HEAP_SIZE);
        paging::free_user_range(
            root,
            user::USER_THREAD_STACKS,
            user::USER_THREAD_STACK_SIZE * user::USER_THREAD_STACK_SLOTS as u64,
        );
        paging::destroy_address_space(root);
    }
}

pub fn release(image: &Image) {
    let _guard = PROCESS_LOCK.lock();
    let table = unsafe { &mut *PROCESSES.get() };
    if let Some(process) = table.get_mut(image.process) {
        if process.state != ProcState::Free && process.owner_refs > 0 {
            process.owner_refs -= 1;
        }
        if process.owner_refs == 0 {
            process.state = ProcState::Dead;
            if process.threads == 0 {
                process.pending = true;
            }
        }
    }
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let slice = bytes.get(offset..offset + 8)?;
    let mut value = [0u8; 8];
    value.copy_from_slice(slice);
    Some(u64::from_le_bytes(value))
}

/// Load an ELF64 image into a fresh address space.  Returns `None` if the image
/// is malformed, out of range, or memory runs out.
pub fn load(image: &[u8]) -> Option<Image> {
    if image.len() < 64 || image.get(0..4)? != b"\x7FELF" || image[4] != 2 {
        return None;
    }
    let entry = read_u64(image, 24)?;
    let phoff = read_u64(image, 32)? as usize;
    let phentsize = read_u16(image, 54)? as usize;
    let phnum = read_u16(image, 56)? as usize;
    let root = paging::create_address_space()?;
    let stack_top = STACK_BASE + (STACK_PAGES * paging::PAGE_SIZE as usize) as u64;
    let mut mappings: Vec<(u64, u64)> = Vec::new();

    for index in 0..phnum {
        let offset = phoff.checked_add(index.checked_mul(phentsize)?)?;
        if read_u32(image, offset)? != 1 {
            continue;
        }
        let file_offset = read_u64(image, offset + 8)? as usize;
        let vaddr = read_u64(image, offset + 16)?;
        let file_size = read_u64(image, offset + 32)? as usize;
        let memory_size = read_u64(image, offset + 40)? as usize;
        if memory_size == 0 {
            continue;
        }
        if vaddr < USER_BASE
            || vaddr
                .checked_add(memory_size as u64)
                .is_none_or(|end| end > USER_LIMIT)
        {
            abort_load(root, &mappings);
            return None;
        }
        let pages = memory_size.div_ceil(paging::PAGE_SIZE as usize);
        for page in 0..pages {
            let page_vaddr = (vaddr & !(paging::PAGE_SIZE - 1)) + page as u64 * paging::PAGE_SIZE;
            let frame = match frames::alloc_frame() {
                Some(frame) => frame,
                None => {
                    abort_load(root, &mappings);
                    return None;
                }
            };
            unsafe {
                ptr::write_bytes(frame as *mut u8, 0, paging::PAGE_SIZE as usize);
            }
            let copy_start = vaddr.max(page_vaddr);
            let copy_end = (vaddr + file_size as u64)
                .min(page_vaddr + paging::PAGE_SIZE)
                .min(vaddr + memory_size as u64);
            if copy_end > copy_start {
                let source = file_offset + (copy_start - vaddr) as usize;
                let destination = frame + (copy_start - page_vaddr);
                let length = (copy_end - copy_start) as usize;
                if source + length > image.len() {
                    abort_load(root, &mappings);
                    frames::free_frame(frame);
                    return None;
                }
                unsafe {
                    ptr::copy_nonoverlapping(
                        image.as_ptr().add(source),
                        destination as *mut u8,
                        length,
                    );
                }
            }
            if paging::map_user_page_in(root, page_vaddr, frame, true).is_err() {
                abort_load(root, &mappings);
                frames::free_frame(frame);
                return None;
            }
            mappings.push((page_vaddr, frame));
        }
    }

    for page in 0..STACK_PAGES {
        let frame = match frames::alloc_frame() {
            Some(frame) => frame,
            None => {
                abort_load(root, &mappings);
                return None;
            }
        };
        unsafe {
            ptr::write_bytes(frame as *mut u8, 0, paging::PAGE_SIZE as usize);
        }
        let virt = STACK_BASE + page as u64 * paging::PAGE_SIZE;
        if paging::map_user_page_in(root, virt, frame, true).is_err() {
            abort_load(root, &mappings);
            frames::free_frame(frame);
            return None;
        }
        mappings.push((virt, frame));
    }
    let process = match register(root, mappings) {
        Ok(process) => process,
        Err(mappings) => {
            abort_load(root, &mappings);
            return None;
        }
    };
    Some(Image {
        process,
        root,
        entry,
        stack_top,
    })
}

/// Release the loader's reference.  The shell reaper frees the address space
/// once no thread and no CPU remains.
pub fn destroy(image: &Image) {
    release(image);
}
