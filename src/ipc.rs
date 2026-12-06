//! Kernel message channels and the service registry.
//!
//! Channels are fixed-size FIFOs owned by the task that created them.  Any task
//! that knows a channel id may send or receive on it; the service registry maps
//! short names to channel ids so clients can discover servers.  This is the
//! scalable boundary between isolated processes: no shared address space and
//! no direct function calls across CR3s.

use crate::sync::IrqSpinLock;

pub const MESSAGE_SIZE: usize = 256;
const MAX_CHANNELS: usize = 32;
const MAX_SERVICES: usize = 16;
const QUEUE_DEPTH: usize = 8;
const NAME_SIZE: usize = 16;

#[derive(Clone, Copy)]
struct Message {
    length: u16,
    data: [u8; MESSAGE_SIZE],
}

impl Message {
    const fn empty() -> Self {
        Self {
            length: 0,
            data: [0; MESSAGE_SIZE],
        }
    }
}

#[derive(Clone, Copy)]
struct Channel {
    id: u64,
    owner: u64,
    open: bool,
    head: usize,
    count: usize,
    messages: [Message; QUEUE_DEPTH],
}

impl Channel {
    const fn empty() -> Self {
        Self {
            id: 0,
            owner: 0,
            open: false,
            head: 0,
            count: 0,
            messages: [Message::empty(); QUEUE_DEPTH],
        }
    }
}

#[derive(Clone, Copy)]
struct Service {
    name: [u8; NAME_SIZE],
    name_len: u8,
    channel: u64,
    active: bool,
}

impl Service {
    const fn empty() -> Self {
        Self {
            name: [0; NAME_SIZE],
            name_len: 0,
            channel: 0,
            active: false,
        }
    }
}

struct Ipc {
    channels: [Channel; MAX_CHANNELS],
    services: [Service; MAX_SERVICES],
    next_id: u64,
}

impl Ipc {
    const fn new() -> Self {
        Self {
            channels: [Channel::empty(); MAX_CHANNELS],
            services: [Service::empty(); MAX_SERVICES],
            next_id: 1,
        }
    }

    fn channel(&self, id: u64) -> Option<&Channel> {
        self.channels
            .iter()
            .find(|channel| channel.open && channel.id == id)
    }

    fn channel_mut(&mut self, id: u64) -> Option<&mut Channel> {
        self.channels
            .iter_mut()
            .find(|channel| channel.open && channel.id == id)
    }

    fn remove_services(&mut self, channel: u64) {
        for service in &mut self.services {
            if service.active && service.channel == channel {
                service.active = false;
            }
        }
    }
}

static IPC: IrqSpinLock<Ipc> = IrqSpinLock::new(Ipc::new());

pub fn create(owner: u64) -> Option<u64> {
    let mut ipc = IPC.lock();
    for slot in 0..MAX_CHANNELS {
        if !ipc.channels[slot].open {
            let id = ipc.next_id;
            ipc.next_id = ipc.next_id.wrapping_add(1);
            ipc.channels[slot] = Channel {
                id,
                owner,
                open: true,
                head: 0,
                count: 0,
                messages: [Message::empty(); QUEUE_DEPTH],
            };
            return Some(id);
        }
    }
    None
}

pub fn send(id: u64, data: &[u8]) -> Result<(), &'static str> {
    if data.len() > MESSAGE_SIZE {
        return Err("message too large");
    }
    let mut ipc = IPC.lock();
    let channel = ipc.channel_mut(id).ok_or("no such channel")?;
    if channel.count == QUEUE_DEPTH {
        return Err("channel full");
    }
    let index = (channel.head + channel.count) % QUEUE_DEPTH;
    let message = &mut channel.messages[index];
    message.length = data.len() as u16;
    message.data[..data.len()].copy_from_slice(data);
    channel.count += 1;
    Ok(())
}

pub fn receive(id: u64, output: &mut [u8]) -> Result<usize, &'static str> {
    let mut ipc = IPC.lock();
    let channel = ipc.channel_mut(id).ok_or("no such channel")?;
    if channel.count == 0 {
        return Err("channel empty");
    }
    let message = &channel.messages[channel.head];
    let length = message.length as usize;
    if length > output.len() {
        return Err("receive buffer too small");
    }
    output[..length].copy_from_slice(&message.data[..length]);
    channel.head = (channel.head + 1) % QUEUE_DEPTH;
    channel.count -= 1;
    Ok(length)
}

pub fn close(id: u64, caller: u64) -> bool {
    let mut ipc = IPC.lock();
    let Some(channel) = ipc.channel_mut(id) else {
        return false;
    };
    if channel.owner != caller {
        return false;
    }
    channel.open = false;
    channel.count = 0;
    ipc.remove_services(id);
    true
}

pub fn close_owned(owner: u64) {
    let mut ipc = IPC.lock();
    for slot in 0..MAX_CHANNELS {
        if ipc.channels[slot].open && ipc.channels[slot].owner == owner {
            let id = ipc.channels[slot].id;
            ipc.channels[slot].open = false;
            ipc.channels[slot].count = 0;
            ipc.remove_services(id);
        }
    }
}

pub fn register(name: &[u8], channel: u64) -> bool {
    if name.is_empty() || name.len() >= NAME_SIZE {
        return false;
    }
    let mut ipc = IPC.lock();
    if ipc.channel(channel).is_none() {
        return false;
    }
    let mut slot = None;
    for index in 0..MAX_SERVICES {
        if ipc.services[index].active
            && ipc.services[index].name[..ipc.services[index].name_len as usize] == *name
        {
            slot = Some(index);
            break;
        }
        if !ipc.services[index].active && slot.is_none() {
            slot = Some(index);
        }
    }
    let Some(index) = slot else {
        return false;
    };
    let service = &mut ipc.services[index];
    service.active = true;
    service.name = [0; NAME_SIZE];
    service.name[..name.len()].copy_from_slice(name);
    service.name_len = name.len() as u8;
    service.channel = channel;
    true
}

pub fn lookup(name: &[u8]) -> Option<u64> {
    if name.is_empty() || name.len() >= NAME_SIZE {
        return None;
    }
    let ipc = IPC.lock();
    for service in &ipc.services {
        if service.active
            && &service.name[..service.name_len as usize] == name
            && ipc.channel(service.channel).is_some()
        {
            return Some(service.channel);
        }
    }
    None
}

pub fn self_test() -> bool {
    let owner = 0xFFFF_FFFF;
    let Some(id) = create(owner) else {
        return false;
    };
    if !register(b"ipc-selftest", id) {
        let _ = close(id, owner);
        return false;
    }
    if lookup(b"ipc-selftest") != Some(id) {
        let _ = close(id, owner);
        return false;
    }
    if send(id, b"ping").is_err() {
        let _ = close(id, owner);
        return false;
    }
    let mut buffer = [0u8; 16];
    let read = receive(id, &mut buffer) == Ok(4) && &buffer[..4] == b"ping";
    let close_ok = close(id, owner);
    let gone = lookup(b"ipc-selftest").is_none();
    read && close_ok && gone
}
