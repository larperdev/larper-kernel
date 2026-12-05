//! Tiny volatile RAM filesystem.
//!
//! Files live in the kernel heap and are available to both the shell and the
//! ring-3 init program.  There are no directories in the on-disk sense: paths
//! are flat strings, seeded with a few useful files at boot.

use alloc::string::String;
use alloc::vec::Vec;

use crate::console;
use crate::println;
use crate::sync::SpinLock;

const MAX_FILE_SIZE: usize = 64 * 1024;
const MAX_TOTAL: usize = 512 * 1024;

struct File {
    path: String,
    data: Vec<u8>,
}

struct RamFs {
    files: Vec<File>,
    used: usize,
    initialized: bool,
}

impl RamFs {
    const fn new() -> Self {
        Self {
            files: Vec::new(),
            used: 0,
            initialized: false,
        }
    }

    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), &'static str> {
        if !path.starts_with('/') || path.len() <= 1 || path.len() > 127 {
            return Err("path must start with /");
        }
        if data.len() > MAX_FILE_SIZE {
            return Err("file too large");
        }

        let existing = self.files.iter().position(|file| file.path == path);
        let old_size = existing
            .map(|index| self.files[index].data.len())
            .unwrap_or(0);
        let new_used = self.used.saturating_sub(old_size) + data.len();
        if new_used > MAX_TOTAL {
            return Err("ramfs is full");
        }

        let mut copy = Vec::new();
        copy.try_reserve_exact(data.len())
            .map_err(|_| "out of memory")?;
        copy.extend_from_slice(data);

        if let Some(index) = existing {
            self.used = new_used;
            self.files[index].data = copy;
        } else {
            let mut path_copy = String::new();
            path_copy
                .try_reserve_exact(path.len())
                .map_err(|_| "out of memory")?;
            path_copy.push_str(path);
            self.used = new_used;
            self.files.push(File {
                path: path_copy,
                data: copy,
            });
        }
        Ok(())
    }

    fn remove(&mut self, path: &str) -> bool {
        if let Some(index) = self.files.iter().position(|file| file.path == path) {
            self.used = self.used.saturating_sub(self.files[index].data.len());
            self.files.remove(index);
            true
        } else {
            false
        }
    }

    fn read(&self, path: &str, destination: &mut [u8]) -> Option<usize> {
        let file = self.files.iter().find(|file| file.path == path)?;
        let length = file.data.len().min(destination.len());
        destination[..length].copy_from_slice(&file.data[..length]);
        Some(length)
    }

    fn read_at(&self, path: &str, offset: usize, destination: &mut [u8]) -> Option<usize> {
        let file = self.files.iter().find(|file| file.path == path)?;
        if offset >= file.data.len() {
            return Some(0);
        }
        let length = (file.data.len() - offset).min(destination.len());
        destination[..length].copy_from_slice(&file.data[offset..offset + length]);
        Some(length)
    }

    fn exists(&self, path: &str) -> bool {
        self.files.iter().any(|file| file.path == path)
    }
}

static RAMFS: SpinLock<RamFs> = SpinLock::new(RamFs::new());

pub fn init() {
    let mut ramfs = RAMFS.lock();
    if ramfs.initialized {
        return;
    }
    ramfs.initialized = true;

    let _ = ramfs.write(
        "/etc/motd",
        b"larper kernel ramfs\n\n\
welcome, larper.\n\
this file lives in kernel memory and disappears on reboot.\n\
try: ls, cat /etc/motd, write /notes hello world, rm /notes, df\n",
    );
    let _ = ramfs.write(
        "/etc/version",
        concat!("larper kernel ", env!("CARGO_PKG_VERSION"), "\n").as_bytes(),
    );
    let _ = ramfs.write(
        "/home/larper/readme",
        b"ring 3 can read this file through int 0x80 (SYS_READ_FILE).\n\
the shell can edit it with the ramfs commands.\n",
    );
}

pub fn write(path: &str, data: &[u8]) -> Result<(), &'static str> {
    RAMFS.lock().write(path, data)
}

pub fn remove(path: &str) -> bool {
    RAMFS.lock().remove(path)
}

pub fn read(path: &str, destination: &mut [u8]) -> Option<usize> {
    RAMFS.lock().read(path, destination)
}

pub fn read_at(path: &str, offset: usize, destination: &mut [u8]) -> Option<usize> {
    RAMFS.lock().read_at(path, offset, destination)
}

pub fn exists(path: &str) -> bool {
    RAMFS.lock().exists(path)
}

pub fn cat(path: &str) -> bool {
    let ramfs = RAMFS.lock();
    let Some(file) = ramfs.files.iter().find(|file| file.path == path) else {
        return false;
    };
    console::write_bytes(&file.data);
    if !file.data.ends_with(b"\n") {
        println!();
    }
    true
}

pub fn for_each<F>(mut callback: F) -> usize
where
    F: FnMut(&str, usize),
{
    let ramfs = RAMFS.lock();
    for file in &ramfs.files {
        callback(&file.path, file.data.len());
    }
    ramfs.files.len()
}

pub fn stats() -> (usize, usize, usize) {
    let ramfs = RAMFS.lock();
    (ramfs.files.len(), ramfs.used, MAX_TOTAL)
}

pub fn self_test() -> bool {
    const PATH: &str = "/.selftest";
    const CONTENTS: &[u8] = b"larper ramfs";
    if write(PATH, CONTENTS).is_err() {
        return false;
    }
    let mut buffer = [0u8; 16];
    let read_ok =
        read(PATH, &mut buffer) == Some(CONTENTS.len()) && &buffer[..CONTENTS.len()] == CONTENTS;
    let removed = remove(PATH);
    let gone = read(PATH, &mut buffer).is_none();
    read_ok && removed && gone
}
