//! The two RAM layouts side by side: seeded runs of accesses by several
//! harts, each access made on `TryteRam` and on `PackedRam`, must read
//! the same, reserve and store conditionally the same, and leave the
//! same trytes and the same counts of code writes, on the RAM and on
//! each page; and on both, a code write leaves other pages' decoded
//! words decoded.
//!
//! The runs keep to what isa.md 7.9 settles: a hart's `sc` goes to the
//! word its `lr` reserved, and a hart drops its own reservation before
//! it stores (on `PackedRam` its own store breaks it; on `TryteRam` it
//! does not, which 7.9 leaves open). Each hart makes far fewer than 719
//! fresh epochs in a run, so none comes round (packed.rs).
//!
//! A block run either layout declines (`Memory::copy_trytes`: `TryteRam`
//! declines one over decoded code or another hart's reservation) is made
//! a tryte at a time, as the hart then makes it.

use detrytus_core::bus::PAGE;
use detrytus_core::memory::Context;
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::{Ram, TryteRam};

/// Page 2's centre: the runs keep to page 2 and the words near its top.
const W: i64 = 2 * PAGE;
const TOP: i64 = W + (PAGE - 1) / 2;
const HARTS: [i64; 7] = [0, 1, -1, 2, -2, 364, -364];

/// A small seeded generator (xorshift), so a failure names its seed.
struct Seeded(u64);

impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> i64 {
        (self.next() % n) as i64
    }

    /// An address near page 2's centre or near its top.
    fn addr(&mut self) -> i64 {
        if self.below(4) == 0 { TOP - self.below(12) } else { W - 20 + self.below(40) }
    }

    /// A word's address (its middle tryte) among those.
    fn word(&mut self) -> i64 {
        let a = self.addr();
        a + 1 - (a + 1).rem_euclid(3)
    }

    fn value(&mut self, trits: u32) -> i64 {
        let half = (3_i64.pow(trits) - 1) / 2;
        self.below(2 * half as u64 + 1) - half
    }
}

/// A hart's copy: the block run, or a tryte at a time if `ram` declines.
fn copy<R: Ram>(ram: &mut R, ctx: &mut Context, from: i64, to: i64, k: i64, down: bool) {
    if !ram.copy_trytes(ctx, from, to, k, down) {
        for j in 0..k {
            let d = if down { -j } else { j };
            let tryte = ram.get(from + d);
            ram.store(ctx, to + d, 1, tryte);
        }
    }
}

/// A hart's fill, likewise.
fn fill<R: Ram>(ram: &mut R, ctx: &mut Context, to: i64, k: i64, tryte: i64) {
    if !ram.fill_trytes(ctx, to, k, tryte) {
        for j in 0..k {
            ram.store(ctx, to + j, 1, tryte);
        }
    }
}

/// One run of `ops` accesses from `seed`.
fn run(seed: u64, ops: usize) {
    let mut g = Seeded(seed);
    let (mut t, mut p) = (TryteRam::default(), PackedRam::new(5));
    let mut ctx: Vec<(Context, Context)> =
        HARTS.iter().map(|&h| (Context::new(h), Context::new(h))).collect();
    // The word each hart's last `lr` reserved, while it may still `sc`.
    let mut reserved: Vec<Option<i64>> = vec![None; HARTS.len()];
    for op in 0..ops {
        let i = g.below(HARTS.len() as u64) as usize;
        let (ct, cp) = &mut ctx[i];
        let at = format!("seed {seed}, op {op}, hart {}", HARTS[i]);
        match g.below(12) {
            0..=2 => {
                // A store, after the hart drops its own reservation.
                assert_eq!(t.take_reservation(ct), p.take_reservation(cp), "{at}: drop");
                reserved[i] = None;
                let (addr, width) = if g.below(2) == 0 { (g.addr(), 1) } else { (g.word(), 3) };
                let addr = if width == 3 && g.below(3) == 0 { addr + 1 } else { addr };
                let addr = addr.min(TOP - width as i64 / 2);
                let v = g.value(if width == 1 { 9 } else { 27 });
                t.store(ct, addr, width, v);
                p.store(cp, addr, width, v);
            }
            3..=4 => {
                let addr = g.word();
                assert_eq!(t.load_reserved(ct, addr), p.load_reserved(cp, addr), "{at}: lr {addr}");
                reserved[i] = Some(addr);
            }
            5..=6 => {
                let addr = reserved[i].take().unwrap_or_else(|| g.word());
                // A third write the value already there, which only the
                // epoch tells from no store (sc_same_value.rs).
                let v = if g.below(3) == 0 { t.word(addr) } else { g.value(27) };
                let (a, b) = (t.store_conditional(ct, addr, v), p.store_conditional(cp, addr, v));
                assert_eq!(a, b, "{at}: sc {addr}");
            }
            7 => {
                assert_eq!(t.take_reservation(ct), p.take_reservation(cp), "{at}: drop");
                reserved[i] = None;
                let (addr, k) = (g.word(), g.value(5));
                let f = |x: i64| detrytus_core::trits::low(x + k, 27);
                assert_eq!(t.update(ct, addr, f), p.update(cp, addr, f), "{at}: amo {addr}");
            }
            8 => {
                assert_eq!(t.take_reservation(ct), p.take_reservation(cp), "{at}: drop");
                reserved[i] = None;
                let (from, to, k, down) = (g.addr(), g.addr(), 1 + g.below(30), g.below(2) == 1);
                copy(&mut t, ct, from, to, k, down);
                copy(&mut p, cp, from, to, k, down);
            }
            9 => {
                assert_eq!(t.take_reservation(ct), p.take_reservation(cp), "{at}: drop");
                reserved[i] = None;
                let (to, k, v) = (g.addr(), 1 + g.below(30), g.value(9));
                fill(&mut t, ct, to, k, v);
                fill(&mut p, cp, to, k, v);
            }
            10 => {
                let addr = g.word();
                t.mark_code(addr);
                p.mark_code(addr);
            }
            _ => {
                // A device writes, as a received frame does.
                let (addr, n) = (W - 20 + g.below(30), 1 + g.below(9));
                let trytes: Vec<i64> = (0..n).map(|_| g.value(9)).collect();
                t.dma_in(addr, trytes.iter().copied());
                p.dma_in(addr, trytes.iter().copied());
            }
        }
        for (j, (ct, cp)) in ctx.iter().enumerate() {
            assert_eq!(
                t.holds_reservation(ct),
                p.holds_reservation(cp),
                "{at}: hart {} holds",
                HARTS[j]
            );
        }
        assert_eq!(t.code_writes(), p.code_writes(), "{at}: code writes");
        for page in 0..=5 {
            let (a, b) = (t.code_writes_on(page), p.code_writes_on(page));
            assert_eq!(a, b, "{at}: code writes on page {page}");
            // On one thread every write is settled as soon as it is made.
            let settled = (t.code_writes_settled_on(page), p.code_writes_settled_on(page));
            assert_eq!(settled, (a, b), "{at}: settled code writes on page {page}");
        }
    }
    for a in (W - 25..W + 25).chain(TOP - 15..=TOP + 30) {
        assert_eq!(
            (t.get(a), t.word(a.min(TOP - 1))),
            (p.get(a), p.word(a.min(TOP - 1))),
            "seed {seed}: at {a}"
        );
    }
    let (mut a, mut b) = (Vec::new(), Vec::new());
    t.dma_page_out(2, &mut a);
    p.dma_page_out(2, &mut b);
    assert!(a == b, "seed {seed}: page 2");
}

#[test]
fn seeded_runs_agree_on_both_layouts() {
    for seed in 1..=200_u64 {
        run(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), 2_000);
    }
}

/// The RAM's count of code writes, then pages 2's and 3's.
fn counts<R: Ram>(ram: &R) -> (u64, u64, u64) {
    (ram.code_writes(), ram.code_writes_on(2), ram.code_writes_on(3))
}

/// A code write on page 2 leaves page 3's marks current: a store over a
/// word decoded on page 3 still counts, on page 3 alone, and so does a
/// block read over page 3 (#203). Once a page was written, its own
/// marks have gone.
fn marks_stay_current_per_page<R: Ram>(mut ram: R) {
    let ctx = &mut Context::new(0);
    let (p, q) = (W, W + PAGE);
    ram.mark_code(p);
    ram.mark_code(q);
    ram.mark_code(q + 3);
    ram.store(ctx, p, 3, 1);
    assert_eq!(counts(&ram), (1, 1, 0), "page 2 written");
    ram.store(ctx, q, 3, 1);
    assert_eq!(counts(&ram), (2, 1, 1), "page 3's mark was current");
    ram.store(ctx, q + 3, 3, 1);
    assert_eq!(counts(&ram), (2, 1, 1), "page 3's marks went with its write");
    ram.store(ctx, p, 3, 2);
    assert_eq!(counts(&ram), (2, 1, 1), "page 2's went with its own");
    ram.mark_code(p);
    ram.mark_code(q);
    ram.store(ctx, p, 1, 3);
    ram.dma_page_in(3, &[0; PAGE as usize]);
    assert_eq!(counts(&ram), (4, 2, 2), "a block read of page 3 after a write on 2");
}

#[test]
fn marks_stay_current_per_page_on_both_layouts() {
    marks_stay_current_per_page(TryteRam::default());
    marks_stay_current_per_page(PackedRam::new(5));
}

/// A word store that spans two pages, over decoded words on both, is a
/// code write on each.
fn a_store_over_code_on_two_pages_counts_on_each<R: Ram>(mut ram: R) {
    ram.mark_code(TOP - 1);
    ram.mark_code(TOP + 2);
    ram.store(&mut Context::new(0), TOP, 3, 1);
    assert_eq!(counts(&ram), (2, 1, 1));
}

#[test]
fn a_store_over_code_on_two_pages_counts_on_each_on_both_layouts() {
    a_store_over_code_on_two_pages_counts_on_each(TryteRam::default());
    a_store_over_code_on_two_pages_counts_on_each(PackedRam::new(5));
}
