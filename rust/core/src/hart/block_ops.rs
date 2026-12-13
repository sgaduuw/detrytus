//! The block operations (isa.md 7.14): `tmove`, `tfill`, `bsum` and
//! `wsum`. Each works through a buffer in units, writes its progress
//! back to its registers, and may stop between units, for an interrupt,
//! a fault or single step, to carry on from there when run again.
//!
//! One step does at most a page of trytes (platform.md), so the machine
//! looks for interrupts at least that often. Within a step, runs of
//! units in plain RAM, in pages with no decoded code and while no other
//! hart holds a reservation, are done straight on the pages' memory
//! (`Bus::ram_page`); any other unit goes through translation and the
//! bus one access at a time, exactly as single loads and stores would.
//! Translation and the bus's regions are the same for every tryte of a
//! page, so a run that starts in a page never faults part-way.

use super::{AccessKind, Event, Exception, Hart, trap};
use crate::bus::{Access, Bus, PAGE, page_of};
use crate::isa::{self, Decoded, Kind};
use crate::mmu;
use crate::trits::{TRYTE_MOD, TRYTE_TRITS, low, wrap};

const HALF_PAGE: i64 = PAGE / 2;

/// The most trytes a block operation visits in one step: the bound on
/// how long it keeps an interrupt waiting (platform.md).
const STEP_TRYTES: i64 = PAGE;

/// The Internet checksum's 16 bits, and the byte a tryte counts as.
const SUM_MAX: u64 = 0xFFFF;
const BYTE: i64 = 256;

/// Trytes from addr to the top of its page, addr included.
pub(super) fn room_up(addr: i64) -> i64 {
    page_of(addr) * PAGE + HALF_PAGE - addr + 1
}

/// Trytes from the bottom of addr's page up to addr, addr included.
fn room_down(addr: i64) -> i64 {
    addr - (page_of(addr) * PAGE - HALF_PAGE) + 1
}

/// Where a physical address is from its page's centre, which is where
/// `Bus::ram_page` points.
fn from_centre(physical: i64) -> isize {
    (physical - page_of(physical) * PAGE) as isize
}

/// A sum folded to 16 bits with the end-around carry. Folding at every
/// pair or once after many gives the same value: 0 only for a sum of
/// 0, otherwise the one in 1..=65,535 congruent to it modulo 65,535.
fn fold(mut sum: u64) -> u64 {
    while sum > SUM_MAX {
        sum = (sum & SUM_MAX) + (sum >> 16);
    }
    sum
}

/// What a tryte counts as in `bsum`: its value modulo 256.
fn byte(tryte: i64) -> u64 {
    tryte.rem_euclid(BYTE) as u64
}

impl Hart {
    /// Run a block operation for one step: true once it is complete,
    /// false if it stopped part-way, its progress in its registers. A
    /// trap leaves the progress up to the failing unit in them too.
    pub(super) fn block_op(&mut self, bus: &mut Bus, d: &Decoded) -> Result<bool, Exception> {
        let count = self.x(d.rs2);
        if count <= 0 {
            return Ok(true);
        }
        match d.op.kind {
            Kind::Tmove => self.tmove(bus, d, count),
            Kind::Tfill => self.tfill(bus, d, count),
            Kind::Bsum => self.bsum(bus, d, count),
            Kind::Wsum => self.wsum(bus, d, count),
            _ => unreachable!("{} is not a block operation", d.op.name),
        }
    }

    /// What compiled code must check before it runs `d` whole: up to two
    /// ranges of (first tryte, trytes, store). None where `d` cannot run
    /// whole in one step without a trap: a misaligned word, or a block
    /// operation with more than a step's work.
    pub(super) fn memory_ranges(&self, d: &Decoded) -> Option<[Option<(i64, i64, bool)>; 2]> {
        let (a, n) = (self.x(d.rs1), self.x(d.rs2));
        let aligned = low(a, 1) == 0;
        Some(match d.op.kind {
            Kind::Lwm | Kind::Swm if aligned => {
                [Some((a - 1, 3 * (d.rs2 - d.rd + 1), d.op.kind == Kind::Swm)), None]
            }
            Kind::Lwm | Kind::Swm => return None,
            _ if n <= 0 => [None, None],
            Kind::Tmove if n <= STEP_TRYTES => [Some((a, n, false)), Some((self.x(d.rd), n, true))],
            Kind::Tfill if n <= STEP_TRYTES => [Some((self.x(d.rd), n, true)), None],
            Kind::Bsum if n < STEP_TRYTES => [Some((a, n, false)), None],
            Kind::Wsum if n <= STEP_TRYTES / 3 && aligned => [Some((a - 1, 3 * n, false)), None],
            _ => return None,
        })
    }

    /// `tmove`: the direction from `wrap(rd - rs1)` alone, so a resumed
    /// copy runs the same way.
    fn tmove(&mut self, bus: &mut Bus, d: &Decoded, count: i64) -> Result<bool, Exception> {
        let (dst, src) = (self.x(d.rd), self.x(d.rs1));
        // From the top: rd and rs1 stay, and only the count falls.
        let down = wrap(dst - src) > 0;
        let n = count.min(STEP_TRYTES);
        let mut done = 0;
        let result = loop {
            if done == n {
                break Ok(());
            }
            let off = if down { count - 1 - done } else { done };
            match self.copy_run(bus, wrap(src + off), wrap(dst + off), n - done, down) {
                Ok(k) => done += k,
                Err(e) => break Err(e),
            }
        };
        self.set_x(d.rs2, count - done);
        if !down {
            self.set_x(d.rd, wrap(dst + done));
            self.set_x(d.rs1, wrap(src + done));
        }
        result.map(|()| done == count)
    }

    /// Copy trytes from src to dst, upward from each (or downward), at
    /// most `max`: how many it copied, at least one, or the trap of the
    /// first, having copied nothing.
    fn copy_run(
        &mut self,
        bus: &mut Bus,
        src: i64,
        dst: i64,
        max: i64,
        down: bool,
    ) -> Result<i64, Exception> {
        let from = self.translate(bus, src, mmu::Access::Load)?;
        if self.events.is_none() && bus.is_ram(from) {
            let to = self.translate(bus, dst, mmu::Access::Store)?;
            if bus.is_ram(to)
                && let Some(s) = bus.ram_page(self.context.hart, page_of(from), false)
                && let Some(t) = bus.ram_page(self.context.hart, page_of(to), true)
            {
                let k = if down {
                    max.min(room_down(src)).min(room_down(dst))
                } else {
                    max.min(room_up(src)).min(room_up(dst))
                };
                // SAFETY: both runs of k trytes lie within their pages
                // (room_up, room_down), which live as long as the bus.
                unsafe {
                    let (s, t) = (s.offset(from_centre(from)), t.offset(from_centre(to)));
                    copy(s, t, k as usize, down);
                }
                return Ok(k);
            }
        }
        let v = bus.read(&mut self.context, from, 1, Access::Load).map_err(Self::bus_error(src))?;
        self.record(Event::Access { addr: src, width: 1, kind: AccessKind::Read });
        let to = self.translate(bus, dst, mmu::Access::Store)?;
        bus.write(&mut self.context, to, 1, v).map_err(Self::bus_error(dst))?;
        self.record(Event::Access { addr: dst, width: 1, kind: AccessKind::Write });
        Ok(1)
    }

    /// `tfill`.
    fn tfill(&mut self, bus: &mut Bus, d: &Decoded, count: i64) -> Result<bool, Exception> {
        let (dst, tryte) = (self.x(d.rd), low(self.x(d.rs1), TRYTE_TRITS));
        let n = count.min(STEP_TRYTES);
        let mut done = 0;
        let result = loop {
            if done == n {
                break Ok(());
            }
            match self.fill_run(bus, wrap(dst + done), n - done, tryte) {
                Ok(k) => done += k,
                Err(e) => break Err(e),
            }
        };
        self.set_x(d.rs2, count - done);
        self.set_x(d.rd, wrap(dst + done));
        result.map(|()| done == count)
    }

    /// Store a tryte at dst and up, at most `max` times: how many it
    /// stored, at least one, or the trap of the first.
    fn fill_run(
        &mut self,
        bus: &mut Bus,
        dst: i64,
        max: i64,
        tryte: i64,
    ) -> Result<i64, Exception> {
        let to = self.translate(bus, dst, mmu::Access::Store)?;
        if self.events.is_none()
            && bus.is_ram(to)
            && let Some(t) = bus.ram_page(self.context.hart, page_of(to), true)
        {
            let k = max.min(room_up(dst));
            // SAFETY: the run lies within the page, which lives as long
            // as the bus.
            unsafe {
                let t = t.offset(from_centre(to));
                std::slice::from_raw_parts_mut(t, k as usize).fill(tryte as i16);
            }
            return Ok(k);
        }
        bus.write(&mut self.context, to, 1, tryte).map_err(Self::bus_error(dst))?;
        self.record(Event::Access { addr: dst, width: 1, kind: AccessKind::Write });
        Ok(1)
    }

    /// `bsum`: a byte pair is one unit, so a step does an even number of
    /// bytes unless it reaches the last, odd one.
    fn bsum(&mut self, bus: &mut Bus, d: &Decoded, count: i64) -> Result<bool, Exception> {
        let (start, src) = (self.x(d.rd), self.x(d.rs1));
        let mut sum = start.rem_euclid(1 << 32) as u64;
        let n = count.min(STEP_TRYTES - 1);
        let mut done = 0;
        let result = loop {
            if done == n {
                break Ok(());
            }
            match self.sum_run(bus, wrap(src + done), n - done, &mut sum) {
                Ok(k) => done += k,
                Err(e) => break Err(e),
            }
        };
        // Before the first pair, rd is as it was.
        if done > 0 {
            self.set_x(d.rd, sum as i64);
            self.set_x(d.rs1, wrap(src + done));
            self.set_x(d.rs2, count - done);
        }
        result.map(|()| done == count)
    }

    /// Add byte pairs from src into sum, at most `max` bytes, a last odd
    /// one counting as t·256, and fold it: how many bytes it added, at
    /// least one unit, or the trap of the first, having added nothing.
    fn sum_run(
        &mut self,
        bus: &mut Bus,
        src: i64,
        max: i64,
        sum: &mut u64,
    ) -> Result<i64, Exception> {
        let from = self.translate(bus, src, mmu::Access::Load)?;
        // Whole pairs within the page; one across its end goes the slow way.
        let k = max.min(room_up(src)) & !1;
        if k > 0
            && self.events.is_none()
            && bus.is_ram(from)
            && let Some(p) = bus.ram_page(self.context.hart, page_of(from), false)
        {
            let mut pairs = 0;
            // SAFETY: the run lies within the page, which lives as long
            // as the bus.
            unsafe {
                let p = p.offset(from_centre(from));
                for pair in std::slice::from_raw_parts(p, k as usize).as_chunks::<2>().0 {
                    pairs += byte(pair[0] as i64) << 8 | byte(pair[1] as i64);
                }
            }
            *sum = fold(*sum + pairs);
            return Ok(k);
        }
        let high =
            bus.read(&mut self.context, from, 1, Access::Load).map_err(Self::bus_error(src))?;
        self.record(Event::Access { addr: src, width: 1, kind: AccessKind::Read });
        let low_byte = if max >= 2 {
            let at = wrap(src + 1);
            let physical = self.translate(bus, at, mmu::Access::Load)?;
            let t = bus
                .read(&mut self.context, physical, 1, Access::Load)
                .map_err(Self::bus_error(at))?;
            self.record(Event::Access { addr: at, width: 1, kind: AccessKind::Read });
            byte(t)
        } else {
            0
        };
        *sum = fold(*sum + (byte(high) << 8 | low_byte));
        Ok(max.min(2))
    }

    /// `wsum`: `rd = 2 × rd + w` for each word.
    fn wsum(&mut self, bus: &mut Bus, d: &Decoded, count: i64) -> Result<bool, Exception> {
        let (start, src) = (self.x(d.rd), self.x(d.rs1));
        if low(src, 1) != 0 {
            return Err(trap(isa::MISALIGNED, src));
        }
        let mut sum = start;
        let n = count.min(STEP_TRYTES / 3);
        let mut done = 0;
        let result = loop {
            if done == n {
                break Ok(());
            }
            match self.word_run(bus, wrap(src + 3 * done), n - done, &mut sum) {
                Ok(k) => done += k,
                Err(e) => break Err(e),
            }
        };
        if done > 0 {
            self.set_x(d.rd, sum);
            self.set_x(d.rs1, wrap(src + 3 * done));
            self.set_x(d.rs2, count - done);
        }
        result.map(|()| done == count)
    }

    /// Fold the words from src (aligned) into sum, at most `max`: how
    /// many it folded, at least one, or the trap of the first.
    fn word_run(
        &mut self,
        bus: &mut Bus,
        src: i64,
        max: i64,
        sum: &mut i64,
    ) -> Result<i64, Exception> {
        let from = self.translate(bus, src, mmu::Access::Load)?;
        if self.events.is_none()
            && bus.is_ram(from)
            && let Some(p) = bus.ram_page(self.context.hart, page_of(from), false)
        {
            // A page starts one tryte below a word's centre, so words
            // never cross into the next.
            let k = max.min((room_up(src) + 1) / 3);
            let mut s = *sum;
            // SAFETY: the run's words lie within the page, which lives
            // as long as the bus.
            unsafe {
                let first = p.offset(from_centre(from) - 1);
                for w in std::slice::from_raw_parts(first, 3 * k as usize).as_chunks::<3>().0 {
                    let word = (w[2] as i64 * TRYTE_MOD + w[1] as i64) * TRYTE_MOD + w[0] as i64;
                    s = wrap(2 * s + word);
                }
            }
            *sum = s;
            return Ok(k);
        }
        let word =
            bus.read(&mut self.context, from, 3, Access::Load).map_err(Self::bus_error(src))?;
        self.record(Event::Access { addr: src, width: 3, kind: AccessKind::Read });
        *sum = wrap(2 * *sum + word);
        Ok(1)
    }
}

/// Copy k trytes from s to t, upward from each, or downward (`down`,
/// s and t then the highest), one at a time in that order where the
/// two overlap in host memory, as they do when two virtual pages map
/// to one physical page; so the copy is exactly the one a tryte at a
/// time would make.
///
/// # Safety
///
/// Both runs must lie within live memory.
unsafe fn copy(s: *mut i16, t: *mut i16, k: usize, down: bool) {
    unsafe {
        let (s0, t0) = if down { (s.sub(k - 1), t.sub(k - 1)) } else { (s, t) };
        let (a, b) = (s0 as usize, t0 as usize);
        let bytes = 2 * k;
        if a + bytes <= b || b + bytes <= a {
            std::ptr::copy_nonoverlapping(s0, t0, k);
        } else if down {
            for j in 0..k {
                *t.sub(j) = *s.sub(j);
            }
        } else {
            for j in 0..k {
                *t.add(j) = *s.add(j);
            }
        }
    }
}
