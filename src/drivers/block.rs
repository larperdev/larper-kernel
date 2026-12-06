//! Selects the persistent block device: USB mass storage first, then AHCI.

use crate::drivers::{ahci, xhci};
use crate::sync::SpinLock;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Usb,
    Ahci,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Usb => "usb",
            Self::Ahci => "ahci",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Info {
    pub backend: Backend,
    pub sectors: u64,
    pub model: [u8; 40],
}

static STATE: SpinLock<Option<Backend>> = SpinLock::new(None);

fn select() -> Option<Backend> {
    let mut state = STATE.lock();
    if let Some(backend) = *state {
        return Some(backend);
    }
    let backend = if xhci::probe().is_some() {
        Backend::Usb
    } else if ahci::probe().is_some() {
        Backend::Ahci
    } else {
        return None;
    };
    *state = Some(backend);
    Some(backend)
}

pub fn info() -> Option<Info> {
    match select()? {
        Backend::Usb => {
            let device = xhci::probe()?;
            let mut model = [b' '; 40];
            model[..24].copy_from_slice(&device.model);
            Some(Info {
                backend: Backend::Usb,
                sectors: device.sectors,
                model,
            })
        }
        Backend::Ahci => {
            let device = ahci::probe()?;
            Some(Info {
                backend: Backend::Ahci,
                sectors: device.sectors,
                model: ahci::model_string(&device.model),
            })
        }
    }
}

pub fn read_sectors(lba: u64, count: u16, destination: &mut [u8]) -> bool {
    match select() {
        Some(Backend::Usb) => xhci::read_sectors(lba, count, destination),
        Some(Backend::Ahci) => ahci::read_sectors(lba, count, destination),
        None => false,
    }
}

pub fn write_sectors(lba: u64, count: u16, source: &[u8]) -> bool {
    match select() {
        Some(Backend::Usb) => xhci::write_sectors(lba, count, source),
        Some(Backend::Ahci) => ahci::write_sectors(lba, count, source),
        None => false,
    }
}

/// Flush the device write cache after a metadata commit.
pub fn flush() -> bool {
    match select() {
        Some(Backend::Usb) => xhci::flush(),
        Some(Backend::Ahci) => ahci::flush(),
        None => false,
    }
}
