//! The hart's privileged side: traps, interrupts, CSRs, `tret` and `wfi`
//! (docs/isa.md 8), ported from the original Python core.

use crate::hart::{Exception, Exec, Hart, Stop, trap};
use crate::isa::{self, IE, IP, TCAUSE, TIMECMP, TIMECMPH, TPC, TSTATUS, TVAL, TVEC};
use crate::mmu::Ptbr;
use crate::trits::{WORD_MOD, field, low, pow3, set_trit, split_high, wrap};

/// Interrupt priority when several are pending: external, software, timer.
const IRQ_PRIORITY: [u32; 3] = [2, 3, 1];

/// The one comparison between the clock and a point in time, for every
/// timer compare and `wrs` deadline: due once `now` has reached `at`.
/// Whoever decides a deadline is due and whoever computes how long until
/// it is must agree, so none of them writes this comparison itself.
pub(crate) fn reached(now: i64, at: i64) -> bool {
    now >= at
}

/// The most ticks the clock counts, 3^39 (about 4.05e18, 128 years at a
/// billion ticks a second). The spec's `time` is 54 trits; the emulator's
/// is an `i64` that stops at `TIME_END - 1` (`advance`), at most 2^62, so
/// a difference of two times or compare values cannot overflow. A run
/// would take about 1300 years at a hundred million steps a second to
/// get there by stepping, but a guest can reach it at once by letting
/// `wfi` skip to a compare just below, so the stop is enforced.
pub(crate) const TIME_END: i64 = pow3(39);

/// The clock after `by` more ticks, held at `TIME_END - 1`: it stops
/// rather than wraps (docs/isa.md 8.2), so a compare value of `TIME_END`
/// or beyond, which `wide` clamps to `TIME_END`, is never reached, and
/// `timer_deadline` and `wrs` leave such a value out for the same reason.
/// Every place the machine moves time forward goes through this.
pub fn advance(now: i64, by: i64) -> i64 {
    now.saturating_add(by).min(TIME_END - 1)
}

/// The integer `high x 3^27 + low` that a pair of words names, held to
/// +-`TIME_END`: a value beyond what the clock counts is never reached
/// (above) or always past (below), so clamping it changes no comparison.
pub(crate) fn wide(high: i64, low: i64) -> i64 {
    let whole = high as i128 * WORD_MOD as i128 + low as i128;
    whole.clamp(-(TIME_END as i128), TIME_END as i128) as i64
}

/// When a trap bank's timer interrupt falls due: its compare value, the
/// pair `timecmph`, `timecmp` read as one integer (docs/isa.md 8.4).
pub(crate) fn timer_at(bank: &[i64; isa::BANK.len()]) -> i64 {
    wide(bank[TIMECMPH], bank[TIMECMP])
}

fn bank_index(ring: i64) -> usize {
    debug_assert!(ring == 0 || ring == 1, "only rings 0 and +1 have banks");
    ring as usize
}

impl Hart {
    // --- traps and interrupts ----------------------------------------------

    /// Enter a trap. `target` forces the bank (interrupts, single step);
    /// otherwise delegation decides. A trap never lands in a ring below
    /// the one it interrupts, and a bank whose tvec is 0 has no handler.
    pub(crate) fn enter_trap(
        &mut self,
        cause: i64,
        tval: i64,
        tpc: i64,
        target: Option<i64>,
    ) -> Result<(), Stop> {
        self.record(crate::hart::Event::Trap { cause, tval, tpc });
        let target = target.unwrap_or_else(|| {
            let delegated = cause > 0 && field(self.csrs[&isa::EDELEG], cause as u32, 1) == 1;
            if delegated { 0 } else { 1 }
        });
        let target = target.max(self.ring);
        let bank = &mut self.banks[bank_index(target)];
        let tvec = bank[TVEC];
        if tvec == 0 {
            return Err(Stop::Unhandled { cause, tval, pc: tpc, ring: self.ring });
        }
        bank[TPC] = tpc;
        bank[TCAUSE] = cause;
        bank[TVAL] = tval;
        let status = set_trit(bank[TSTATUS], isa::ST_PR, self.ring);
        let status = set_trit(status, isa::ST_PIE, field(status, isa::ST_IE, 1));
        bank[TSTATUS] = set_trit(status, isa::ST_IE, -1);
        self.ring = target;
        self.reservation = None;
        let mode = low(tvec, 1);
        let base = tvec - mode;
        self.pc = if mode == 1 { wrap(base + 3 * cause) } else { base };
        Ok(())
    }

    /// ip for a ring's bank, with the timer trit computed from time and
    /// the hart controller's lines added to the bank `ideleg` routes
    /// them to (ring +1 unless delegated).
    fn pending(&self, ring: i64) -> i64 {
        let bank = &self.banks[bank_index(ring)];
        let timer = if reached(self.time, timer_at(bank)) { 1 } else { 0 };
        let mut ip = set_trit(bank[IP], 1, timer);
        let ideleg = self.csrs[&isa::IDELEG];
        for (line, i) in [(self.external, 2), (self.doorbell, 3)] {
            let routed = if field(ideleg, i, 1) == 1 { 0 } else { 1 };
            if line && routed == ring {
                ip = set_trit(ip, i, 1);
            }
        }
        ip
    }

    /// Whether an interrupt is pending and enabled in `ie` in either
    /// bank, whatever the rings and IE bits: what ends a `wfi`.
    pub(crate) fn wakeable(&self) -> bool {
        !self.asleep() && self.wakeable_slow()
    }

    /// Cheap test for the common case of `wakeable` being false: no line
    /// is raised and each bank enables nothing, or has nothing pending
    /// (no stored ip trit, timer not yet due). Never true when
    /// `wakeable_slow` is.
    fn asleep(&self) -> bool {
        !self.external
            && !self.doorbell
            && self
                .banks
                .iter()
                .all(|b| b[IE] == 0 || (b[IP] == 0 && !reached(self.time, timer_at(b))))
    }

    fn wakeable_slow(&self) -> bool {
        [0, 1].into_iter().any(|ring| {
            let (ip, ie) = (self.pending(ring), self.banks[bank_index(ring)][IE]);
            (1..=3).any(|i| field(ip, i, 1) == 1 && field(ie, i, 1) == 1)
        })
    }

    /// The earliest enabled timer compare after the current time that
    /// the clock can reach. One it cannot (`TIME_END` or beyond) is left
    /// out, or a guest could aim the idle skip at the end of the `i64`.
    /// For detrytus-parallel too, not a stable interface.
    #[doc(hidden)]
    pub fn timer_deadline(&self) -> Option<i64> {
        self.banks
            .iter()
            .filter(|b| field(b[IE], 1, 1) == 1)
            .map(timer_at)
            .filter(|&at| !reached(self.time, at) && at < TIME_END)
            .min()
    }

    pub(crate) fn interruptible(&self, ring: i64) -> bool {
        if self.ring < ring {
            return true;
        }
        let status = self.banks[bank_index(ring)][TSTATUS];
        self.ring == ring && field(status, isa::ST_IE, 1) == 1
    }

    /// Take the highest-priority enabled, pending interrupt, if any.
    /// Every step asks first, and nearly always nothing can be pending:
    /// that check is inlined into each RAM layout's interpreter, the rest
    /// is not. (With two interpreters LLVM stopped inlining the whole of
    /// it, and the call cost 5%; forced inline whole, it cost 2% in
    /// cycles: CONTEXT.md, #114 stage 2 PR 2.)
    #[inline(always)]
    pub(crate) fn take_interrupt(&mut self) -> Result<bool, Stop> {
        if [1, 0].into_iter().any(|ring| self.may_interrupt(ring)) {
            self.take_pending_interrupt()
        } else {
            Ok(false)
        }
    }

    /// Whether ring's interrupts are enabled, it can take one, and one
    /// may be pending: a stored ip trit, the timer due, or a line raised.
    /// Without one of those nothing can be pending, which is checked
    /// before `pending` builds ip trit by trit.
    #[inline(always)]
    fn may_interrupt(&self, ring: i64) -> bool {
        let bank = &self.banks[bank_index(ring)];
        bank[IE] != 0
            && self.interruptible(ring)
            && (bank[IP] != 0
                || reached(self.time, timer_at(bank))
                || self.external
                || self.doorbell)
    }

    /// `take_interrupt` once one may be pending.
    #[cold]
    #[inline(never)]
    fn take_pending_interrupt(&mut self) -> Result<bool, Stop> {
        for ring in [1, 0] {
            if !self.may_interrupt(ring) {
                continue;
            }
            let enabled = self.banks[bank_index(ring)][IE];
            let pending = self.pending(ring);
            for i in IRQ_PRIORITY {
                if field(pending, i, 1) == 1 && field(enabled, i, 1) == 1 {
                    self.enter_trap(-(i as i64), 0, self.pc, Some(ring))?;
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    // --- CSRs --------------------------------------------------------------

    fn bank_slot(number: i64) -> Option<(i64, usize)> {
        [1, 0].into_iter().find_map(|ring| {
            let i = number - isa::csr_number(ring, 1, 0);
            (0..isa::BANK.len() as i64).contains(&i).then_some((ring, i as usize))
        })
    }

    pub(crate) fn read_csr(&mut self, number: i64) -> Result<i64, Exception> {
        if self.ring < isa::csr_ring(number) {
            return Err(trap(isa::ILLEGAL, 0));
        }
        if let Some((ring, i)) = Self::bank_slot(number) {
            return Ok(if i == IP { self.pending(ring) } else { self.banks[bank_index(ring)][i] });
        }
        let computed = match number {
            isa::CYCLE | isa::INSTRET => Some(self.instret),
            isa::TIME => Some(self.time),
            isa::CYCLEH | isa::INSTRETH => Some(split_high(self.instret, 27)),
            isa::TIMEH => Some(split_high(self.time, 27)),
            isa::HARTID => Some(self.context.hart),
            isa::ENTROPY => Some(self.entropy.read()),
            _ => None,
        };
        computed
            .map(wrap)
            .or_else(|| self.csrs.get(&number).copied())
            .ok_or_else(|| trap(isa::ILLEGAL, 0))
    }

    pub(crate) fn write_csr(&mut self, number: i64, value: i64) -> Exec {
        if !isa::csr_writable(number) {
            return Err(trap(isa::ILLEGAL, 0));
        }
        let Some((ring, i)) = Self::bank_slot(number) else {
            if number == isa::PTBR {
                if low(value, 1) == -1 {
                    return Ok(()); // a reserved mode is not stored (9.2)
                }
                self.ptbr = Ptbr::decode(value);
            }
            self.csrs.insert(number, value);
            return Ok(());
        };
        let bank = &mut self.banks[bank_index(ring)];
        bank[i] = if i == IP {
            // Only the software-interrupt trit is writable; the timer trit
            // follows timecmp and the external trit follows devices.
            set_trit(bank[IP], 3, field(value, 3, 1))
        } else {
            value
        };
        Ok(())
    }

    /// A CSR by name, read with ring +1's privilege: for tests and tools.
    /// Reading `entropy` advances its stream, as a program's read would.
    pub fn csr(&mut self, name: &str) -> Option<i64> {
        let number = isa::csr_by_name(name)?;
        let ring = std::mem::replace(&mut self.ring, 1);
        let value = self.read_csr(number).ok();
        self.ring = ring;
        value
    }

    /// A CSR by number, read with ring +1's privilege; None if there is
    /// no such CSR.
    pub fn csr_by_number(&mut self, number: i64) -> Option<i64> {
        let ring = std::mem::replace(&mut self.ring, 1);
        let value = self.read_csr(number).ok();
        self.ring = ring;
        value
    }

    /// Whether `read_csr` would succeed: the ring may read it and it
    /// exists. Changes nothing (reading `entropy` itself would).
    pub(crate) fn csr_readable(&self, number: i64) -> bool {
        self.ring >= isa::csr_ring(number)
            && (Self::bank_slot(number).is_some()
                || matches!(
                    number,
                    isa::CYCLE
                        | isa::INSTRET
                        | isa::CYCLEH
                        | isa::INSTRETH
                        | isa::TIME
                        | isa::TIMEH
                        | isa::HARTID
                        | isa::ENTROPY
                )
                || self.csrs.contains_key(&number))
    }

    // --- privileged instructions -------------------------------------------

    pub(crate) fn privileged(&self) -> Exec {
        if self.ring < 0 { Err(trap(isa::ILLEGAL, 0)) } else { Ok(()) }
    }

    pub(crate) fn tret(&mut self, d: &isa::Decoded) -> Exec {
        self.privileged()?;
        let ring = self.ring;
        let bank = &mut self.banks[bank_index(ring)];
        let status = bank[TSTATUS];
        let back = field(status, isa::ST_PR, 1);
        if back > ring {
            return Err(trap(isa::ILLEGAL, d.word));
        }
        bank[TSTATUS] = set_trit(status, isa::ST_IE, field(status, isa::ST_PIE, 1));
        self.next_pc = bank[TPC];
        if field(status, isa::ST_SS, 1) == 1 {
            self.step_ring = Some(ring);
        }
        self.ring = back;
        Ok(())
    }

    /// Wait: the machine runs this hart again when an interrupt is
    /// pending, skipping time ahead if every hart is waiting.
    pub(crate) fn wfi(&mut self) {
        self.waiting = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trits::split_high;

    /// A hart in the given state; arrays are indexed by ring, 0 then +1.
    fn hart(ie: [i64; 2], ip: [i64; 2], timecmp: [i64; 2], time: i64) -> Hart {
        let mut h = Hart::new(0);
        for ring in [0, 1] {
            let bank = &mut h.banks[bank_index(ring)];
            (bank[IE], bank[IP], bank[TIMECMP]) =
                (ie[ring as usize], ip[ring as usize], timecmp[ring as usize]);
        }
        h.time = time;
        h
    }

    #[test]
    fn the_prefilter_never_says_asleep_when_the_slow_path_wakes() {
        // Trit i is 3^i: 3 timer, 9 external, 27 software.
        let ies = [0, 3, 9, 27, 39, -3];
        let ips = [0, 3, 9, 27, 39, -3];
        let cmps = [0, 5, 100];
        let times = [0, 5, 100];
        let idelegs = [0, 9, 27];
        for ie0 in ies {
            for ie1 in ies {
                for ip0 in ips {
                    for ip1 in ips {
                        for c0 in cmps {
                            for c1 in cmps {
                                for time in times {
                                    for ideleg in idelegs {
                                        for (external, doorbell) in
                                            [(false, false), (true, false), (false, true)]
                                        {
                                            let mut h =
                                                hart([ie0, ie1], [ip0, ip1], [c0, c1], time);
                                            h.csrs.insert(isa::IDELEG, ideleg);
                                            (h.external, h.doorbell) = (external, doorbell);
                                            assert!(
                                                !h.asleep() || !h.wakeable_slow(),
                                                "asleep yet wakeable: ie {ie0},{ie1} ip {ip0},{ip1} \
                                                 cmp {c0},{c1} time {time} ideleg {ideleg} \
                                                 ext {external} bell {doorbell}"
                                            );
                                            assert_eq!(h.wakeable(), h.wakeable_slow());
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Which interrupt a step should take, ring and trit, worked out the
    /// long way: each ring that can take one, its pending trits in
    /// priority order. What `take_interrupt` must agree with.
    fn due(h: &Hart) -> Option<(i64, u32)> {
        [1, 0].into_iter().find_map(|ring| {
            let enabled = h.banks[bank_index(ring)][IE];
            if !h.interruptible(ring) {
                return None;
            }
            let pending = h.pending(ring);
            IRQ_PRIORITY
                .into_iter()
                .find(|&i| field(pending, i, 1) == 1 && field(enabled, i, 1) == 1)
                .map(|i| (ring, i))
        })
    }

    #[test]
    fn the_inline_check_takes_every_interrupt_the_long_way_finds() {
        // Trit i is 3^i: 3 timer, 9 external, 27 software (the doorbell).
        let ies = [0, 3, 9, 27, -39];
        let ips = [0, 3, 27, -3];
        let lines = [(false, false), (true, false), (false, true), (true, true)];
        let mut grid = Vec::new();
        for ie0 in ies {
            for ie1 in ies {
                for ip0 in ips {
                    for ip1 in ips {
                        grid.push((ie0, ie1, ip0, ip1));
                    }
                }
            }
        }
        for (ie0, ie1, ip0, ip1) in grid {
            for (c0, c1, time) in [(0, 100, 5), (100, 0, 5), (5, 5, 5), (100, 100, 5)] {
                for (ideleg, (external, doorbell)) in
                    [0, 9, 27].into_iter().flat_map(|d| lines.map(|l| (d, l)))
                {
                    for (ring, on0, on1) in [(1, 0, 1), (1, 1, 0), (0, 1, 1), (0, 1, 0), (-1, 0, 0)]
                    {
                        let mut h = hart([ie0, ie1], [ip0, ip1], [c0, c1], time);
                        h.csrs.insert(isa::IDELEG, ideleg);
                        (h.external, h.doorbell, h.ring) = (external, doorbell, ring);
                        for (r, on) in [(0, on0), (1, on1)] {
                            let bank = &mut h.banks[bank_index(r)];
                            bank[TSTATUS] = set_trit(bank[TSTATUS], isa::ST_IE, on);
                            bank[TVEC] = 3 * 81;
                        }
                        let want = due(&h);
                        let took = h.take_interrupt();
                        let case = format!(
                            "ie {ie0},{ie1} ip {ip0},{ip1} cmp {c0},{c1} ideleg {ideleg} \
                             ext {external} bell {doorbell} ring {ring} on {on0},{on1}"
                        );
                        match want {
                            None => assert!(matches!(took, Ok(false)), "{case}: took {took:?}"),
                            Some((r, i)) => {
                                assert!(matches!(took, Ok(true)), "{case}: took {took:?}");
                                assert_eq!(h.banks[bank_index(r)][TCAUSE], -(i as i64), "{case}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_prefilter_fires_for_banks_with_nothing_to_wake_them() {
        // Ring +1 enables the timer, not yet due; ring 0 enables nothing
        // and its timecmp is 0, so its timer is "due" but cannot wake.
        let h = hart([0, 3], [0, 0], [0, 100], 5);
        assert!(h.asleep() && !h.wakeable_slow());
        // Both banks enable nothing: asleep whatever else.
        assert!(hart([0, 0], [27, 27], [0, 0], 50).asleep());
        // Enabled, pending, due or raised: not asleep.
        assert!(!hart([0, 3], [0, 3], [0, 100], 5).asleep(), "stored ip trit");
        assert!(!hart([0, 3], [0, 0], [0, 5], 5).asleep(), "time at timecmp");
        assert!(!hart([0, 3], [0, 0], [0, 5], 6).asleep(), "time past timecmp");
        let mut h = hart([0, 0], [0, 0], [0, 0], 0);
        h.doorbell = true;
        assert!(!h.asleep(), "doorbell");
        let mut h = hart([0, 0], [0, 0], [0, 0], 0);
        h.external = true;
        assert!(!h.asleep(), "external line");
    }

    // --- the 54-trit time (docs/isa.md 8.2, 8.4; issue #94) ---------------

    /// The largest word, which is also the first tick `time` wraps at.
    const H27: i64 = crate::trits::WORD_MAX;
    const W: i64 = crate::trits::WORD_MOD;
    /// The most ticks the emulator counts: 3^39.
    const TIME_END: i64 = crate::trits::pow3(39);

    fn csr_number(name: &str) -> i64 {
        isa::csr_by_name(name).unwrap_or_else(|| panic!("no CSR named {name}"))
    }

    fn write(h: &mut Hart, name: &str, value: i64) {
        assert!(h.write_csr(csr_number(name), value).is_ok(), "{name} not writable");
    }

    fn timer_due(h: &Hart, ring: i64) -> bool {
        field(h.pending(ring), 1, 1) == 1
    }

    /// Software sets a deadline the usual way, now plus a delay, as two
    /// words (high first). Returns whether the timer trit is pending at
    /// once.
    fn due_at_once(raw_time: i64, delay: i64) -> bool {
        let mut h = Hart::new(0);
        h.time = raw_time;
        let (high, low) = (h.csr("timeh").unwrap(), h.csr("time").unwrap());
        assert_eq!(high * W + low, raw_time, "time reads back whole");
        let at = raw_time + delay;
        write(&mut h, "mtimecmph", split_high(at, 27));
        write(&mut h, "mtimecmp", wrap(at));
        timer_due(&h, 1)
    }

    #[test]
    fn a_deadline_in_the_future_is_not_due() {
        // Issue #94's test, with the deadline written as the pair it is.
        assert!(!due_at_once(1_000, 1_000));
        assert!(!due_at_once(H27 - 10_000, 1_000));
        assert!(!due_at_once(H27 - 10, 1_000), "a deadline across the word boundary");
        assert!(!due_at_once(H27 + 1, 1_000), "timer pending at once past +H27");
        assert!(!due_at_once(3 * W + 7, 1_000));
        assert!(!due_at_once(TIME_END - 5_000, 1_000));
    }

    #[test]
    fn time_reads_as_two_words() {
        let mut h = Hart::new(0);
        for (raw, high, low) in
            [(0, 0, 0), (H27, 0, H27), (H27 + 1, 1, -H27), (W + 5, 1, 5), (2 * W - 1, 2, -1)]
        {
            h.time = raw;
            assert_eq!((h.csr("timeh"), h.csr("time")), (Some(high), Some(low)), "raw {raw}");
        }
    }

    #[test]
    fn cycle_and_instret_read_as_two_words_too() {
        let mut h = Hart::new(0);
        h.instret = W + 5;
        assert_eq!((h.csr("cycleh"), h.csr("cycle")), (Some(1), Some(5)));
        assert_eq!((h.csr("instreth"), h.csr("instret")), (Some(1), Some(5)));
    }

    #[test]
    fn the_compare_value_is_the_pair_not_its_low_word() {
        let mut h = Hart::new(0);
        // A negative high word is always in the past.
        h.time = 0;
        write(&mut h, "mtimecmph", -1);
        write(&mut h, "mtimecmp", H27);
        assert!(timer_due(&h, 1));
        // A high word of 1 puts the deadline a word's worth of ticks on.
        write(&mut h, "mtimecmph", 1);
        write(&mut h, "mtimecmp", 5);
        h.time = W + 4;
        assert!(!timer_due(&h, 1));
        h.time = W + 5;
        assert!(timer_due(&h, 1));
        // A low-only compare past +H27 stays due: today's behaviour,
        // pinned (the high word is 0 at reset).
        let mut h = Hart::new(0);
        write(&mut h, "mtimecmp", H27);
        h.time = H27 - 1;
        assert!(!timer_due(&h, 1));
        h.time = H27 + 1;
        assert!(timer_due(&h, 1));
    }

    #[test]
    fn the_high_words_are_read_only_and_the_compare_high_word_is_banked() {
        let mut h = Hart::new(0);
        for name in ["cycleh", "timeh", "instreth"] {
            assert!(h.write_csr(csr_number(name), 1).is_err(), "{name} is writable");
        }
        // Ring 0 may not touch ring +1's bank, and ring -1 neither.
        h.ring = 0;
        assert!(h.read_csr(csr_number("mtimecmph")).is_err());
        assert!(h.read_csr(csr_number("stimecmph")).is_ok());
        h.ring = -1;
        assert!(h.read_csr(csr_number("stimecmph")).is_err());
        assert!(h.read_csr(csr_number("timeh")).is_ok());
    }

    #[test]
    fn the_prefilter_agrees_with_the_slow_path_around_the_word_boundary() {
        let times = [0, H27 - 1, H27, H27 + 1, W - 1, W, W + 1, 2 * W];
        let cmps = [(0, 0), (0, H27), (0, -H27), (1, 0), (1, -H27), (-1, 5), (2, 0)];
        let mut checked = 0;
        for time in times {
            for (high, low) in cmps {
                for ie in [0, 3] {
                    let mut h = Hart::new(0);
                    h.time = time;
                    write(&mut h, "mie", ie);
                    write(&mut h, "mtimecmph", high);
                    write(&mut h, "mtimecmp", low);
                    assert!(
                        !h.asleep() || !h.wakeable_slow(),
                        "asleep yet wakeable: time {time} cmp ({high},{low}) ie {ie}"
                    );
                    assert_eq!(h.wakeable(), h.wakeable_slow());
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 8 * 7 * 2);
    }

    #[test]
    fn a_compare_no_clock_can_reach_is_neither_waited_for_nor_overflows() {
        let mut h = Hart::new(0);
        h.ring = 1;
        write(&mut h, "mtstatus", 3);
        write(&mut h, "mie", 3);
        write(&mut h, "mtimecmph", H27);
        write(&mut h, "mtimecmp", H27);
        assert_eq!(h.timer_deadline(), None, "an unreachable compare aims the idle skip");
        // quiet_steps subtracts: it must not overflow, and it is large.
        assert!(h.quiet_steps() > 1_000_000);
        write(&mut h, "mtimecmph", -H27);
        assert_eq!(h.timer_deadline(), None, "a compare in the past is not ahead");
        assert_eq!(h.quiet_steps(), 0);
    }
}
