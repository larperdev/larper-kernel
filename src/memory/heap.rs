use core::alloc::{GlobalAlloc, Layout};
use core::ptr;

use crate::sync::{SpinLock, SyncUnsafeCell};

const HEAP_SIZE: usize = 1024 * 1024;
const HEADER_SIZE: usize = 16;
const MIN_FREE: usize = 16;

#[repr(align(4096))]
struct HeapStorage {
    bytes: [u8; HEAP_SIZE],
}

static HEAP: SyncUnsafeCell<HeapStorage> = SyncUnsafeCell::new(HeapStorage {
    bytes: [0; HEAP_SIZE],
});
static ALLOCATOR: SpinLock<Allocator> = SpinLock::new(Allocator::new());

#[repr(C)]
struct FreeRegion {
    size: usize,
    next: usize,
}

#[repr(C)]
struct AllocHeader {
    start: usize,
    size: usize,
}

struct Allocator {
    head: usize,
    initialized: bool,
    heap_start: usize,
    allocated: usize,
    allocations: usize,
    deallocations: usize,
    peak: usize,
}

impl Allocator {
    const fn new() -> Self {
        Self {
            head: 0,
            initialized: false,
            heap_start: 0,
            allocated: 0,
            allocations: 0,
            deallocations: 0,
            peak: 0,
        }
    }

    fn init(&mut self) {
        if self.initialized {
            return;
        }
        let storage = HEAP.get();
        let start = unsafe { core::ptr::addr_of!((*storage).bytes) as usize };
        let size = HEAP_SIZE & !(MIN_FREE - 1);
        self.heap_start = start;
        self.head = start;
        self.allocated = 0;
        self.allocations = 0;
        self.deallocations = 0;
        self.peak = 0;
        self.initialized = true;
        unsafe {
            write_region(start, size, 0);
        }
    }

    unsafe fn allocate(&mut self, layout: Layout) -> *mut u8 {
        if !self.initialized {
            return ptr::null_mut();
        }
        if layout.size() > HEAP_SIZE {
            return ptr::null_mut();
        }

        let align = layout.align().max(MIN_FREE);
        let size = match align_up(layout.size().max(1), MIN_FREE) {
            Some(size) => size,
            None => return ptr::null_mut(),
        };

        let mut previous = 0usize;
        let mut current = self.head;
        while current != 0 {
            let region = current as *mut FreeRegion;
            let region_size = (*region).size;
            let region_end = match current.checked_add(region_size) {
                Some(end) => end,
                None => return ptr::null_mut(),
            };

            let user = match align_up(current + HEADER_SIZE, align) {
                Some(user) => user,
                None => return ptr::null_mut(),
            };
            let mut block_start = user - HEADER_SIZE;
            let mut block_end = match user.checked_add(size) {
                Some(end) => end,
                None => return ptr::null_mut(),
            };

            if block_end <= region_end {
                if block_start - current < MIN_FREE {
                    block_start = current;
                }
                if region_end - block_end < MIN_FREE {
                    block_end = region_end;
                }

                let next = (*region).next;
                if previous == 0 {
                    self.head = next;
                } else {
                    let prev = previous as *mut FreeRegion;
                    (*prev).next = next;
                }

                let front_size = block_start - current;
                if front_size >= MIN_FREE {
                    self.insert_free(current, front_size);
                }
                let back_size = region_end - block_end;
                if back_size >= MIN_FREE {
                    self.insert_free(block_end, back_size);
                }

                let header = (user - HEADER_SIZE) as *mut AllocHeader;
                (*header).start = block_start;
                (*header).size = block_end - block_start;

                let block_size = block_end - block_start;
                self.allocated += block_size;
                self.allocations += 1;
                self.peak = self.peak.max(self.allocated);
                return user as *mut u8;
            }

            previous = current;
            current = (*region).next;
        }

        ptr::null_mut()
    }

    unsafe fn deallocate(&mut self, pointer: *mut u8) {
        if pointer.is_null() {
            return;
        }
        let header = pointer.sub(HEADER_SIZE) as *const AllocHeader;
        let start = (*header).start;
        let size = (*header).size;
        if start < self.heap_start
            || start >= self.heap_start + HEAP_SIZE
            || !(MIN_FREE..=HEAP_SIZE).contains(&size)
            || start
                .checked_add(size)
                .is_none_or(|end| end > self.heap_start + HEAP_SIZE)
        {
            return;
        }

        let block_end = start + size;
        self.insert_free(start, size);
        self.allocated = self.allocated.saturating_sub(size);
        self.deallocations += 1;

        // Poison the freed payload to make accidental use-after-free visible.
        // This happens after the free-list node is written at `start`, and the
        // payload begins at `pointer`, so it cannot clobber list metadata.
        if block_end > pointer as usize {
            ptr::write_bytes(pointer, 0xDD, block_end - pointer as usize);
        }
    }

    unsafe fn insert_free(&mut self, start: usize, size: usize) {
        if size < MIN_FREE {
            return;
        }
        let end = match start.checked_add(size) {
            Some(end) => end,
            None => return,
        };
        if start < self.heap_start || end > self.heap_start + HEAP_SIZE {
            return;
        }

        let mut previous = 0usize;
        let mut current = self.head;
        while current != 0 && current < start {
            previous = current;
            current = (*(current as *mut FreeRegion)).next;
        }

        // Reject overlaps rather than corrupting the list.
        if current != 0 && end > current {
            return;
        }
        if previous != 0 {
            let prev = previous as *mut FreeRegion;
            if previous + (*prev).size > start {
                return;
            }
        }

        write_region(start, size, current);
        if previous == 0 {
            self.head = start;
        } else {
            (*(previous as *mut FreeRegion)).next = start;
        }

        // Coalesce with the following region.
        let node = start as *mut FreeRegion;
        if current != 0 && end == current {
            let next = current as *mut FreeRegion;
            (*node).size += (*next).size;
            (*node).next = (*next).next;
        }

        // Coalesce with the preceding region.
        if previous != 0 {
            let prev = previous as *mut FreeRegion;
            if previous + (*prev).size == start {
                (*prev).size += (*node).size;
                (*prev).next = (*node).next;
            }
        }
    }
}

unsafe fn write_region(start: usize, size: usize, next: usize) {
    let region = start as *mut FreeRegion;
    (*region).size = size;
    (*region).next = next;
}

fn align_up(value: usize, align: usize) -> Option<usize> {
    let mask = align - 1;
    value.checked_add(mask).map(|value| value & !mask)
}

#[derive(Clone, Copy)]
pub struct HeapStats {
    pub heap_size: usize,
    pub allocated: usize,
    pub free: usize,
    pub allocations: usize,
    pub deallocations: usize,
    pub peak: usize,
    pub free_blocks: usize,
    pub largest_free: usize,
}

pub fn init() {
    ALLOCATOR.lock().init();
}

pub fn stats() -> HeapStats {
    let allocator = ALLOCATOR.lock();
    let mut free_blocks = 0;
    let mut largest_free = 0;
    let mut cursor = allocator.head;
    let max_blocks = HEAP_SIZE / MIN_FREE + 1;
    while cursor != 0 && free_blocks < max_blocks {
        let region = unsafe { &*(cursor as *const FreeRegion) };
        free_blocks += 1;
        largest_free = largest_free.max(region.size);
        cursor = region.next;
    }
    HeapStats {
        heap_size: HEAP_SIZE,
        allocated: allocator.allocated,
        free: HEAP_SIZE.saturating_sub(allocator.allocated),
        allocations: allocator.allocations,
        deallocations: allocator.deallocations,
        peak: allocator.peak,
        free_blocks,
        largest_free,
    }
}

/// Verify the free list is sorted, in bounds, non-overlapping, and exactly
/// accounts for all heap bytes not currently allocated.
pub fn check() -> bool {
    let allocator = ALLOCATOR.lock();
    if !allocator.initialized {
        return false;
    }
    let mut cursor = allocator.head;
    let mut previous_end = 0usize;
    let mut free_sum = 0usize;
    let mut count = 0usize;
    while cursor != 0 {
        if cursor < allocator.heap_start || !cursor.is_multiple_of(MIN_FREE) {
            return false;
        }
        let region = unsafe { &*(cursor as *const FreeRegion) };
        let end = match cursor.checked_add(region.size) {
            Some(end) => end,
            None => return false,
        };
        if region.size < MIN_FREE || end > allocator.heap_start + HEAP_SIZE {
            return false;
        }
        if previous_end != 0 && cursor < previous_end {
            return false;
        }
        previous_end = end;
        free_sum += region.size;
        count += 1;
        if count > HEAP_SIZE / MIN_FREE + 1 {
            return false;
        }
        cursor = region.next;
    }
    free_sum + allocator.allocated == HEAP_SIZE
}

struct KernelAllocator;

unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATOR.lock().allocate(layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, _layout: Layout) {
        ALLOCATOR.lock().deallocate(pointer);
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_layout = match Layout::from_size_align(new_size, layout.align()) {
            Ok(layout) => layout,
            Err(_) => return ptr::null_mut(),
        };
        let new_pointer = self.alloc(new_layout);
        if !new_pointer.is_null() {
            let copy_size = layout.size().min(new_size);
            ptr::copy_nonoverlapping(pointer, new_pointer, copy_size);
            self.dealloc(pointer, layout);
        }
        new_pointer
    }
}

#[global_allocator]
static GLOBAL_ALLOCATOR: KernelAllocator = KernelAllocator;
