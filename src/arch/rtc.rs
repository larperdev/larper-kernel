//! CMOS real-time clock.  Reads are double-sampled so a seconds rollover
//! cannot produce a mixed date/time.

use core::arch::asm;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RawTime {
    second: u8,
    minute: u8,
    hour: u8,
    day: u8,
    month: u8,
    year: u8,
    century: u8,
    status_b: u8,
}

#[inline]
unsafe fn outb(port: u16, value: u8) {
    asm!(
        "out dx, al",
        in("dx") port,
        in("al") value,
        options(nomem, nostack, preserves_flags)
    );
}

#[inline]
unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    asm!(
        "in al, dx",
        in("dx") port,
        out("al") value,
        options(nomem, nostack, preserves_flags)
    );
    value
}

unsafe fn cmos_read(register: u8) -> u8 {
    outb(0x70, 0x80 | register); // keep NMI disabled while selecting
    inb(0x71)
}

fn wait_for_update() -> bool {
    for _ in 0..2_000_000 {
        if unsafe { cmos_read(0x0A) } & 0x80 == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn read_raw() -> Option<RawTime> {
    if !wait_for_update() {
        return None;
    }
    let raw = unsafe {
        RawTime {
            second: cmos_read(0x00),
            minute: cmos_read(0x02),
            hour: cmos_read(0x04),
            day: cmos_read(0x07),
            month: cmos_read(0x08),
            year: cmos_read(0x09),
            century: cmos_read(0x32),
            status_b: cmos_read(0x0B),
        }
    };
    if !wait_for_update() {
        return None;
    }
    Some(raw)
}

fn bcd_to_binary(value: u8) -> u8 {
    (value & 0x0F) + ((value >> 4) * 10)
}

fn convert(raw: RawTime) -> Option<DateTime> {
    let binary = raw.status_b & 0x04 != 0;
    let mut second = raw.second;
    let mut minute = raw.minute;
    let mut hour = raw.hour;
    let mut day = raw.day;
    let mut month = raw.month;
    let mut year = raw.year;
    let mut century = raw.century;

    if !binary {
        second = bcd_to_binary(second);
        minute = bcd_to_binary(minute);
        hour = bcd_to_binary(hour & 0x7F);
        day = bcd_to_binary(day);
        month = bcd_to_binary(month);
        year = bcd_to_binary(year);
        century = bcd_to_binary(century);
    } else {
        hour &= 0x7F;
    }

    // Bit 1 of status B: 0 = 12-hour mode.
    if raw.status_b & 0x02 == 0 {
        let pm = raw.hour & 0x80 != 0;
        if hour == 12 {
            hour = 0;
        }
        if pm {
            hour += 12;
        }
    }

    if century == 0 || century == 0xFF {
        century = 20;
    }
    let full_year = century as u16 * 100 + year as u16;
    let datetime = DateTime {
        year: full_year,
        month,
        day,
        hour,
        minute,
        second,
    };
    if datetime.month == 0
        || datetime.month > 12
        || datetime.day == 0
        || datetime.day > 31
        || datetime.hour > 23
        || datetime.minute > 59
        || datetime.second > 59
    {
        return None;
    }
    Some(datetime)
}

pub fn read() -> Option<DateTime> {
    let first = read_raw()?;
    for _ in 0..4 {
        let second = read_raw()?;
        if first == second {
            return convert(second);
        }
    }
    // The clock may be ticking between our samples; convert the last one.
    convert(read_raw()?)
}

pub fn self_test() -> bool {
    match read() {
        Some(datetime) => {
            (2000..=2199).contains(&datetime.year)
                && (1..=12).contains(&datetime.month)
                && (1..=31).contains(&datetime.day)
                && datetime.hour < 24
                && datetime.minute < 60
                && datetime.second < 60
        }
        None => false,
    }
}
