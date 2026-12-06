//! Polled xHCI host controller driver with USB mass-storage (BOT/SCSI).
//!
//! The controller is reset from scratch, one connected port is addressed, and
//! its EP0 is used to read descriptors.  Bulk endpoints carry the Bulk-Only
//! Transport CBW/data/CSW sequence.  No interrupts are used.

use core::ptr;

use crate::drivers::pci;
use crate::memory::paging;
use crate::sync::{SpinLock, SyncUnsafeCell};

const SECTOR_SIZE: usize = 512;
const EVENT_RING_SIZE: usize = 4096;
const MMIO_BASE: u64 = 0xFFFF_C000_0000_0000;
const MMIO_SIZE: usize = 0x1_0000;

const CAPLENGTH: usize = 0x00;
const HCSPARAMS1: usize = 0x04;
const HCCPARAMS1: usize = 0x10;
const DBOFF: usize = 0x14;
const RTSOFF: usize = 0x18;

const USBCMD: usize = 0x00;
const USBSTS: usize = 0x04;
const CRCR: usize = 0x18;
const DCBAAP: usize = 0x30;
const CONFIG: usize = 0x38;
const PORT_BASE: usize = 0x400;
const PORT_STRIDE: usize = 0x10;

const USBCMD_RS: u32 = 1 << 0;
const USBCMD_HCRST: u32 = 1 << 1;
const USBSTS_HCH: u32 = 1 << 0;
const USBSTS_CNR: u32 = 1 << 11;

const PORTSC_CCS: u32 = 1 << 0;
const PORTSC_PR: u32 = 1 << 4;
const PORTSC_PP: u32 = 1 << 9;
const PORTSC_CSC: u32 = 1 << 17;
const PORTSC_PEC: u32 = 1 << 18;
const PORTSC_WRC: u32 = 1 << 19;
const PORTSC_OCC: u32 = 1 << 20;
const PORTSC_PRC: u32 = 1 << 21;
const PORTSC_PLC: u32 = 1 << 22;
const PORTSC_CEC: u32 = 1 << 23;

const TRB_LINK: u32 = 6;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_NORMAL: u32 = 1;
const CR_ENABLE_SLOT: u32 = 9;
const CR_DISABLE_SLOT: u32 = 10;
const CR_ADDRESS_DEVICE: u32 = 11;
const CR_CONFIGURE_ENDPOINT: u32 = 12;
const CR_EVALUATE_CONTEXT: u32 = 13;
const ER_TRANSFER: u32 = 32;
const ER_COMMAND_COMPLETE: u32 = 33;

const TRB_C: u32 = 1 << 0;
const TRB_CH: u32 = 1 << 4;
const TRB_IOC: u32 = 1 << 5;
const TRB_IDT: u32 = 1 << 6;
const TRB_DIR: u32 = 1 << 16;
const TRB_TC: u32 = 1 << 1;

const CC_SUCCESS: u8 = 1;
const CC_SHORT_PACKET: u8 = 13;

const DEBUG: bool = true;
const TRACE_IO: bool = false;
const TRACE_RINGS: bool = false;
const COMMAND_TIMEOUT_MS: u64 = 3000;
const CONTROL_TIMEOUT_MS: u64 = 3000;
const BULK_TIMEOUT_MS: u64 = 15000;

macro_rules! xlog {
    ($($arg:tt)*) => {
        if DEBUG {
            // Driver diagnostics go to the serial log only.  The desktop owns
            // the framebuffer, and console output here would paint over it.
            crate::console::emergency_print(format_args!("xhci: {}\n", format_args!($($arg)*)));
        }
    };
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Trb {
    parameter: u64,
    status: u32,
    control: u32,
}

impl Trb {
    const fn zero() -> Self {
        Self {
            parameter: 0,
            status: 0,
            control: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct Ring {
    index: usize,
    cycle: bool,
}

impl Ring {
    const fn new() -> Self {
        Self {
            index: 0,
            cycle: true,
        }
    }
}

#[repr(align(4096))]
struct Dma {
    dcbaa: [u64; 64],
    command_ring: [Trb; 256],
    event_ring: [Trb; EVENT_RING_SIZE],
    erst: [u64; 8],
    input_context: [u32; 288],
    device_context: [u32; 256],
    ep0_ring: [Trb; 256],
    bulk_in_ring: [Trb; 256],
    bulk_out_ring: [Trb; 256],
    data: [u8; 65536],
    cbw: [u8; 64],
    csw: [u8; 64],
}

static DMA: SyncUnsafeCell<Dma> = SyncUnsafeCell::new(Dma {
    dcbaa: [0; 64],
    command_ring: [Trb::zero(); 256],
    event_ring: [Trb::zero(); EVENT_RING_SIZE],
    erst: [0; 8],
    input_context: [0; 288],
    device_context: [0; 256],
    ep0_ring: [Trb::zero(); 256],
    bulk_in_ring: [Trb::zero(); 256],
    bulk_out_ring: [Trb::zero(); 256],
    data: [0; 65536],
    cbw: [0; 64],
    csw: [0; 64],
});

struct Controller {
    mmio_phys: u64,
    runtime: usize,
    doorbell: usize,
    ports: usize,
    max_slots: u8,
    command: Ring,
    event_index: usize,
    event_cycle: bool,
    ep0: Ring,
    bulk_in: Ring,
    bulk_out: Ring,
    slot: u8,
    port: u8,
    speed: u8,
    ep0_max_packet: u16,
    bulk_in_dci: u8,
    bulk_out_dci: u8,
    bulk_in_max: u16,
    bulk_out_max: u16,
    sectors: u64,
    block_size: u32,
    tag: u32,
    model: [u8; 24],
    failed: bool,
    last_event_index: usize,
    last_event_cycle: bool,
    last_event_kind: u8,
    last_event_code: u8,
    expected_trb: u64,
}

#[derive(Clone, Copy)]
pub struct DiskInfo {
    pub sectors: u64,
    pub model: [u8; 24],
    pub port: u8,
    pub speed: u8,
}

#[derive(Clone, Copy)]
struct Event {
    parameter: u64,
    status: u32,
    control: u32,
}

impl Event {
    fn kind(&self) -> u32 {
        (self.control >> 10) & 0x3F
    }

    fn code(&self) -> u8 {
        (self.status >> 24) as u8
    }

    fn slot(&self) -> u8 {
        (self.control >> 24) as u8
    }

    fn endpoint(&self) -> u8 {
        ((self.control >> 16) & 0x1F) as u8
    }

    fn residual(&self) -> u32 {
        self.status & 0x00FF_FFFF
    }
}

static CONTROLLER: SpinLock<Option<Controller>> = SpinLock::new(None);

#[inline]
unsafe fn read32(address: usize) -> u32 {
    ptr::read_volatile(address as *const u32)
}

#[inline]
unsafe fn write32(address: usize, value: u32) {
    ptr::write_volatile(address as *mut u32, value);
}

#[inline]
unsafe fn write64(address: usize, value: u64) {
    write32(address, value as u32);
    write32(address + 4, (value >> 32) as u32);
}

fn dma_data() -> &'static mut Dma {
    unsafe { &mut *DMA.get() }
}

fn dma_phys<T>(pointer: *const T) -> u64 {
    pointer as u64
}

fn ensure_mmio(physical: u64) -> Option<usize> {
    let mut offset = 0usize;
    while offset < MMIO_SIZE {
        let virt = MMIO_BASE + offset as u64;
        let phys = physical + offset as u64;
        if paging::translate(virt) != Some(phys) {
            paging::map_page(virt, phys, true).ok()?;
        }
        offset += paging::PAGE_SIZE as usize;
    }
    if paging::translate(MMIO_BASE) == Some(physical) {
        Some(MMIO_BASE as usize)
    } else {
        None
    }
}

fn wait_ms(milliseconds: u64) {
    let start = crate::arch::cpu::tsc_ms();
    while crate::arch::cpu::tsc_ms().wrapping_sub(start) < milliseconds {
        core::hint::spin_loop();
    }
}

fn wait_until(mut condition: impl FnMut() -> bool, milliseconds: u64) -> bool {
    let start = crate::arch::cpu::tsc_ms();
    loop {
        if condition() {
            return true;
        }
        if crate::arch::cpu::tsc_ms().wrapping_sub(start) >= milliseconds {
            return false;
        }
        core::hint::spin_loop();
    }
}

fn write_link(ring: *mut Trb, cycle: bool) {
    let base = ring as u64;
    unsafe {
        let link = &mut *ring.add(255);
        link.parameter = base;
        link.status = 0;
        link.control = (TRB_LINK << 10) | TRB_TC | if cycle { TRB_C } else { 0 };
    }
}

fn reset_ring(ring: *mut Trb, state: &mut Ring) {
    unsafe {
        ptr::write_bytes(ring, 0, 256);
    }
    write_link(ring, true);
    state.index = 0;
    state.cycle = true;
}

fn reserve(ring: *mut Trb, state: &mut Ring, count: usize) -> Result<usize, &'static str> {
    if count == 0 || count > 255 {
        return Err("invalid ring reservation");
    }
    if state.index + count > 255 {
        if TRACE_RINGS {
            xlog!(
                "ring {:#x} wrap, cycle {} -> {}",
                ring as usize,
                state.cycle,
                !state.cycle
            );
        }
        write_link(ring, state.cycle);
        state.index = 0;
        state.cycle = !state.cycle;
    }
    let start = state.index;
    state.index += count;
    Ok(start)
}

fn write_trb(
    ring: *mut Trb,
    index: usize,
    cycle: bool,
    parameter: u64,
    status: u32,
    control: u32,
) -> u64 {
    unsafe {
        let trb = &mut *ring.add(index);
        trb.parameter = parameter;
        trb.status = status;
        trb.control = control | if cycle { TRB_C } else { 0 };
    }
    ring as u64 + (index * 16) as u64
}

impl Controller {
    fn pop_event(&mut self) -> Option<Event> {
        let dma = dma_data();
        let index = self.event_index;
        let trb = &dma.event_ring[index];
        let parameter = unsafe { ptr::read_volatile(&trb.parameter) };
        let status = unsafe { ptr::read_volatile(&trb.status) };
        let control = unsafe { ptr::read_volatile(&trb.control) };
        if (control & TRB_C != 0) != self.event_cycle {
            return None;
        }
        self.last_event_index = index;
        self.last_event_cycle = self.event_cycle;
        self.last_event_kind = ((control >> 10) & 0x3F) as u8;
        self.last_event_code = (status >> 24) as u8;
        if TRACE_IO && (self.last_event_code == 0 || self.last_event_kind == 0) {
            xlog!(
                "invalid event idx {} cycle {} kind {} code {} param {:#x} control {:#x}",
                index,
                self.event_cycle,
                self.last_event_kind,
                self.last_event_code,
                parameter,
                control
            );
        }
        self.event_index += 1;
        if self.event_index == EVENT_RING_SIZE {
            self.event_index = 0;
            self.event_cycle = !self.event_cycle;
            if TRACE_RINGS {
                xlog!("event ring wrap, cycle now {}", self.event_cycle);
            }
        }
        let erdp = dma_phys(&dma.event_ring[self.event_index]);
        unsafe {
            write64(self.runtime + 0x20 + 0x18, erdp | 8);
        }
        Some(Event {
            parameter,
            status,
            control,
        })
    }

    fn wait_event(
        &mut self,
        mut accept: impl FnMut(&Event) -> bool,
        milliseconds: u64,
    ) -> Result<Event, &'static str> {
        let start = crate::arch::cpu::tsc_ms();
        loop {
            while let Some(event) = self.pop_event() {
                if accept(&event) {
                    return Ok(event);
                }
            }
            if crate::arch::cpu::tsc_ms().wrapping_sub(start) >= milliseconds {
                let dma = dma_data();
                xlog!(
                    "event timeout: idx {} cycle {} last {} cycle {} kind {} code {} expected {:#x}",
                    self.event_index,
                    self.event_cycle,
                    self.last_event_index,
                    self.last_event_cycle,
                    self.last_event_kind,
                    self.last_event_code,
                    self.expected_trb
                );
                let ep0 = 8usize;
                let in_base = self.bulk_in_dci as usize * 8;
                let out_base = self.bulk_out_dci as usize * 8;
                xlog!(
                    "  producer ep0 {} {} in {} {} out {} {}",
                    self.ep0.index,
                    self.ep0.cycle,
                    self.bulk_in.index,
                    self.bulk_in.cycle,
                    self.bulk_out.index,
                    self.bulk_out.cycle
                );
                xlog!(
                    "  ep0 state {} deq {:08x}{:08x}",
                    dma.device_context[ep0] & 7,
                    dma.device_context[ep0 + 3],
                    dma.device_context[ep0 + 2]
                );
                if self.bulk_in_dci != 0 {
                    xlog!(
                        "  in state {} deq {:08x}{:08x}",
                        dma.device_context[in_base] & 7,
                        dma.device_context[in_base + 3],
                        dma.device_context[in_base + 2]
                    );
                }
                if self.bulk_out_dci != 0 {
                    xlog!(
                        "  out state {} deq {:08x}{:08x}",
                        dma.device_context[out_base] & 7,
                        dma.device_context[out_base + 3],
                        dma.device_context[out_base + 2]
                    );
                }
                if TRACE_IO {
                    for offset in 0..8 {
                        let index = (self.event_index + offset) % EVENT_RING_SIZE;
                        let trb = &dma.event_ring[index];
                        let control = unsafe { ptr::read_volatile(&trb.control) };
                        let status = unsafe { ptr::read_volatile(&trb.status) };
                        xlog!(
                            "  ev[{}] cycle {} kind {} code {} param {:#x}",
                            index,
                            control & 1,
                            (control >> 10) & 0x3F,
                            (status >> 24) & 0xFF,
                            unsafe { ptr::read_volatile(&trb.parameter) }
                        );
                    }
                }
                return Err("event timeout");
            }
            core::hint::spin_loop();
        }
    }

    fn wait_command(&mut self) -> Result<Event, &'static str> {
        let event = self.wait_event(
            |event| event.kind() == ER_COMMAND_COMPLETE,
            COMMAND_TIMEOUT_MS,
        )?;
        if event.code() != CC_SUCCESS {
            xlog!("command completion code {}", event.code());
            return Err("command failed");
        }
        Ok(event)
    }

    fn enqueue_command(&mut self, parameter: u64, control: u32) -> Result<u64, &'static str> {
        let dma = dma_data();
        let ring = dma.command_ring.as_mut_ptr();
        let index = reserve(ring, &mut self.command, 1)?;
        let address = write_trb(ring, index, self.command.cycle, parameter, 0, control);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        unsafe {
            write32(self.doorbell, 0);
        }
        Ok(address)
    }

    fn disable_slot(&mut self, slot: u8) -> Result<(), &'static str> {
        self.enqueue_command(0, (CR_DISABLE_SLOT << 10) | ((slot as u32) << 24))?;
        self.wait_command()?;
        let dma = dma_data();
        if (slot as usize) < dma.dcbaa.len() {
            dma.dcbaa[slot as usize] = 0;
        }
        Ok(())
    }

    fn enable_slot(&mut self) -> Result<u8, &'static str> {
        self.enqueue_command(0, CR_ENABLE_SLOT << 10)?;
        let event = self.wait_command()?;
        let slot = event.slot();
        if slot == 0 || slot > self.max_slots {
            return Err("invalid slot id");
        }
        xlog!("enabled slot {}", slot);
        Ok(slot)
    }

    fn address_device(
        &mut self,
        slot: u8,
        port: u8,
        speed: u8,
        max_packet: u16,
    ) -> Result<(), &'static str> {
        let dma = dma_data();
        unsafe {
            ptr::write_bytes(dma.input_context.as_mut_ptr(), 0, dma.input_context.len());
        }
        let input = &mut dma.input_context;
        input[0] = 0;
        input[1] = 0x3;
        input[8] = ((speed as u32) << 20) | (1 << 27);
        input[9] = (port as u32) << 16;
        let ep0 = 8 + 8;
        input[ep0] = 0;
        input[ep0 + 1] = (3 << 1) | (4 << 3) | ((max_packet as u32) << 16);
        let ring = dma_phys(dma.ep0_ring.as_ptr());
        input[ep0 + 2] = ring as u32 | 1;
        input[ep0 + 3] = (ring >> 32) as u32;
        input[ep0 + 4] = 8;
        let input_phys = dma_phys(dma.input_context.as_ptr());
        self.enqueue_command(
            input_phys,
            (CR_ADDRESS_DEVICE << 10) | ((slot as u32) << 24),
        )?;
        let event = self.wait_command()?;
        let dma = dma_data();
        xlog!(
            "address slot {} -> code {} ep0 state {} deq {:#x}{:08x}",
            slot,
            event.code(),
            dma.device_context[8] & 7,
            dma.device_context[11],
            dma.device_context[10]
        );
        Ok(())
    }

    fn evaluate_ep0(&mut self, slot: u8, max_packet: u16) -> Result<(), &'static str> {
        let dma = dma_data();
        unsafe {
            ptr::write_bytes(dma.input_context.as_mut_ptr(), 0, dma.input_context.len());
        }
        let input = &mut dma.input_context;
        input[1] = 0x3;
        input[8..12].copy_from_slice(&dma.device_context[..4]);
        input[8] = (input[8] & !(0x1F << 27)) | (1 << 27);
        let ep0 = 8 + 8;
        input[ep0..ep0 + 5].copy_from_slice(&dma.device_context[8..13]);
        input[ep0 + 1] = (input[ep0 + 1] & !0xFFFF_0000) | ((max_packet as u32) << 16);
        let input_phys = dma_phys(dma.input_context.as_ptr());
        self.enqueue_command(
            input_phys,
            (CR_EVALUATE_CONTEXT << 10) | ((slot as u32) << 24),
        )?;
        self.wait_command()?;
        self.ep0_max_packet = max_packet;
        Ok(())
    }

    fn control_in(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        length: u16,
    ) -> Result<usize, &'static str> {
        if length as usize > dma_data().data.len() {
            return Err("control transfer too large");
        }
        let dma = dma_data();
        let ring = dma.ep0_ring.as_mut_ptr();
        let start = reserve(ring, &mut self.ep0, 3)?;
        let setup = (request_type as u64)
            | ((request as u64) << 8)
            | ((value as u64) << 16)
            | ((index as u64) << 32)
            | ((length as u64) << 48);
        let buffer = dma_phys(dma.data.as_ptr());
        let cycle = self.ep0.cycle;
        write_trb(
            ring,
            start,
            cycle,
            setup,
            8,
            (TRB_SETUP << 10) | TRB_IDT | TRB_CH | (3 << 16),
        );
        write_trb(
            ring,
            start + 1,
            cycle,
            buffer,
            length as u32,
            (TRB_DATA << 10) | TRB_CH | TRB_DIR,
        );
        let status = write_trb(ring, start + 2, cycle, 0, 0, (TRB_STATUS << 10) | TRB_IOC);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        unsafe {
            write32(self.doorbell + self.slot as usize * 4, 1);
        }
        let slot = self.slot;
        self.expected_trb = status;
        if TRACE_IO {
            xlog!(
                "control ep0 ring index {} cycle {} status trb {:#x}",
                self.ep0.index,
                self.ep0.cycle,
                status
            );
        }
        let event = self.wait_event(
            |event| {
                if TRACE_IO && event.kind() == ER_TRANSFER {
                    xlog!(
                        "transfer event slot {} ep {} code {} residual {} trb {:#x}",
                        event.slot(),
                        event.endpoint(),
                        event.code(),
                        event.residual(),
                        event.parameter
                    );
                }
                event.kind() == ER_TRANSFER
                    && event.slot() == slot
                    && event.endpoint() == 1
                    && event.parameter == status
            },
            CONTROL_TIMEOUT_MS,
        )?;
        let code = event.code();
        if code != CC_SUCCESS && code != CC_SHORT_PACKET {
            xlog!("control transfer failed with code {}", code);
            return Err("control transfer failed");
        }
        Ok(length as usize - event.residual() as usize)
    }

    fn read_descriptor(&mut self, kind: u8, length: u16) -> Result<usize, &'static str> {
        self.control_in(0x80, 6, (kind as u16) << 8, 0, length)
    }

    fn configure_endpoints(
        &mut self,
        in_dci: u8,
        out_dci: u8,
        in_max: u16,
        out_max: u16,
    ) -> Result<(), &'static str> {
        if in_dci == 0 || out_dci == 0 || in_dci == out_dci {
            return Err("invalid bulk endpoint ids");
        }
        let max_dci = in_dci.max(out_dci);
        let dma = dma_data();
        reset_ring(dma.bulk_in_ring.as_mut_ptr(), &mut self.bulk_in);
        reset_ring(dma.bulk_out_ring.as_mut_ptr(), &mut self.bulk_out);
        let in_ring = dma_phys(dma.bulk_in_ring.as_ptr());
        let out_ring = dma_phys(dma.bulk_out_ring.as_ptr());
        unsafe {
            ptr::write_bytes(dma.input_context.as_mut_ptr(), 0, dma.input_context.len());
        }
        let input = &mut dma.input_context;
        input[1] = 1 | (1 << in_dci) | (1 << out_dci);
        input[8..12].copy_from_slice(&dma.device_context[..4]);
        input[8] = (input[8] & !(0x1F << 27)) | ((max_dci as u32) << 27);
        for (dci, maximum, direction_in, ring) in [
            (out_dci, out_max, false, out_ring),
            (in_dci, in_max, true, in_ring),
        ] {
            let base = 8 + dci as usize * 8;
            input[base] = 0;
            input[base + 1] =
                (3 << 1) | ((if direction_in { 6 } else { 2 }) << 3) | ((maximum as u32) << 16);
            input[base + 2] = (ring as u32) | 1;
            input[base + 3] = (ring >> 32) as u32;
            input[base + 4] = 512;
        }
        let input_phys = dma_phys(dma.input_context.as_ptr());
        self.enqueue_command(
            input_phys,
            (CR_CONFIGURE_ENDPOINT << 10) | ((self.slot as u32) << 24),
        )?;
        self.wait_command()?;
        self.bulk_in_dci = in_dci;
        self.bulk_out_dci = out_dci;
        self.bulk_in_max = in_max;
        self.bulk_out_max = out_max;
        Ok(())
    }

    fn bulk_transfer(
        &mut self,
        dci: u8,
        buffer: u64,
        length: usize,
        in_direction: bool,
    ) -> Result<usize, &'static str> {
        if length == 0 || length > 65536 || dci == 0 {
            return Err("invalid bulk transfer");
        }
        let address = {
            let dma = dma_data();
            let ring = if in_direction {
                dma.bulk_in_ring.as_mut_ptr()
            } else {
                dma.bulk_out_ring.as_mut_ptr()
            };
            let state = if in_direction {
                &mut self.bulk_in
            } else {
                &mut self.bulk_out
            };
            let index = reserve(ring, state, 1)?;
            let cycle = state.cycle;
            write_trb(
                ring,
                index,
                cycle,
                buffer,
                length as u32,
                (TRB_NORMAL << 10) | TRB_IOC,
            )
        };
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        let slot = self.slot;
        unsafe {
            write32(self.doorbell + slot as usize * 4, dci as u32);
        }
        self.expected_trb = address;
        let event = self.wait_event(
            |event| {
                if TRACE_IO && event.kind() == ER_TRANSFER {
                    xlog!(
                        "bulk event slot {} ep {} code {} residual {} trb {:#x}",
                        event.slot(),
                        event.endpoint(),
                        event.code(),
                        event.residual(),
                        event.parameter
                    );
                }
                event.kind() == ER_TRANSFER
                    && event.slot() == slot
                    && event.endpoint() == dci
                    && event.parameter == address
            },
            BULK_TIMEOUT_MS,
        )?;
        let code = event.code();
        if code != CC_SUCCESS && code != CC_SHORT_PACKET {
            xlog!("bulk transfer failed with code {}", code);
            return Err("bulk transfer failed");
        }
        Ok(length - event.residual() as usize)
    }

    fn bot_command(
        &mut self,
        cdb: &[u8; 10],
        data_length: usize,
        data_in: bool,
    ) -> Result<usize, &'static str> {
        if self.bulk_in_dci == 0 || self.bulk_out_dci == 0 {
            return Err("bulk endpoints are not configured");
        }
        let tag = self.tag;
        self.tag = self.tag.wrapping_add(1);
        let (cbw_phys, data_phys, csw_phys) = {
            let dma = dma_data();
            let cbw = &mut dma.cbw;
            cbw[..31].fill(0);
            cbw[0..4].copy_from_slice(&0x4342_5355u32.to_le_bytes());
            cbw[4..8].copy_from_slice(&tag.to_le_bytes());
            cbw[8..12].copy_from_slice(&(data_length as u32).to_le_bytes());
            cbw[12] = if data_in { 0x80 } else { 0 };
            cbw[13] = 0;
            cbw[14] = 10;
            cbw[15..25].copy_from_slice(cdb);
            (
                dma_phys(dma.cbw.as_ptr()),
                dma_phys(dma.data.as_ptr()),
                dma_phys(dma.csw.as_ptr()),
            )
        };
        self.bulk_transfer(self.bulk_out_dci, cbw_phys, 31, false)?;
        if data_length != 0 {
            let dci = if data_in {
                self.bulk_in_dci
            } else {
                self.bulk_out_dci
            };
            self.bulk_transfer(dci, data_phys, data_length, data_in)?;
        }
        let count = self.bulk_transfer(self.bulk_in_dci, csw_phys, 13, true)?;
        if count != 13 {
            return Err("short command status");
        }
        let (signature, received_tag, residue, status) = {
            let dma = dma_data();
            let csw = &dma.csw;
            (
                u32::from_le_bytes([csw[0], csw[1], csw[2], csw[3]]),
                u32::from_le_bytes([csw[4], csw[5], csw[6], csw[7]]),
                u32::from_le_bytes([csw[8], csw[9], csw[10], csw[11]]),
                csw[12],
            )
        };
        if signature != 0x5342_5355 || received_tag != tag {
            xlog!(
                "invalid CSW signature {:#x} tag {:#x} (want {:#x})",
                signature,
                received_tag,
                tag
            );
            return Err("invalid command status");
        }
        if status != 0 {
            xlog!("SCSI status {}", status);
            return Err("SCSI command failed");
        }
        Ok(residue as usize)
    }

    fn scsi_read(&mut self, lba: u32, blocks: u16) -> Result<usize, &'static str> {
        if blocks == 0 {
            return Err("empty read");
        }
        let mut cdb = [0u8; 10];
        cdb[0] = 0x28;
        cdb[2..6].copy_from_slice(&lba.to_be_bytes());
        cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
        self.bot_command(&cdb, blocks as usize * 512, true)
    }

    fn scsi_write(&mut self, lba: u32, blocks: u16) -> Result<usize, &'static str> {
        if blocks == 0 {
            return Err("empty write");
        }
        let mut cdb = [0u8; 10];
        cdb[0] = 0x2A;
        cdb[2..6].copy_from_slice(&lba.to_be_bytes());
        cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
        self.bot_command(&cdb, blocks as usize * 512, false)
    }

    fn scsi_flush(&mut self) -> Result<(), &'static str> {
        let mut cdb = [0u8; 10];
        cdb[0] = 0x35;
        self.bot_command(&cdb, 0, false).map(|_| ())
    }

    fn test_unit_ready(&mut self) -> Result<(), &'static str> {
        let cdb = [0u8; 10];
        self.bot_command(&cdb, 0, false).map(|_| ())
    }

    fn inquiry(&mut self) -> Result<(), &'static str> {
        let mut cdb = [0u8; 10];
        cdb[0] = 0x12;
        cdb[4] = 36;
        let residue = self.bot_command(&cdb, 36, true)?;
        if residue > 36 {
            return Err("invalid inquiry residue");
        }
        let dma = dma_data();
        for index in 0..24 {
            let byte = if index < 8 {
                dma.data[8 + index]
            } else {
                dma.data[16 + index - 8]
            };
            self.model[index] = if (0x20..0x7F).contains(&byte) {
                byte
            } else {
                b' '
            };
        }
        Ok(())
    }

    fn read_capacity(&mut self) -> Result<(), &'static str> {
        let mut cdb = [0u8; 10];
        cdb[0] = 0x25;
        let residue = self.bot_command(&cdb, 8, true)?;
        if residue != 0 {
            return Err("short capacity response");
        }
        let dma = dma_data();
        let last_lba = u32::from_be_bytes([dma.data[0], dma.data[1], dma.data[2], dma.data[3]]);
        let block_size = u32::from_be_bytes([dma.data[4], dma.data[5], dma.data[6], dma.data[7]]);
        if block_size != 512 {
            xlog!("unsupported logical block size {}", block_size);
            return Err("unsupported block size");
        }
        self.block_size = block_size;
        self.sectors = last_lba as u64 + 1;
        xlog!(
            "capacity {} sectors of {} bytes",
            self.sectors,
            self.block_size
        );
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Endpoints {
    in_address: u8,
    out_address: u8,
    in_max: u16,
    out_max: u16,
}

fn endpoint_dci(address: u8) -> u8 {
    let number = address & 0x0F;
    (number << 1) | if address & 0x80 != 0 { 1 } else { 0 }
}

fn mass_storage_endpoints(length: usize) -> Option<Endpoints> {
    let dma = dma_data();
    let data = &dma.data[..length.min(dma.data.len())];
    let mut offset = 0usize;
    let mut storage_interface = false;
    let mut endpoints = Endpoints {
        in_address: 0,
        out_address: 0,
        in_max: 0,
        out_max: 0,
    };
    while offset + 2 <= data.len() {
        let descriptor_length = data[offset] as usize;
        if descriptor_length < 2 || offset + descriptor_length > data.len() {
            break;
        }
        match data[offset + 1] {
            0x04 => {
                storage_interface = descriptor_length >= 8
                    && data[offset + 5] == 0x08
                    && data[offset + 6] == 0x06
                    && data[offset + 7] == 0x50;
            }
            0x05 if storage_interface && descriptor_length >= 7 => {
                let address = data[offset + 2];
                let attributes = data[offset + 3];
                if attributes & 0x03 != 0x02 {
                    offset += descriptor_length;
                    continue;
                }
                let maximum = u16::from_le_bytes([data[offset + 4], data[offset + 5]]) & 0x07FF;
                if address & 0x80 != 0 {
                    if endpoints.in_address == 0 {
                        endpoints.in_address = address;
                        endpoints.in_max = maximum;
                    }
                } else if endpoints.out_address == 0 {
                    endpoints.out_address = address;
                    endpoints.out_max = maximum;
                }
            }
            _ => {}
        }
        offset += descriptor_length;
    }
    if endpoints.in_address != 0
        && endpoints.out_address != 0
        && endpoints.in_max != 0
        && endpoints.out_max != 0
    {
        Some(endpoints)
    } else {
        None
    }
}

fn descriptor_copy(destination: &mut [u8], length: usize) {
    let dma = dma_data();
    let count = length.min(destination.len()).min(dma.data.len());
    destination[..count].copy_from_slice(&dma.data[..count]);
}

fn initial_max_packet(speed: u8) -> u16 {
    match speed {
        1 | 2 => 8,
        3 => 64,
        4 | 5 => 512,
        _ => 64,
    }
}

fn legacy_handoff(mmio: usize, hccparams1: u32) {
    let mut offset = ((hccparams1 >> 16) & 0xFFFF) as usize;
    let mut guard = 0;
    while offset != 0 && guard < 32 {
        guard += 1;
        let value = unsafe { read32(mmio + offset) };
        let id = value & 0xFF;
        let next = ((value >> 8) & 0xFF) as usize;
        if id == 1 {
            let mut legsup = value;
            if legsup & (1 << 16) != 0 {
                legsup |= 1 << 24;
                unsafe {
                    write32(mmio + offset, legsup);
                }
                if !wait_until(|| unsafe { read32(mmio + offset) } & (1 << 16) == 0, 1000) {
                    xlog!("BIOS did not release xHCI ownership");
                }
            }
            unsafe {
                write32(mmio + offset, legsup & !(1 << 16));
            }
            break;
        }
        if next == 0 {
            break;
        }
        offset = next;
    }
}

fn reset_controller(mmio: usize) -> Result<(), &'static str> {
    let caplength = unsafe { ptr::read_volatile((mmio + CAPLENGTH) as *const u8) } as usize;
    let op = mmio + caplength;
    unsafe {
        let mut command = read32(op + USBCMD);
        if command & USBCMD_RS != 0 {
            command &= !USBCMD_RS;
            write32(op + USBCMD, command);
            wait_until(|| read32(op + USBSTS) & USBSTS_HCH != 0, 1000);
        }
        write32(op + USBCMD, USBCMD_HCRST);
        wait_until(
            || read32(op + USBCMD) & USBCMD_HCRST == 0 && read32(op + USBSTS) & USBSTS_CNR == 0,
            1000,
        );
    }
    Ok(())
}

fn probe_inner() -> Option<Controller> {
    let mut target = None;
    pci::for_each(|device| {
        if target.is_none()
            && device.class == 0x0C
            && device.subclass == 0x03
            && device.prog_if == 0x30
        {
            target = Some(device);
        }
    });
    let device = target?;
    xlog!(
        "controller at {:02x}:{:02x}.{}",
        device.bus,
        device.device,
        device.function
    );
    let (bar, is_64) = pci::memory_bar(&device, 0)?;
    xlog!("BAR0 {:#x} 64-bit={}", bar, is_64);
    let mmio = ensure_mmio(bar)?;
    let capability = unsafe { read32(mmio) };
    let caplength = (capability & 0xFF) as usize;
    let hciversion = (capability >> 16) as u16;
    let hcsparams1 = unsafe { read32(mmio + HCSPARAMS1) };
    let hccparams1 = unsafe { read32(mmio + HCCPARAMS1) };
    let dboff = unsafe { read32(mmio + DBOFF) } as usize;
    let rtsoff = unsafe { read32(mmio + RTSOFF) } as usize;
    let max_slots = (hcsparams1 & 0xFF) as u8;
    let max_ports = ((hcsparams1 >> 24) & 0xFF) as u8;
    xlog!(
        "version {}.{} cap {} slots {} ports {} hcc {:#x}",
        hciversion >> 8,
        hciversion & 0xFF,
        caplength,
        max_slots,
        max_ports,
        hccparams1
    );
    if max_slots == 0 || max_ports == 0 || hccparams1 & 0x4 != 0 {
        xlog!("unsupported controller configuration");
        return None;
    }
    legacy_handoff(mmio, hccparams1);
    reset_controller(mmio).ok()?;

    let dma = dma_data();
    unsafe {
        ptr::write_bytes(dma as *mut Dma, 0, 1);
    }
    let dcbaa = dma_phys(dma.dcbaa.as_ptr());
    let command_ring = dma.command_ring.as_mut_ptr();
    let mut command = Ring::new();
    reset_ring(command_ring, &mut command);
    reset_ring(dma.ep0_ring.as_mut_ptr(), &mut Ring::new());

    let event_ring = dma.event_ring.as_mut_ptr();
    unsafe {
        ptr::write_bytes(event_ring, 0, EVENT_RING_SIZE);
    }
    let erst = dma.erst.as_mut_ptr();
    let event_ring_phys = dma_phys(event_ring);
    unsafe {
        *erst = event_ring_phys;
        *erst.add(1) = EVENT_RING_SIZE as u64;
    }
    let erst_phys = dma_phys(erst);

    let op = mmio + caplength;
    let runtime = mmio + rtsoff;
    let doorbell = mmio + dboff;
    unsafe {
        write64(op + DCBAAP, dcbaa);
        write64(op + CRCR, dma_phys(command_ring) | 1);
        write32(op + CONFIG, max_slots as u32);
        write32(runtime + 0x20, 0);
        write32(runtime + 0x20 + 0x08, 1);
        write64(runtime + 0x20 + 0x10, erst_phys);
        write64(runtime + 0x20 + 0x18, event_ring_phys);
        write32(op + USBCMD, USBCMD_RS);
        wait_until(|| read32(op + USBSTS) & USBSTS_HCH == 0, 1000);
        write32(op + USBSTS, 0xFFFF_FFFF);
    }

    xlog!(
        "rings ep0 {:#x} in {:#x} out {:#x} cmd {:#x} ev {:#x}",
        dma_phys(dma.ep0_ring.as_ptr()),
        dma_phys(dma.bulk_in_ring.as_ptr()),
        dma_phys(dma.bulk_out_ring.as_ptr()),
        dma_phys(dma.command_ring.as_ptr()),
        dma_phys(dma.event_ring.as_ptr())
    );
    let mut controller = Controller {
        mmio_phys: bar,
        runtime,
        doorbell,
        ports: mmio + caplength + PORT_BASE,
        max_slots,
        command,
        event_index: 0,
        event_cycle: true,
        ep0: Ring::new(),
        bulk_in: Ring::new(),
        bulk_out: Ring::new(),
        slot: 0,
        port: 0,
        speed: 0,
        ep0_max_packet: 0,
        bulk_in_dci: 0,
        bulk_out_dci: 0,
        bulk_in_max: 0,
        bulk_out_max: 0,
        sectors: 0,
        block_size: 0,
        tag: 1,
        model: [b' '; 24],
        failed: false,
        last_event_index: 0,
        last_event_cycle: true,
        last_event_kind: 0,
        last_event_code: 0,
        expected_trb: 0,
    };

    for port in 1..=max_ports {
        let portsc_address = controller.ports + (port as usize - 1) * PORT_STRIDE;
        let mut portsc = unsafe { read32(portsc_address) };
        xlog!("port {} portsc {:#x}", port, portsc);
        if portsc & PORTSC_CCS == 0 {
            continue;
        }
        if portsc & PORTSC_PP == 0 {
            unsafe {
                write32(portsc_address, (portsc & !0xFFFF_0000) | PORTSC_PP);
            }
            wait_ms(20);
            portsc = unsafe { read32(portsc_address) };
        }
        unsafe {
            write32(
                portsc_address,
                (portsc & PORTSC_PP)
                    | PORTSC_CSC
                    | PORTSC_PEC
                    | PORTSC_WRC
                    | PORTSC_OCC
                    | PORTSC_PRC
                    | PORTSC_PLC
                    | PORTSC_CEC,
            );
        }
        portsc = unsafe { read32(portsc_address) };

        unsafe {
            write32(portsc_address, portsc | PORTSC_PR);
        }
        if !wait_until(|| unsafe { read32(portsc_address) } & PORTSC_PR == 0, 1000) {
            xlog!("port {} reset timed out", port);
            continue;
        }
        portsc = unsafe { read32(portsc_address) };
        xlog!("port {} after reset portsc {:#x}", port, portsc);
        if portsc & PORTSC_CCS == 0 {
            continue;
        }
        let speed = ((portsc >> 10) & 0xF) as u8;
        let max_packet = initial_max_packet(speed);
        let slot = match controller.enable_slot() {
            Ok(slot) => slot,
            Err(error) => {
                xlog!("port {} enable slot failed: {}", port, error);
                continue;
            }
        };
        controller.slot = slot;
        controller.port = port;
        controller.speed = speed;
        {
            let dma = dma_data();
            unsafe {
                ptr::write_bytes(dma.device_context.as_mut_ptr(), 0, dma.device_context.len());
            }
            dma.dcbaa[slot as usize] = dma_phys(dma.device_context.as_ptr());
        }
        if let Err(error) = controller.address_device(slot, port, speed, max_packet) {
            xlog!("port {} address failed: {}", port, error);
            let _ = controller.disable_slot(slot);
            continue;
        }
        controller.ep0_max_packet = max_packet;
        let mut descriptor = [0u8; 18];
        let count = match controller.read_descriptor(1, 8) {
            Ok(count) => count,
            Err(error) => {
                xlog!("port {} short descriptor failed: {}", port, error);
                let _ = controller.disable_slot(slot);
                continue;
            }
        };
        descriptor_copy(&mut descriptor[..8], count);
        let bcd_usb = u16::from_le_bytes([descriptor[2], descriptor[3]]);
        let packet0 = if bcd_usb >= 0x0300 {
            1u16 << descriptor[7]
        } else {
            descriptor[7] as u16
        };
        xlog!(
            "port {} speed {} ep0 max {} usb {:#x} mps {}",
            port,
            speed,
            max_packet,
            bcd_usb,
            packet0
        );
        if packet0 != 0 && packet0 != max_packet {
            if let Err(error) = controller.evaluate_ep0(slot, packet0) {
                xlog!("port {} evaluate context failed: {}", port, error);
                let _ = controller.disable_slot(slot);
                continue;
            }
        }
        controller.ep0_max_packet = if packet0 != 0 { packet0 } else { max_packet };
        let count = match controller.read_descriptor(1, 18) {
            Ok(count) => count,
            Err(error) => {
                xlog!("port {} device descriptor failed: {}", port, error);
                let _ = controller.disable_slot(slot);
                continue;
            }
        };
        descriptor = [0u8; 18];
        descriptor_copy(&mut descriptor, count);
        let vid = u16::from_le_bytes([descriptor[8], descriptor[9]]);
        let pid = u16::from_le_bytes([descriptor[10], descriptor[11]]);
        xlog!(
            "device {:04x}:{:04x} class {:02x}/{:02x}/{:02x}",
            vid,
            pid,
            descriptor[4],
            descriptor[5],
            descriptor[6]
        );

        let mut config = [0u8; 9];
        let count = match controller.read_descriptor(2, 9) {
            Ok(count) => count,
            Err(error) => {
                xlog!("port {} config header failed: {}", port, error);
                let _ = controller.disable_slot(slot);
                continue;
            }
        };
        descriptor_copy(&mut config, count);
        if count < 9 || config[1] != 2 {
            xlog!("port {} has no configuration descriptor", port);
            let _ = controller.disable_slot(slot);
            continue;
        }
        let total = u16::from_le_bytes([config[2], config[3]]) as usize;
        if total < 9 {
            xlog!("port {} invalid configuration length {}", port, total);
            let _ = controller.disable_slot(slot);
            continue;
        }
        let total = total.min(4096);
        let count = match controller.read_descriptor(2, total as u16) {
            Ok(count) => count,
            Err(error) => {
                xlog!("port {} config descriptor failed: {}", port, error);
                let _ = controller.disable_slot(slot);
                continue;
            }
        };
        let endpoints = match mass_storage_endpoints(count) {
            Some(endpoints) => endpoints,
            None => {
                xlog!("port {} is not USB mass storage", port);
                let _ = controller.disable_slot(slot);
                continue;
            }
        };
        let in_dci = endpoint_dci(endpoints.in_address);
        let out_dci = endpoint_dci(endpoints.out_address);
        xlog!(
            "mass storage endpoints in {:#x}/{} out {:#x}/{}",
            endpoints.in_address,
            endpoints.in_max,
            endpoints.out_address,
            endpoints.out_max
        );
        if let Err(error) =
            controller.configure_endpoints(in_dci, out_dci, endpoints.in_max, endpoints.out_max)
        {
            xlog!("port {} configure endpoints failed: {}", port, error);
            let _ = controller.disable_slot(slot);
            continue;
        }
        let mut ready = false;
        for _ in 0..5 {
            match controller.test_unit_ready() {
                Ok(()) => {
                    ready = true;
                    break;
                }
                Err(error) => {
                    xlog!("port {} unit not ready: {}", port, error);
                    wait_ms(100);
                }
            }
        }
        if !ready {
            xlog!("port {} never became ready", port);
            let _ = controller.disable_slot(slot);
            continue;
        }
        if let Err(error) = controller.inquiry() {
            xlog!("port {} inquiry failed: {}", port, error);
            let _ = controller.disable_slot(slot);
            continue;
        }
        if let Err(error) = controller.read_capacity() {
            xlog!("port {} capacity failed: {}", port, error);
            let _ = controller.disable_slot(slot);
            continue;
        }
        let model = core::str::from_utf8(&controller.model).unwrap_or("?");
        xlog!("port {} model '{}'", port, model.trim_end());
        return Some(controller);
    }
    None
}

pub fn read_sectors(lba: u64, count: u16, destination: &mut [u8]) -> bool {
    let bytes = count as usize * SECTOR_SIZE;
    if count == 0 || destination.len() < bytes || bytes > 65536 || lba > u32::MAX as u64 {
        return false;
    }
    for attempt in 0..2 {
        let mut guard = CONTROLLER.lock();
        if guard.as_ref().is_none_or(|controller| controller.failed) {
            *guard = probe_inner();
        }
        let Some(controller) = guard.as_mut() else {
            return false;
        };
        if lba
            .checked_add(count as u64)
            .is_none_or(|end| end > controller.sectors)
            || ensure_mmio(controller.mmio_phys).is_none()
        {
            return false;
        }
        let result = controller.scsi_read(lba as u32, count);
        match result {
            Ok(0) => {
                unsafe {
                    ptr::copy_nonoverlapping(
                        dma_data().data.as_ptr(),
                        destination.as_mut_ptr(),
                        bytes,
                    );
                }
                return true;
            }
            Ok(_) => controller.failed = true,
            Err(error) => {
                xlog!("read failed at lba {}: {}", lba, error);
                controller.failed = true;
            }
        }
        drop(guard);
        if attempt == 0 {
            xlog!("resetting USB storage after a failed read");
        }
    }
    false
}

pub fn write_sectors(lba: u64, count: u16, source: &[u8]) -> bool {
    let bytes = count as usize * SECTOR_SIZE;
    if count == 0 || source.len() < bytes || bytes > 65536 || lba > u32::MAX as u64 {
        return false;
    }
    for attempt in 0..2 {
        let mut guard = CONTROLLER.lock();
        if guard.as_ref().is_none_or(|controller| controller.failed) {
            *guard = probe_inner();
        }
        let Some(controller) = guard.as_mut() else {
            return false;
        };
        if lba
            .checked_add(count as u64)
            .is_none_or(|end| end > controller.sectors)
            || ensure_mmio(controller.mmio_phys).is_none()
        {
            return false;
        }
        unsafe {
            ptr::copy_nonoverlapping(source.as_ptr(), dma_data().data.as_mut_ptr(), bytes);
        }
        let result = controller.scsi_write(lba as u32, count);
        match result {
            Ok(0) => return true,
            Ok(_) => controller.failed = true,
            Err(error) => {
                xlog!("write failed at lba {}: {}", lba, error);
                controller.failed = true;
            }
        }
        drop(guard);
        if attempt == 0 {
            xlog!("resetting USB storage after a failed write");
        }
    }
    false
}

/// Flush the USB mass-storage write cache (SCSI SYNCHRONIZE CACHE(10)).
pub fn flush() -> bool {
    for attempt in 0..2 {
        let mut guard = CONTROLLER.lock();
        if guard.as_ref().is_none_or(|controller| controller.failed) {
            *guard = probe_inner();
        }
        let Some(controller) = guard.as_mut() else {
            return false;
        };
        if ensure_mmio(controller.mmio_phys).is_none() {
            return false;
        }
        match controller.scsi_flush() {
            Ok(()) => return true,
            Err(error) => {
                xlog!("flush failed: {}", error);
                controller.failed = true;
            }
        }
        drop(guard);
        if attempt == 0 {
            xlog!("resetting USB storage after a failed flush");
        }
    }
    false
}

pub fn probe() -> Option<DiskInfo> {
    let mut controller = CONTROLLER.lock();
    if controller
        .as_ref()
        .is_some_and(|controller| !controller.failed && ensure_mmio(controller.mmio_phys).is_none())
    {
        if let Some(controller) = controller.as_mut() {
            controller.failed = true;
        }
    }
    if controller
        .as_ref()
        .is_none_or(|controller| controller.failed)
    {
        *controller = None;
    }
    if controller.is_none() {
        *controller = probe_inner();
    }
    controller.as_ref().map(|controller| DiskInfo {
        sectors: controller.sectors,
        model: controller.model,
        port: controller.port,
        speed: controller.speed,
    })
}

#[allow(dead_code)]
pub fn self_test() -> bool {
    probe().is_some()
}
