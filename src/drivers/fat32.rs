//! FAT32 support for the selected block device (USB mass storage or AHCI).
//!
//! One volume is mounted lazily.  Both a bare FAT32 boot sector and a FAT32
//! partition inside an MBR are accepted.  Only 512-byte sectors are supported;
//! clusters are read sector by sector so large cluster sizes work as well.
//! Reading, long/short file and directory creation, deletion, and mapping a
//! file into a user address space are supported.

use crate::arch::rtc;
use crate::drivers::block;
use crate::sync::SpinLock;
use crate::{console, println};

const SECTOR_SIZE: usize = 512;
const ATTR_DIRECTORY: u8 = 0x10;
const ATTR_ARCHIVE: u8 = 0x20;
const ATTR_VOLUME_ID: u8 = 0x08;
const ATTR_LONG_NAME: u8 = 0x0F;
const FAT_END: u32 = 0x0FFF_FFFF;

#[derive(Clone, Copy)]
struct Volume {
    sectors_per_cluster: u8,
    cluster_count: u32,
    fats: u8,
    fat_lba: u64,
    fat_sectors: u32,
    data_lba: u64,
    root_cluster: u32,
    total_sectors: u32,
    free_clusters: u32,
    fsinfo_lba: Option<u64>,
}

#[derive(Clone, Copy)]
pub struct Info {
    pub cluster_bytes: u32,
    pub cluster_count: u32,
    pub root_cluster: u32,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Clone, Copy)]
pub struct Entry {
    pub cluster: u32,
    pub size: u32,
    pub attr: u8,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.attr & ATTR_DIRECTORY != 0
    }

    pub fn is_read_only(&self) -> bool {
        self.attr & 0x01 != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NoDisk,
    NotFat32,
    Io,
    NotFound,
    NotDirectory,
    Invalid,
    Full,
    ReadOnly,
    Unsupported,
}

impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Self::NoDisk => "no block device",
            Self::NotFat32 => "no FAT32 volume found",
            Self::Io => "block device access failed",
            Self::NotFound => "no such file or directory",
            Self::NotDirectory => "not a directory",
            Self::Invalid => "corrupt FAT32 structures",
            Self::Full => "volume is full",
            Self::ReadOnly => "read-only entry",
            Self::Unsupported => "unsupported operation",
        }
    }
}

#[derive(Clone, Copy)]
struct Location {
    lba: u64,
    offset: usize,
}

#[derive(Clone, Copy)]
struct Found {
    entry: Entry,
    location: Location,
    lfn_locations: [Location; 20],
    lfn_count: usize,
}

static VOLUME: SpinLock<Option<Volume>> = SpinLock::new(None);
/// Serializes whole-file transactions.  This must not be an IrqSpinLock: the
/// critical section spans block I/O, and masking interrupts would freeze the
/// timer and input.  The preempt guard in SpinLock keeps the BSP on the holder.
static TRANSACTION: SpinLock<()> = SpinLock::new(());

fn read_lba(lba: u64, buffer: &mut [u8; SECTOR_SIZE]) -> Result<(), Error> {
    if block::read_sectors(lba, 1, buffer) {
        Ok(())
    } else {
        Err(Error::Io)
    }
}

fn flush() -> Result<(), Error> {
    if block::flush() {
        Ok(())
    } else {
        Err(Error::Io)
    }
}

fn write_lba(lba: u64, buffer: &[u8; SECTOR_SIZE]) -> Result<(), Error> {
    if block::write_sectors(lba, 1, buffer) {
        Ok(())
    } else {
        Err(Error::Io)
    }
}

fn bytes_per_sector(sector: &[u8; SECTOR_SIZE]) -> u16 {
    u16::from_le_bytes([sector[11], sector[12]])
}

fn valid_fat32(sector: &[u8; SECTOR_SIZE]) -> bool {
    if sector[0] != 0xEB && sector[0] != 0xE9 {
        return false;
    }
    if bytes_per_sector(sector) != SECTOR_SIZE as u16 {
        return false;
    }
    if sector[13] == 0 || sector[13] > 128 || !sector[13].is_power_of_two() {
        return false;
    }
    if u16::from_le_bytes([sector[14], sector[15]]) == 0 {
        return false;
    }
    if sector[16] == 0 {
        return false;
    }
    let fat_size = u32::from_le_bytes([sector[36], sector[37], sector[38], sector[39]]);
    if fat_size == 0 {
        return false;
    }
    let root_cluster = u32::from_le_bytes([sector[44], sector[45], sector[46], sector[47]]);
    if root_cluster < 2 {
        return false;
    }
    &sector[82..90] == b"FAT32   "
}

fn total_sectors(sector: &[u8; SECTOR_SIZE]) -> u32 {
    let short = u16::from_le_bytes([sector[19], sector[20]]) as u32;
    let long = u32::from_le_bytes([sector[32], sector[33], sector[34], sector[35]]);
    if long != 0 {
        long
    } else {
        short
    }
}

fn parse_boot(base_lba: u64, sector: &[u8; SECTOR_SIZE]) -> Result<Volume, Error> {
    if !valid_fat32(sector) {
        return Err(Error::NotFat32);
    }
    let sectors_per_cluster = sector[13];
    let reserved = u16::from_le_bytes([sector[14], sector[15]]) as u32;
    let fats = sector[16];
    let fat_size = u32::from_le_bytes([sector[36], sector[37], sector[38], sector[39]]);
    let total = total_sectors(sector);
    let root_cluster = u32::from_le_bytes([sector[44], sector[45], sector[46], sector[47]]);
    if total == 0 {
        return Err(Error::NotFat32);
    }
    let metadata = reserved
        .checked_add(
            u32::from(fats)
                .checked_mul(fat_size)
                .ok_or(Error::Invalid)?,
        )
        .ok_or(Error::Invalid)?;
    if metadata >= total {
        return Err(Error::Invalid);
    }
    let cluster_count = (total - metadata) / sectors_per_cluster as u32;
    if root_cluster >= cluster_count.saturating_add(2) {
        return Err(Error::Invalid);
    }

    let mut free_clusters = cluster_count;
    let fsinfo = u16::from_le_bytes([sector[48], sector[49]]) as u32;
    let fsinfo_lba = if fsinfo != 0xFFFF && fsinfo < reserved {
        Some(base_lba + fsinfo as u64)
    } else {
        None
    };
    if let Some(lba) = fsinfo_lba {
        let mut info = [0u8; SECTOR_SIZE];
        if read_lba(lba, &mut info).is_ok()
            && u32::from_le_bytes([info[0], info[1], info[2], info[3]]) == 0x4161_5252
            && u32::from_le_bytes([info[484], info[485], info[486], info[487]]) == 0x6141_7272
        {
            let candidate = u32::from_le_bytes([info[488], info[489], info[490], info[491]]);
            if candidate != u32::MAX && candidate <= cluster_count {
                free_clusters = candidate;
            }
        }
    }

    Ok(Volume {
        sectors_per_cluster,
        cluster_count,
        fats,
        fat_lba: base_lba + reserved as u64,
        fat_sectors: fat_size,
        data_lba: base_lba + metadata as u64,
        root_cluster,
        total_sectors: total,
        free_clusters,
        fsinfo_lba,
    })
}

fn partition_base(boot: &[u8; SECTOR_SIZE]) -> Result<u64, Error> {
    if valid_fat32(boot) {
        return Ok(0);
    }
    if boot[510] != 0x55 || boot[511] != 0xAA {
        return Err(Error::NotFat32);
    }
    for index in 0..4 {
        let entry = 446 + index * 16;
        let kind = boot[entry + 4];
        let start = u32::from_le_bytes([
            boot[entry + 8],
            boot[entry + 9],
            boot[entry + 10],
            boot[entry + 11],
        ]);
        if start == 0 || !matches!(kind, 0x0B | 0x0C | 0xEF) {
            continue;
        }
        let mut sector = [0u8; SECTOR_SIZE];
        if read_lba(start as u64, &mut sector).is_err() {
            continue;
        }
        if valid_fat32(&sector) {
            return Ok(start as u64);
        }
    }
    Err(Error::NotFat32)
}

fn mounted() -> Result<Volume, Error> {
    let mut cached = VOLUME.lock();
    if let Some(volume) = *cached {
        return Ok(volume);
    }
    if block::info().is_none() {
        return Err(Error::NoDisk);
    }
    let mut boot = [0u8; SECTOR_SIZE];
    read_lba(0, &mut boot)?;
    let base = partition_base(&boot)?;
    let mut sector = [0u8; SECTOR_SIZE];
    if base != 0 {
        read_lba(base, &mut sector)?;
    } else {
        sector = boot;
    }
    let volume = parse_boot(base, &sector)?;
    *cached = Some(volume);
    Ok(volume)
}

pub fn info() -> Result<Info, Error> {
    let volume = mounted()?;
    let cluster_bytes = volume.sectors_per_cluster as u32 * SECTOR_SIZE as u32;
    Ok(Info {
        cluster_bytes,
        cluster_count: volume.cluster_count,
        root_cluster: volume.root_cluster,
        total_bytes: volume.total_sectors as u64 * SECTOR_SIZE as u64,
        free_bytes: volume.free_clusters as u64 * cluster_bytes as u64,
    })
}

fn cluster_lba(volume: &Volume, cluster: u32) -> Result<u64, Error> {
    if cluster < 2 || cluster >= volume.cluster_count.saturating_add(2) {
        return Err(Error::Invalid);
    }
    Ok(volume.data_lba + (cluster as u64 - 2) * volume.sectors_per_cluster as u64)
}

fn next_cluster(volume: &Volume, cluster: u32) -> Result<Option<u32>, Error> {
    let offset = cluster as u64 * 4;
    let sector_lba = volume.fat_lba + offset / SECTOR_SIZE as u64;
    let index = (offset % SECTOR_SIZE as u64) as usize;
    let mut sector = [0u8; SECTOR_SIZE];
    read_lba(sector_lba, &mut sector)?;
    let value = u32::from_le_bytes([
        sector[index],
        sector[index + 1],
        sector[index + 2],
        sector[index + 3],
    ]) & 0x0FFF_FFFF;
    if value >= 0x0FFF_FFF8 {
        return Ok(None);
    }
    if value < 2 || value >= volume.cluster_count.saturating_add(2) {
        return Err(Error::Invalid);
    }
    Ok(Some(value))
}

fn set_fat_entry(volume: &Volume, cluster: u32, value: u32) -> Result<(), Error> {
    if cluster < 2 || cluster >= volume.cluster_count.saturating_add(2) {
        return Err(Error::Invalid);
    }
    let offset = cluster as u64 * 4;
    let sector_offset = offset / SECTOR_SIZE as u64;
    let index = (offset % SECTOR_SIZE as u64) as usize;
    for copy in 0..volume.fats {
        let lba = volume.fat_lba + copy as u64 * volume.fat_sectors as u64 + sector_offset;
        let mut sector = [0u8; SECTOR_SIZE];
        read_lba(lba, &mut sector)?;
        sector[index..index + 4].copy_from_slice(&(value & 0x0FFF_FFFF).to_le_bytes());
        write_lba(lba, &sector)?;
    }
    Ok(())
}

fn allocate_cluster(volume: &Volume) -> Result<u32, Error> {
    let total = volume.cluster_count.saturating_add(2);
    let mut cluster = 2u32;
    while cluster < total {
        let offset = cluster as u64 * 4;
        let sector_lba = volume.fat_lba + offset / SECTOR_SIZE as u64;
        let mut sector = [0u8; SECTOR_SIZE];
        read_lba(sector_lba, &mut sector)?;
        let mut index = (offset % SECTOR_SIZE as u64) as usize / 4;
        while index < SECTOR_SIZE / 4 {
            if cluster >= total {
                break;
            }
            let value = u32::from_le_bytes([
                sector[index * 4],
                sector[index * 4 + 1],
                sector[index * 4 + 2],
                sector[index * 4 + 3],
            ]) & 0x0FFF_FFFF;
            if value == 0 {
                set_fat_entry(volume, cluster, FAT_END)?;
                return Ok(cluster);
            }
            cluster += 1;
            index += 1;
        }
    }
    Err(Error::Full)
}

fn zero_cluster(volume: &Volume, cluster: u32) -> Result<(), Error> {
    let lba = cluster_lba(volume, cluster)?;
    let zero = [0u8; SECTOR_SIZE];
    for sector in 0..volume.sectors_per_cluster as u64 {
        write_lba(lba + sector, &zero)?;
    }
    Ok(())
}

fn free_chain(volume: &Volume, start: u32) -> Result<u32, Error> {
    let mut cluster = start;
    let mut freed = 0u32;
    while cluster >= 2 {
        if cluster >= volume.cluster_count.saturating_add(2) {
            return Err(Error::Invalid);
        }
        let next = next_cluster(volume, cluster)?;
        set_fat_entry(volume, cluster, 0)?;
        freed += 1;
        if freed > volume.cluster_count {
            return Err(Error::Invalid);
        }
        match next {
            Some(value) => cluster = value,
            None => break,
        }
    }
    Ok(freed)
}

fn update_fsinfo(volume: &Volume, free: u32) -> Result<(), Error> {
    let free = free.min(volume.cluster_count);
    if let Some(lba) = volume.fsinfo_lba {
        let mut sector = [0u8; SECTOR_SIZE];
        read_lba(lba, &mut sector)?;
        if u32::from_le_bytes([sector[0], sector[1], sector[2], sector[3]]) == 0x4161_5252
            && u32::from_le_bytes([sector[484], sector[485], sector[486], sector[487]])
                == 0x6141_7272
        {
            sector[488..492].copy_from_slice(&free.to_le_bytes());
            sector[492..496].copy_from_slice(&u32::MAX.to_le_bytes());
            write_lba(lba, &sector)?;
        }
    }
    if let Some(volume) = VOLUME.lock().as_mut() {
        volume.free_clusters = free;
    }
    Ok(())
}

/// Walk the entries of a directory, following its cluster chain.
fn walk_directory<F>(volume: &Volume, start: u32, mut visit: F) -> Result<(), Error>
where
    F: FnMut(&[u8; 32], Location) -> Result<bool, Error>,
{
    let mut cluster = start;
    let mut visited = 0u32;
    loop {
        let lba = cluster_lba(volume, cluster)?;
        for sector_index in 0..volume.sectors_per_cluster as u64 {
            let sector_lba = lba + sector_index;
            let mut sector = [0u8; SECTOR_SIZE];
            read_lba(sector_lba, &mut sector)?;
            for (index, chunk) in sector.as_chunks::<32>().0.iter().enumerate() {
                let entry = *chunk;
                if entry[0] == 0 {
                    return Ok(());
                }
                if entry[0] == 0xE5 {
                    continue;
                }
                let location = Location {
                    lba: sector_lba,
                    offset: index * 32,
                };
                if !visit(&entry, location)? {
                    return Ok(());
                }
            }
        }
        visited += 1;
        if visited > volume.cluster_count {
            return Err(Error::Invalid);
        }
        match next_cluster(volume, cluster)? {
            Some(next) => cluster = next,
            None => return Ok(()),
        }
    }
}

fn short_name(entry: &[u8; 32]) -> ([u8; 13], usize) {
    let mut name = [0u8; 13];
    let mut length = 0usize;
    let lower_base = entry[12] & 0x08 != 0;
    let lower_ext = entry[12] & 0x10 != 0;
    for &byte in &entry[..8] {
        if byte == b' ' {
            break;
        }
        name[length] = if lower_base {
            byte.to_ascii_lowercase()
        } else {
            byte
        };
        length += 1;
    }
    let mut extension = [0u8; 3];
    let mut extension_length = 0usize;
    for index in 0..3 {
        let byte = entry[8 + index];
        if byte == b' ' {
            break;
        }
        extension[extension_length] = if lower_ext {
            byte.to_ascii_lowercase()
        } else {
            byte
        };
        extension_length += 1;
    }
    if extension_length != 0 {
        name[length] = b'.';
        length += 1;
        name[length..length + extension_length].copy_from_slice(&extension[..extension_length]);
        length += extension_length;
    }
    (name, length)
}

const LFN_CHAR_OFFSETS: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];

struct Names {
    buffer: [u8; 260],
    length: usize,
    active: bool,
}

impl Names {
    const fn new() -> Self {
        Self {
            buffer: [0; 260],
            length: 0,
            active: false,
        }
    }

    fn reset(&mut self) {
        self.length = 0;
        self.active = false;
    }

    fn long_entry(&mut self, entry: &[u8; 32]) {
        let sequence = entry[0] & 0x1F;
        if sequence == 0 || sequence > 20 {
            self.reset();
            return;
        }
        let last = entry[0] & 0x40 != 0;
        if last {
            self.buffer = [0; 260];
            self.length = 0;
            self.active = true;
        } else if !self.active {
            return;
        }
        let offset = (sequence as usize - 1) * 13;
        for (index, &char_offset) in LFN_CHAR_OFFSETS.iter().enumerate() {
            let unit = u16::from_le_bytes([entry[char_offset], entry[char_offset + 1]]);
            if unit == 0 || unit == 0xFFFF {
                self.length = self.length.max((offset + index).min(260));
                break;
            }
            if offset + index < self.buffer.len() {
                self.buffer[offset + index] = if unit < 0x80 { unit as u8 } else { b'?' };
                self.length = self.length.max(offset + index + 1);
            }
        }
    }

    fn resolve(&mut self, entry: &[u8; 32]) -> ([u8; 260], usize) {
        let mut name = [0u8; 260];
        let length = if self.active && self.length != 0 {
            name[..self.length].copy_from_slice(&self.buffer[..self.length]);
            self.length
        } else {
            let (short, length) = short_name(entry);
            name[..length].copy_from_slice(&short[..length]);
            length
        };
        self.reset();
        (name, length)
    }
}

fn name_matches(name: &[u8], target: &str) -> bool {
    name.len() == target.len()
        && name
            .iter()
            .zip(target.as_bytes())
            .all(|(&left, &right)| left.eq_ignore_ascii_case(&right))
}

fn entry_cluster(entry: &[u8; 32]) -> u32 {
    let high = u16::from_le_bytes([entry[20], entry[21]]) as u32;
    let low = u16::from_le_bytes([entry[26], entry[27]]) as u32;
    (high << 16) | low
}

fn directory_entry(entry: &[u8; 32]) -> Entry {
    Entry {
        cluster: entry_cluster(entry),
        size: u32::from_le_bytes([entry[28], entry[29], entry[30], entry[31]]),
        attr: entry[11],
    }
}

fn find(volume: &Volume, directory: u32, target: &str) -> Result<Option<Found>, Error> {
    let mut names = Names::new();
    let mut found = None;
    let mut lfn_locations = [Location { lba: 0, offset: 0 }; 20];
    let mut lfn_count = 0usize;
    walk_directory(volume, directory, |entry, location| {
        if entry[11] & 0x3F == ATTR_LONG_NAME {
            names.long_entry(entry);
            if lfn_count < lfn_locations.len() {
                lfn_locations[lfn_count] = location;
                lfn_count += 1;
            }
            return Ok(true);
        }
        let (name, length) = names.resolve(entry);
        if entry[11] & ATTR_VOLUME_ID != 0 {
            lfn_count = 0;
            return Ok(true);
        }
        if (length == 1 && name[0] == b'.') || (length == 2 && name[0] == b'.' && name[1] == b'.') {
            lfn_count = 0;
            return Ok(true);
        }
        if name_matches(&name[..length], target) {
            found = Some(Found {
                entry: directory_entry(entry),
                location,
                lfn_locations,
                lfn_count,
            });
            return Ok(false);
        }
        lfn_count = 0;
        Ok(true)
    })?;
    Ok(found)
}

fn root_entry(volume: &Volume) -> Entry {
    Entry {
        cluster: volume.root_cluster,
        size: 0,
        attr: ATTR_DIRECTORY,
    }
}

fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != ":")
}

fn stat(volume: &Volume, path: &str) -> Result<Entry, Error> {
    let mut current = root_entry(volume);
    for part in components(path) {
        if !current.is_dir() {
            return Err(Error::NotDirectory);
        }
        if current.cluster < 2 {
            return Err(Error::Invalid);
        }
        current = match find(volume, current.cluster, part)? {
            Some(found) => found.entry,
            None => return Err(Error::NotFound),
        };
    }
    Ok(current)
}

pub fn stat_path(path: &str) -> Result<Entry, Error> {
    let volume = mounted()?;
    stat(&volume, path)
}

pub fn list(path: &str) -> Result<(), Error> {
    let volume = mounted()?;
    let target = if path.trim().is_empty() { "/" } else { path };
    let directory = stat(&volume, target)?;
    if !directory.is_dir() {
        return Err(Error::NotDirectory);
    }
    println!("fat32: {}", target);
    let mut names = Names::new();
    let mut count = 0usize;
    walk_directory(&volume, directory.cluster, |entry, _| {
        if entry[11] & 0x3F == ATTR_LONG_NAME {
            names.long_entry(entry);
            return Ok(true);
        }
        let (name, length) = names.resolve(entry);
        if entry[11] & ATTR_VOLUME_ID != 0 {
            return Ok(true);
        }
        if (length == 1 && name[0] == b'.') || (length == 2 && name[0] == b'.' && name[1] == b'.') {
            return Ok(true);
        }
        let info = directory_entry(entry);
        let text = core::str::from_utf8(&name[..length]).unwrap_or("?");
        if info.is_dir() {
            println!("  <DIR>        {}", text);
        } else {
            println!("  {:>10}  {}", info.size, text);
        }
        count += 1;
        Ok(true)
    })?;
    if count == 0 {
        println!("  (empty)");
    }
    Ok(())
}

pub fn cat(path: &str) -> Result<(), Error> {
    let volume = mounted()?;
    let entry = stat(&volume, path)?;
    if entry.is_dir() {
        return Err(Error::NotDirectory);
    }
    if entry.size == 0 {
        return Ok(());
    }
    let mut cluster = entry.cluster;
    let mut remaining = entry.size;
    let mut last = 0u8;
    let mut visited = 0u32;
    while remaining > 0 {
        let lba = cluster_lba(&volume, cluster)?;
        for sector_index in 0..volume.sectors_per_cluster as u64 {
            if remaining == 0 {
                break;
            }
            let mut sector = [0u8; SECTOR_SIZE];
            read_lba(lba + sector_index, &mut sector)?;
            let take = (remaining as usize).min(SECTOR_SIZE);
            console::write_bytes(&sector[..take]);
            last = sector[take - 1];
            remaining -= take as u32;
        }
        if remaining != 0 {
            cluster = next_cluster(&volume, cluster)?.ok_or(Error::Invalid)?;
        }
        visited += 1;
        if visited > volume.cluster_count {
            return Err(Error::Invalid);
        }
    }
    if last != b'\n' {
        println!();
    }
    Ok(())
}

fn split_path(path: &str) -> Result<(&str, &str), Error> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(Error::Invalid);
    }
    match trimmed.rfind('/') {
        Some(0) => Ok(("/", &trimmed[1..])),
        Some(index) => Ok((&trimmed[..index], &trimmed[index + 1..])),
        None => Ok(("/", trimmed)),
    }
}

fn valid_83_char(byte: u8) -> bool {
    // 0x20 is the padding character, never a valid character inside a name.
    (0x21..=0x7E).contains(&byte) && !b"\"*+,/:;<=>?[\\]|".contains(&byte)
}

fn short_name_field(name: &str) -> Result<([u8; 11], u8), Error> {
    if name.is_empty() || name.len() > 12 {
        return Err(Error::Unsupported);
    }
    let (base, extension) = match name.rfind('.') {
        Some(index) => (&name[..index], &name[index + 1..]),
        None => (name, ""),
    };
    if base.is_empty() || base.len() > 8 || extension.len() > 3 {
        return Err(Error::Unsupported);
    }
    let mut field = [b' '; 11];
    let mut flags = 0u8;
    for (index, byte) in base.bytes().enumerate() {
        if !valid_83_char(byte) {
            return Err(Error::Unsupported);
        }
        if byte.is_ascii_lowercase() {
            flags |= 0x08;
        }
        field[index] = byte.to_ascii_uppercase();
    }
    for (index, byte) in extension.bytes().enumerate() {
        if !valid_83_char(byte) {
            return Err(Error::Unsupported);
        }
        if byte.is_ascii_lowercase() {
            flags |= 0x10;
        }
        field[8 + index] = byte.to_ascii_uppercase();
    }
    Ok((field, flags))
}

/// FAT date/time pair.  Falls back to 1980-01-01 when the RTC is missing or
/// outside the representable range.
fn fat_stamp() -> (u16, u16) {
    let Some(time) = rtc::read() else {
        return (0x0021, 0);
    };
    if !(1980..=2107).contains(&time.year)
        || !(1..=12).contains(&time.month)
        || !(1..=31).contains(&time.day)
        || time.hour > 23
        || time.minute > 59
        || time.second > 59
    {
        return (0x0021, 0);
    }
    let date = ((time.year - 1980) << 9) | ((time.month as u16) << 5) | time.day as u16;
    let clock = ((time.hour as u16) << 11) | ((time.minute as u16) << 5) | (time.second as u16 / 2);
    (date, clock)
}

fn make_entry(name: [u8; 11], nt_flags: u8, attr: u8, cluster: u32, size: u32) -> [u8; 32] {
    let mut entry = [0u8; 32];
    let (date, clock) = fat_stamp();
    entry[..11].copy_from_slice(&name);
    entry[11] = attr;
    entry[12] = nt_flags;
    entry[14..16].copy_from_slice(&clock.to_le_bytes());
    entry[16..18].copy_from_slice(&date.to_le_bytes());
    entry[18..20].copy_from_slice(&date.to_le_bytes());
    entry[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
    entry[22..24].copy_from_slice(&clock.to_le_bytes());
    entry[24..26].copy_from_slice(&date.to_le_bytes());
    entry[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
    entry[28..32].copy_from_slice(&size.to_le_bytes());
    entry
}

fn write_entry(location: Location, entry: &[u8; 32]) -> Result<(), Error> {
    let mut sector = [0u8; SECTOR_SIZE];
    read_lba(location.lba, &mut sector)?;
    sector[location.offset..location.offset + 32].copy_from_slice(entry);
    write_lba(location.lba, &sector)
}

fn delete_entry(location: Location) -> Result<(), Error> {
    let mut sector = [0u8; SECTOR_SIZE];
    read_lba(location.lba, &mut sector)?;
    sector[location.offset] = 0xE5;
    write_lba(location.lba, &sector)
}

fn update_entry(location: Location, cluster: u32, size: u32) -> Result<(), Error> {
    let mut sector = [0u8; SECTOR_SIZE];
    read_lba(location.lba, &mut sector)?;
    let entry = &mut sector[location.offset..location.offset + 32];
    let (date, clock) = fat_stamp();
    entry[18..20].copy_from_slice(&date.to_le_bytes());
    entry[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
    entry[22..24].copy_from_slice(&clock.to_le_bytes());
    entry[24..26].copy_from_slice(&date.to_le_bytes());
    entry[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
    entry[28..32].copy_from_slice(&size.to_le_bytes());
    write_lba(location.lba, &sector)
}

fn next_location(mut location: Location) -> Location {
    location.offset += 32;
    if location.offset >= SECTOR_SIZE {
        location.offset = 0;
        location.lba += 1;
    }
    location
}

fn short_entry_exists(volume: &Volume, directory: u32, field: &[u8; 11]) -> Result<bool, Error> {
    let mut exists = false;
    walk_directory(volume, directory, |entry, _| {
        if entry[11] & 0x3F == ATTR_LONG_NAME || entry[11] & ATTR_VOLUME_ID != 0 {
            return Ok(true);
        }
        if &entry[..11] == field {
            exists = true;
            return Ok(false);
        }
        Ok(true)
    })?;
    Ok(exists)
}

fn alias_field(name: &str, number: u32) -> Result<([u8; 11], u8), Error> {
    let (base, extension) = match name.rfind('.') {
        Some(index) => (&name[..index], &name[index + 1..]),
        None => (name, ""),
    };
    let mut digits = 1usize;
    let mut value = number.max(1);
    while value >= 10 {
        digits += 1;
        value /= 10;
    }
    let max_base = 6usize.saturating_sub(digits.saturating_sub(1));
    let mut field = [b' '; 11];
    let mut length = 0usize;
    for byte in base.bytes() {
        if length >= max_base {
            break;
        }
        let upper = byte.to_ascii_uppercase();
        if valid_83_char(upper) && upper != b'.' {
            field[length] = upper;
            length += 1;
        }
    }
    if length == 0 {
        field[length] = b'F';
        length += 1;
    }
    field[length] = b'~';
    length += 1;
    let mut digits = [0u8; 4];
    let mut digit_count = 0usize;
    let mut value = number.max(1);
    while value > 0 && digit_count < digits.len() {
        digits[digit_count] = b'0' + (value % 10) as u8;
        value /= 10;
        digit_count += 1;
    }
    while digit_count > 0 && length < 8 {
        digit_count -= 1;
        field[length] = digits[digit_count];
        length += 1;
    }
    for (index, byte) in extension.bytes().take(3).enumerate() {
        let upper = byte.to_ascii_uppercase();
        if valid_83_char(upper) {
            field[8 + index] = upper;
        }
    }
    Ok((field, 0))
}

fn short_alias(volume: &Volume, directory: u32, name: &str) -> Result<([u8; 11], u8, bool), Error> {
    if let Ok((field, flags)) = short_name_field(name) {
        return Ok((field, flags, false));
    }
    if name.len() > 255 || !name.is_ascii() {
        return Err(Error::Unsupported);
    }
    for number in 1..1000 {
        let (field, flags) = alias_field(name, number)?;
        if !short_entry_exists(volume, directory, &field)? {
            return Ok((field, flags, true));
        }
    }
    Err(Error::Full)
}

fn lfn_checksum(field: &[u8; 11]) -> u8 {
    let mut sum = 0u8;
    for &byte in field {
        sum = sum.rotate_right(1).wrapping_add(byte);
    }
    sum
}

fn lfn_entries(name: &str, field: &[u8; 11], entries: &mut [[u8; 32]; 20]) -> Result<usize, Error> {
    if !name.is_ascii() || name.is_empty() {
        return Err(Error::Unsupported);
    }
    let bytes = name.as_bytes();
    let count = bytes.len().div_ceil(13);
    if count == 0 || count > entries.len() {
        return Err(Error::Unsupported);
    }
    let checksum = lfn_checksum(field);
    for (slot_index, slot) in entries.iter_mut().take(count).enumerate() {
        // Directory order is the highest sequence number first; its entry
        // carries the 0x40 last flag and the final chunk of the name.
        let chunk = count - 1 - slot_index;
        let sequence = chunk + 1;
        let last = chunk == count - 1;
        let mut entry = [0u8; 32];
        entry[0] = sequence as u8 | if last { 0x40 } else { 0 };
        entry[11] = ATTR_LONG_NAME;
        entry[13] = checksum;
        for (index, &offset) in LFN_CHAR_OFFSETS.iter().enumerate() {
            let position = chunk * 13 + index;
            let unit = if position < bytes.len() {
                bytes[position] as u16
            } else if position == bytes.len() {
                0u16
            } else {
                0xFFFFu16
            };
            entry[offset..offset + 2].copy_from_slice(&unit.to_le_bytes());
        }
        *slot = entry;
    }
    Ok(count)
}

fn find_free_run(
    volume: &Volume,
    directory: u32,
    count: usize,
    directory_clusters: &mut u32,
) -> Result<Location, Error> {
    let slots = volume.sectors_per_cluster as usize * SECTOR_SIZE / 32;
    if count == 0 || count > slots {
        return Err(Error::Unsupported);
    }
    let mut cluster = directory;
    let mut visited = 0u32;
    loop {
        let lba = cluster_lba(volume, cluster)?;
        let mut run = 0usize;
        let mut start = 0usize;
        for sector_index in 0..volume.sectors_per_cluster as usize {
            let mut sector = [0u8; SECTOR_SIZE];
            read_lba(lba + sector_index as u64, &mut sector)?;
            for index in 0..SECTOR_SIZE / 32 {
                let first = sector[index * 32];
                if first == 0 || first == 0xE5 {
                    if run == 0 {
                        start = sector_index * (SECTOR_SIZE / 32) + index;
                    }
                    run += 1;
                    if run == count {
                        return Ok(Location {
                            lba: lba + (start / (SECTOR_SIZE / 32)) as u64,
                            offset: (start % (SECTOR_SIZE / 32)) * 32,
                        });
                    }
                } else {
                    run = 0;
                }
            }
        }
        visited += 1;
        if visited > volume.cluster_count {
            return Err(Error::Invalid);
        }
        match next_cluster(volume, cluster)? {
            Some(next) => cluster = next,
            None => {
                if count > slots {
                    return Err(Error::Unsupported);
                }
                // A reader stops at the first 0x00 entry.  The current
                // cluster may still have unused slots but no contiguous run
                // large enough; mark those slots deleted so readers continue
                // into the appended cluster.
                let lba = cluster_lba(volume, cluster)?;
                for sector_index in 0..volume.sectors_per_cluster as u64 {
                    let mut sector = [0u8; SECTOR_SIZE];
                    read_lba(lba + sector_index, &mut sector)?;
                    let mut changed = false;
                    for index in 0..SECTOR_SIZE / 32 {
                        if sector[index * 32] == 0 {
                            sector[index * 32] = 0xE5;
                            changed = true;
                        }
                    }
                    if changed {
                        write_lba(lba + sector_index, &sector)?;
                    }
                }
                let new = allocate_cluster(volume)?;
                *directory_clusters += 1;
                zero_cluster(volume, new)?;
                set_fat_entry(volume, cluster, new)?;
                return Ok(Location {
                    lba: cluster_lba(volume, new)?,
                    offset: 0,
                });
            }
        }
    }
}

fn write_named_entry(
    volume: &Volume,
    directory: u32,
    name: &str,
    field: &[u8; 11],
    entry: &[u8; 32],
    write_lfn: bool,
    directory_clusters: &mut u32,
) -> Result<(), Error> {
    if !write_lfn {
        let location = find_free_run(volume, directory, 1, directory_clusters)?;
        return write_entry(location, entry);
    }
    let mut long_entries = [[0u8; 32]; 20];
    let count = lfn_entries(name, field, &mut long_entries)?;
    let mut location = find_free_run(volume, directory, count + 1, directory_clusters)?;
    for long_entry in long_entries.iter().take(count) {
        write_entry(location, long_entry)?;
        location = next_location(location);
    }
    write_entry(location, entry)?;
    Ok(())
}

pub fn write_file(path: &str, data: &[u8]) -> Result<Entry, Error> {
    let _transaction = TRANSACTION.lock();
    let volume = mounted()?;
    let (parent_path, name) = split_path(path)?;
    let parent = stat(&volume, parent_path)?;
    if !parent.is_dir() {
        return Err(Error::NotDirectory);
    }
    if name == "." || name == ".." {
        return Err(Error::Invalid);
    }
    let existing = find(&volume, parent.cluster, name)?;
    if let Some(found) = existing {
        if found.entry.is_dir() {
            return Err(Error::NotDirectory);
        }
        if found.entry.is_read_only() {
            return Err(Error::ReadOnly);
        }
    }
    let new_name = if existing.is_none() {
        Some(short_alias(&volume, parent.cluster, name)?)
    } else {
        None
    };

    let mut first_cluster = 0u32;
    let mut allocated = 0u32;
    let mut directory_clusters = 0u32;
    if !data.is_empty() {
        let cluster_bytes = volume.sectors_per_cluster as usize * SECTOR_SIZE;
        let mut offset = 0usize;
        let mut previous: Option<u32> = None;
        while offset < data.len() {
            let cluster = allocate_cluster(&volume)?;
            allocated += 1;
            zero_cluster(&volume, cluster)?;
            let lba = cluster_lba(&volume, cluster)?;
            for sector_index in 0..volume.sectors_per_cluster as usize {
                let start = offset + sector_index * SECTOR_SIZE;
                if start >= data.len() {
                    break;
                }
                let take = (data.len() - start).min(SECTOR_SIZE);
                let mut sector = [0u8; SECTOR_SIZE];
                sector[..take].copy_from_slice(&data[start..start + take]);
                write_lba(lba + sector_index as u64, &sector)?;
            }
            if let Some(previous) = previous {
                set_fat_entry(&volume, previous, cluster)?;
            } else {
                first_cluster = cluster;
            }
            previous = Some(cluster);
            offset += cluster_bytes;
        }
    }

    let mut freed = 0u32;
    let entry = if let Some(found) = existing {
        // Make the staged data and its FAT chain durable before the directory
        // entry starts pointing at it.  Only then is the old chain garbage.
        flush()?;
        update_entry(found.location, first_cluster, data.len() as u32)?;
        flush()?;
        if found.entry.cluster >= 2 {
            if let Ok(count) = free_chain(&volume, found.entry.cluster) {
                freed = count;
            }
        }
        Entry {
            cluster: first_cluster,
            size: data.len() as u32,
            attr: found.entry.attr,
        }
    } else {
        let (field, flags, write_lfn) = new_name.ok_or(Error::Unsupported)?;
        let entry = make_entry(field, flags, ATTR_ARCHIVE, first_cluster, data.len() as u32);
        if let Err(error) = write_named_entry(
            &volume,
            parent.cluster,
            name,
            &field,
            &entry,
            write_lfn,
            &mut directory_clusters,
        ) {
            if first_cluster >= 2 {
                let _ = free_chain(&volume, first_cluster);
            }
            return Err(error);
        }
        flush()?;
        Entry {
            cluster: first_cluster,
            size: data.len() as u32,
            attr: ATTR_ARCHIVE,
        }
    };

    let free = volume
        .free_clusters
        .saturating_sub(allocated.saturating_add(directory_clusters))
        .saturating_add(freed);
    let _ = update_fsinfo(&volume, free);
    let _ = flush();
    Ok(entry)
}

pub fn create_dir(path: &str) -> Result<Entry, Error> {
    let _transaction = TRANSACTION.lock();
    let volume = mounted()?;
    let (parent_path, name) = split_path(path)?;
    if name.is_empty() || name == "." || name == ".." {
        return Err(Error::Invalid);
    }
    let parent = stat(&volume, parent_path)?;
    if !parent.is_dir() {
        return Err(Error::NotDirectory);
    }
    if find(&volume, parent.cluster, name)?.is_some() {
        return Err(Error::Invalid);
    }
    let (field, flags, write_lfn) = short_alias(&volume, parent.cluster, name)?;
    let cluster = allocate_cluster(&volume)?;
    let mut directory_clusters = 0u32;
    if let Err(error) = zero_cluster(&volume, cluster) {
        let _ = free_chain(&volume, cluster);
        return Err(error);
    }
    let dot = make_entry(*b".          ", 0, ATTR_DIRECTORY, cluster, 0);
    let parent_cluster = if parent.cluster == volume.root_cluster {
        0
    } else {
        parent.cluster
    };
    let dotdot = make_entry(*b"..         ", 0, ATTR_DIRECTORY, parent_cluster, 0);
    let lba = cluster_lba(&volume, cluster)?;
    let mut sector = [0u8; SECTOR_SIZE];
    sector[..32].copy_from_slice(&dot);
    sector[32..64].copy_from_slice(&dotdot);
    if let Err(error) = write_lba(lba, &sector) {
        let _ = free_chain(&volume, cluster);
        return Err(error);
    }
    let entry = make_entry(field, flags, ATTR_DIRECTORY, cluster, 0);
    if let Err(error) = write_named_entry(
        &volume,
        parent.cluster,
        name,
        &field,
        &entry,
        write_lfn,
        &mut directory_clusters,
    ) {
        let _ = free_chain(&volume, cluster);
        return Err(error);
    }
    flush()?;
    let free = volume
        .free_clusters
        .saturating_sub(1u32.saturating_add(directory_clusters));
    let _ = update_fsinfo(&volume, free);
    let _ = flush();
    Ok(Entry {
        cluster,
        size: 0,
        attr: ATTR_DIRECTORY,
    })
}

pub fn remove(path: &str) -> Result<(), Error> {
    let _transaction = TRANSACTION.lock();
    let volume = mounted()?;
    let (parent_path, name) = split_path(path)?;
    let parent = stat(&volume, parent_path)?;
    if !parent.is_dir() {
        return Err(Error::NotDirectory);
    }
    let found = find(&volume, parent.cluster, name)?.ok_or(Error::NotFound)?;
    if found.entry.is_read_only() {
        return Err(Error::ReadOnly);
    }
    if found.entry.is_dir() {
        let mut has_children = false;
        let mut names = Names::new();
        walk_directory(&volume, found.entry.cluster, |entry, _| {
            if entry[11] & 0x3F == ATTR_LONG_NAME {
                names.long_entry(entry);
                return Ok(true);
            }
            let (name, length) = names.resolve(entry);
            if entry[11] & ATTR_VOLUME_ID != 0 {
                return Ok(true);
            }
            if (length == 1 && name[0] == b'.')
                || (length == 2 && name[0] == b'.' && name[1] == b'.')
            {
                return Ok(true);
            }
            has_children = true;
            Ok(false)
        })?;
        if has_children {
            return Err(Error::Invalid);
        }
    }
    for location in found.lfn_locations.iter().take(found.lfn_count) {
        delete_entry(*location)?;
    }
    delete_entry(found.location)?;
    flush()?;
    let mut freed = 0u32;
    if found.entry.cluster >= 2 {
        if let Ok(count) = free_chain(&volume, found.entry.cluster) {
            freed = count;
        }
    }
    let free = volume.free_clusters.saturating_add(freed);
    let _ = update_fsinfo(&volume, free);
    let _ = flush();
    Ok(())
}

/// Read a byte range of a file.  Returns the number of bytes copied.
pub fn read_file(path: &str, offset: u32, out: &mut [u8]) -> Result<usize, Error> {
    let volume = mounted()?;
    let entry = stat(&volume, path)?;
    if entry.is_dir() {
        return Err(Error::NotDirectory);
    }
    if offset >= entry.size || out.is_empty() {
        return Ok(0);
    }
    let cluster_bytes = volume.sectors_per_cluster as u32 * SECTOR_SIZE as u32;
    let mut skip = offset / cluster_bytes;
    let mut cluster = entry.cluster;
    while skip > 0 {
        cluster = next_cluster(&volume, cluster)?.ok_or(Error::Invalid)?;
        skip -= 1;
    }
    let mut position = offset % cluster_bytes;
    let mut remaining = (entry.size - offset).min(out.len() as u32) as usize;
    let mut copied = 0usize;
    while remaining > 0 {
        let lba = cluster_lba(&volume, cluster)?;
        for sector_index in 0..volume.sectors_per_cluster as u32 {
            let sector_start = sector_index * SECTOR_SIZE as u32;
            let sector_end = sector_start + SECTOR_SIZE as u32;
            if sector_end <= position {
                continue;
            }
            let mut sector = [0u8; SECTOR_SIZE];
            read_lba(lba + sector_index as u64, &mut sector)?;
            let within = position.saturating_sub(sector_start) as usize;
            let take = remaining.min(SECTOR_SIZE - within);
            out[copied..copied + take].copy_from_slice(&sector[within..within + take]);
            copied += take;
            remaining -= take;
            position += take as u32;
            if remaining == 0 {
                return Ok(copied);
            }
        }
        cluster = next_cluster(&volume, cluster)?.ok_or(Error::Invalid)?;
        position = 0;
    }
    Ok(copied)
}

/// Write, read back, truncate and delete a scratch file.  Exercises cluster
/// chains longer than one cluster on both 512-byte and 4 KiB clusters.
pub fn self_test() -> Result<(), Error> {
    const SIZE: usize = 8300;
    let mut data = alloc::vec![0u8; SIZE];
    for (index, byte) in data.iter_mut().enumerate() {
        *byte = ((index * 37 + 11) % 251) as u8;
    }
    write_file("/fattest.bin", &data)?;
    let mut readback = alloc::vec![0u8; SIZE];
    let count = read_file("/fattest.bin", 0, &mut readback)?;
    if count != SIZE || readback != data {
        let _ = remove("/fattest.bin");
        return Err(Error::Invalid);
    }
    let mut slice = alloc::vec![0u8; 777];
    let count = read_file("/fattest.bin", 1234, &mut slice)?;
    if count != slice.len() || slice != data[1234..1234 + 777] {
        let _ = remove("/fattest.bin");
        return Err(Error::Invalid);
    }
    let small = data[..1000].to_vec();
    write_file("/fattest.bin", &small)?;
    let mut readback = alloc::vec![0u8; 1000];
    let count = read_file("/fattest.bin", 0, &mut readback)?;
    if count != readback.len() || readback != small {
        let _ = remove("/fattest.bin");
        return Err(Error::Invalid);
    }
    remove("/fattest.bin")?;

    let long_path = "/Long Test File.txt";
    write_file(long_path, &data[..300])?;
    let mut long_readback = alloc::vec![0u8; 300];
    let count = read_file(long_path, 0, &mut long_readback)?;
    if count != long_readback.len() || long_readback != data[..300] {
        let _ = remove(long_path);
        return Err(Error::Invalid);
    }
    remove(long_path)?;

    write_file("/plain.txt", b"plain")?;
    let mut plain = [0u8; 5];
    if read_file("/plain.txt", 0, &mut plain)? != plain.len() || &plain != b"plain" {
        let _ = remove("/plain.txt");
        return Err(Error::Invalid);
    }
    remove("/plain.txt")?;

    let long_directory = "/Long Directory Name";
    create_dir(long_directory)?;
    let inner = "/Long Directory Name/Inner File.txt";
    if let Err(error) = write_file(inner, b"nested long names") {
        let _ = remove(long_directory);
        return Err(error);
    }
    let mut nested = [0u8; 17];
    if read_file(inner, 0, &mut nested)? != nested.len() || &nested != b"nested long names" {
        let _ = remove(inner);
        let _ = remove(long_directory);
        return Err(Error::Invalid);
    }
    remove(inner)?;
    remove(long_directory)?;

    for index in 0..12 {
        let name = alloc::format!("/LongName{index:02}.txt");
        if let Err(error) = write_file(&name, b"x") {
            println!("fattest: alias write {} failed: {}", index, error.message());
            for cleanup in 0..12 {
                let _ = remove(&alloc::format!("/LongName{cleanup:02}.txt"));
            }
            return Err(error);
        }
    }
    for index in 0..12 {
        let name = alloc::format!("/LongName{index:02}.txt");
        if let Err(error) = remove(&name) {
            println!(
                "fattest: alias remove {} failed: {}",
                index,
                error.message()
            );
            return Err(error);
        }
    }

    Ok(())
}
