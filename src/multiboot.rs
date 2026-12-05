use core::mem::size_of;
use core::ptr;

pub const MULTIBOOT2_BOOTLOADER_MAGIC: u32 = 0x36D7_6289;
const MAX_BOOT_INFO_SIZE: u32 = 4 * 1024 * 1024;

#[derive(Clone, Copy)]
#[repr(C)]
struct TagHeader {
    kind: u32,
    size: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct FramebufferInfo {
    pub address: u64,
    pub pitch: u32,
    pub width: u32,
    pub height: u32,
    pub bpp: u8,
    pub kind: u8,
    pub red_position: u8,
    pub red_mask: u8,
    pub green_position: u8,
    pub green_mask: u8,
    pub blue_position: u8,
    pub blue_mask: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct MemoryMapEntry {
    pub base: u64,
    pub length: u64,
    pub kind: u32,
}

impl MemoryMapEntry {
    pub fn is_available(&self) -> bool {
        self.kind == 1
    }
}

pub struct MemoryMap {
    entries: *const u8,
    entry_size: usize,
    entry_count: usize,
}

impl MemoryMap {
    pub fn entries(&self) -> MemoryMapIter<'_> {
        MemoryMapIter {
            entries: self.entries,
            entry_size: self.entry_size,
            remaining: self.entry_count,
            _marker: core::marker::PhantomData,
        }
    }
}

pub struct MemoryMapIter<'a> {
    entries: *const u8,
    entry_size: usize,
    remaining: usize,
    _marker: core::marker::PhantomData<&'a MemoryMap>,
}

impl Iterator for MemoryMapIter<'_> {
    type Item = MemoryMapEntry;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        let entry = unsafe { read_mmap_entry(self.entries) };
        self.entries = unsafe { self.entries.add(self.entry_size) };
        self.remaining -= 1;
        Some(entry)
    }
}

unsafe fn read_mmap_entry(ptr: *const u8) -> MemoryMapEntry {
    MemoryMapEntry {
        base: ptr::read_unaligned(ptr as *const u64),
        length: ptr::read_unaligned(ptr.add(8) as *const u64),
        kind: ptr::read_unaligned(ptr.add(16) as *const u32),
    }
}

pub struct BootInfo {
    address: u64,
    total_size: u32,
    pub cmdline: Option<&'static str>,
    pub bootloader_name: Option<&'static str>,
    mmap: Option<MemoryMap>,
    framebuffer: Option<FramebufferInfo>,
    pub acpi_rsdp: Option<u64>,
}

impl BootInfo {
    pub fn new(address: u64) -> Option<Self> {
        if address == 0 || address >= 0x1_0000_0000 {
            return None;
        }
        let end = address.checked_add(16)?;
        if end > 0x1_0000_0000 {
            return None;
        }
        let total_size = unsafe { ptr::read_unaligned(address as *const u32) };
        if !(16..=MAX_BOOT_INFO_SIZE).contains(&total_size) {
            return None;
        }
        if address.checked_add(total_size as u64)? > 0x1_0000_0000 {
            return None;
        }

        let mut info = Self {
            address,
            total_size,
            cmdline: None,
            bootloader_name: None,
            mmap: None,
            framebuffer: None,
            acpi_rsdp: None,
        };

        let mut cursor = address + 8;
        let limit = address + total_size as u64;
        while cursor + size_of::<TagHeader>() as u64 <= limit {
            let header = unsafe { ptr::read_unaligned(cursor as *const TagHeader) };
            if header.kind == 0 {
                break;
            }
            if header.size < size_of::<TagHeader>() as u32 {
                break;
            }
            let tag_end = match cursor.checked_add(header.size as u64) {
                Some(end) if end <= limit => end,
                _ => break,
            };

            match header.kind {
                1 => {
                    info.cmdline = unsafe { tag_string(cursor, header.size) };
                }
                2 => {
                    info.bootloader_name = unsafe { tag_string(cursor, header.size) };
                }
                8 if header.size >= 38 => {
                    info.framebuffer = Some(unsafe { read_framebuffer(cursor) });
                }
                14 | 15 if header.size >= 28 => {
                    info.acpi_rsdp = Some(cursor + 8);
                }
                6 if header.size >= 16 => {
                    let entry_size =
                        unsafe { ptr::read_unaligned((cursor + 8) as *const u32) } as usize;
                    let entry_count = (header.size as usize - 16)
                        .checked_div(entry_size)
                        .unwrap_or(0);
                    if entry_size >= 24 {
                        info.mmap = Some(MemoryMap {
                            entries: (cursor + 16) as *const u8,
                            entry_size,
                            entry_count,
                        });
                    }
                }
                _ => {}
            }

            cursor = (tag_end + 7) & !7;
        }

        Some(info)
    }

    pub fn address(&self) -> u64 {
        self.address
    }

    pub fn end_address(&self) -> u64 {
        self.address + self.total_size as u64
    }

    pub fn memory_map(&self) -> Option<&MemoryMap> {
        self.mmap.as_ref()
    }

    pub fn framebuffer(&self) -> Option<FramebufferInfo> {
        self.framebuffer
    }

    pub fn has_arg(&self, arg: &str) -> bool {
        self.cmdline
            .map(|line| line.split_ascii_whitespace().any(|word| word == arg))
            .unwrap_or(false)
    }

    pub fn first_module(&self) -> Option<(u64, u64)> {
        let mut found = None;
        self.for_each_module(|start, end, _| {
            if found.is_none() {
                found = Some((start as u64, end as u64));
            }
        });
        found
    }

    pub fn module(&self, name: &str) -> Option<(u64, u64)> {
        let mut found = None;
        self.for_each_module(|start, end, module_name| {
            if found.is_none() && module_name == Some(name) {
                found = Some((start as u64, end as u64));
            }
        });
        found
    }

    pub fn for_each_module<F>(&self, mut callback: F)
    where
        F: FnMut(u32, u32, Option<&str>),
    {
        let mut cursor = self.address + 8;
        let limit = self.end_address();
        while cursor + size_of::<TagHeader>() as u64 <= limit {
            let header = unsafe { ptr::read_unaligned(cursor as *const TagHeader) };
            if header.kind == 0 || header.size < size_of::<TagHeader>() as u32 {
                break;
            }
            let tag_end = match cursor.checked_add(header.size as u64) {
                Some(end) if end <= limit => end,
                _ => break,
            };
            if header.kind == 3 && header.size >= 16 {
                let start = unsafe { ptr::read_unaligned((cursor + 8) as *const u32) };
                let end = unsafe { ptr::read_unaligned((cursor + 12) as *const u32) };
                let name = unsafe { tag_string(cursor + 16, header.size - 16) };
                callback(start, end, name);
            }
            cursor = (tag_end + 7) & !7;
        }
    }
}

unsafe fn read_framebuffer(tag_start: u64) -> FramebufferInfo {
    let base = tag_start as *const u8;
    FramebufferInfo {
        address: ptr::read_unaligned(base.add(8) as *const u64),
        pitch: ptr::read_unaligned(base.add(16) as *const u32),
        width: ptr::read_unaligned(base.add(20) as *const u32),
        height: ptr::read_unaligned(base.add(24) as *const u32),
        bpp: ptr::read_unaligned(base.add(28)),
        kind: ptr::read_unaligned(base.add(29)),
        red_position: ptr::read_unaligned(base.add(32)),
        red_mask: ptr::read_unaligned(base.add(33)),
        green_position: ptr::read_unaligned(base.add(34)),
        green_mask: ptr::read_unaligned(base.add(35)),
        blue_position: ptr::read_unaligned(base.add(36)),
        blue_mask: ptr::read_unaligned(base.add(37)),
    }
}

unsafe fn tag_string(tag_start: u64, size: u32) -> Option<&'static str> {
    if size <= 8 {
        return None;
    }
    let bytes = core::slice::from_raw_parts((tag_start + 8) as *const u8, size as usize - 8);
    let length = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..length]).ok()
}

/// Compute the total amount of available RAM described by the map, clamped to
/// the 64 GiB identity map used by this kernel.  Returns (bytes, largest region).
pub fn available_memory(info: &BootInfo) -> (u64, u64) {
    let mut total = 0u64;
    let mut largest = 0u64;
    if let Some(map) = info.memory_map() {
        for entry in map.entries() {
            if !entry.is_available() {
                continue;
            }
            let start = entry.base.max(0x10_0000);
            let end = match entry.base.checked_add(entry.length) {
                Some(end) => end.min(0x10_0000_0000),
                None => 0x10_0000_0000,
            };
            if end > start {
                let length = end - start;
                total = total.saturating_add(length);
                largest = largest.max(length);
            }
        }
    }
    (total, largest)
}
