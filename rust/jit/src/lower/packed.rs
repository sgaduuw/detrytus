//! The lowering for parallel mode's RAM, `PackedRam`, which rounds mode
//! runs too (`run --ram packed`): a page slot holds the address of the
//! page's first word, a host `u64` with a word's three trytes in 15-bit
//! lanes and a reservation epoch above them (packed.rs), and an inline
//! access reads or writes whole host words (#114, stage 5, PR 3).
//!
//! - Loads, and stores of a whole word, are plain aligned 64-bit
//!   accesses, the instructions a `Relaxed` atomic compiles to
//!   (decision 7). A word store writes all three lanes and no epoch.
//! - Stores of part of a word (`st`, and the binary and network
//!   stores, a tryte at a time) are a compare-and-swap loop on the
//!   word, as `PackedRam::store_tryte`'s, so that under threads another
//!   hart's store to the word's other lanes is never lost (decision 6).
//!   Each writes through an epoch and clears it in the same access, as
//!   `store_tryte` does; if any did, a cold helper counts the break and
//!   tells the memory (`helper_cleared`: on a `Port`, harts in `wrs` are
//!   woken), and the block and the run end after the store. A binary
//!   store's trytes are thus each written once, whatever another hart's
//!   `lr` does between them (#114, stage 5, PR 4: Granny's I2 on PR 3,
//!   where a store that met an epoch part-way was redone whole by the
//!   core, writing its first trytes twice).
//! - A word store is a plain load and store: a word holding an epoch
//!   is left to the core, as a page miss is, whose store clears it and
//!   counts the break. Any store to a decoded word whose marks are
//!   current (`PackedRam::is_code`) is left to the core likewise, which
//!   counts the code write; the helper ends the block, or the run,
//!   after it (decision 5, (a)). The marks are checked against
//!   the count the call began with (`Ctx::code_writes`): in rounds
//!   mode it cannot move during a call; under threads it can, and marks
//!   made at a newer count go to the core, which checks them exactly.
//!
//! The layout's offsets and widths are packed.rs's (`packed::jit`).

use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{Block, BlockArg, FuncRef, InstBuilder, Value, types};

use detrytus_core::bus::PAGE;
use detrytus_core::isa::{Decoded, Kind};
use detrytus_core::packed::{PackedRam, jit as layout};
use detrytus_core::trits::TRYTE_MOD;

use super::Lower;
use crate::{
    BINARY, BINARY_SIGNED, CTX_CODE_WRITES, Gen, INV3, NETWORK, PAGE_SLOTS, REFUSED, SLOT_BYTES,
    SLOT_HOST,
};

/// A lane's bits.
const MASK: i64 = (1 << layout::LANE) - 1;
/// How far a lane's top bit is below the host word's: a tryte shifted
/// left so its top bit is the word's, then right by this, arithmetically.
const TOP: i64 = 64 - layout::LANE as i64;
/// A tryte's index in its page (0 to PAGE - 1) times WORD_MAGIC, shifted
/// right by WORD_SHIFT, is its word's index: the index divided by 3
/// (3 * WORD_MAGIC is 2^WORD_SHIFT + 1, and the error stays below 1/3
/// over a page; tests::the_word_of_a_tryte_is_its_index_over_three).
const WORD_MAGIC: i64 = 43_691;
const WORD_SHIFT: i64 = 17;

impl Lower for PackedRam {
    /// Parallel mode's layout. On rounds mode's bus (`run --ram packed`)
    /// the memory's `fence` does nothing, as rounds mode is sequentially
    /// consistent, and the call keeps that mode a deterministic test bed
    /// for the code the threads run.
    const FENCE: bool = true;

    fn access(
        g: &mut Gen<'_>,
        cx: Value,
        load: FuncRef,
        store: FuncRef,
        d: &Decoded,
        pc: i64,
        next: i64,
    ) {
        let regs = g.regs;
        match d.op.kind {
            Kind::Bld | Kind::Blds | Kind::Bldn | Kind::Bldnh => {
                let (n, code) = match d.op.kind {
                    Kind::Bld => (BINARY, BINARY),
                    Kind::Blds => (BINARY, BINARY_SIGNED),
                    Kind::Bldn => (4, NETWORK + 4),
                    _ => (2, NETWORK + 2),
                };
                let addr = address(g, d);
                let found = find_page(g, addr, n, false);
                let join = g.b.create_block();
                g.b.append_block_param(join, types::I64);
                g.b.switch_to_block(found.fast);
                let t: Vec<Value> = (0..n).map(|k| load_tryte(g, &found, k)).collect();
                let v = if code == NETWORK + n {
                    // Most significant first (alu::network_join).
                    let mut v = t[0];
                    for &tk in &t[1..] {
                        let up = g.b.ins().imul_imm_s(v, 256);
                        v = g.b.ins().iadd(up, tk);
                    }
                    v
                } else {
                    // t0 + t1*256 + t2*256^2 + t3*256^3, the top byte
                    // signed for blds (alu::binary_join).
                    let mut v = t[3];
                    if code == BINARY_SIGNED {
                        let big = g.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, v, 128);
                        let less = g.b.ins().iadd_imm_s(v, -256);
                        v = g.b.ins().select(big, less, v);
                    }
                    for k in [2, 1, 0] {
                        let up = g.b.ins().imul_imm_s(v, 256);
                        v = g.b.ins().iadd(up, t[k]);
                    }
                    v
                };
                g.b.ins().jump(join, &[BlockArg::Value(v)]);
                slow_load(g, found.slow, cx, load, addr, code, join, pc);
                g.b.switch_to_block(join);
                let v = g.b.block_params(join)[0];
                g.set(regs, d.rd, v);
            }
            Kind::Bst | Kind::Bstn | Kind::Bstnh => {
                let (n, code) = match d.op.kind {
                    Kind::Bst => (BINARY, BINARY),
                    Kind::Bstn => (4, NETWORK + 4),
                    _ => (2, NETWORK + 2),
                };
                let value = g.reg(regs, d.rs2);
                let addr = address(g, d);
                let found = find_page(g, addr, n, true);
                let join = g.b.create_block();
                g.b.switch_to_block(found.fast);
                // At most two words: check both for marks before storing
                // any tryte, so a store the core must make is made whole
                // by it.
                let (first, _) = word_of(g, &found, 0);
                let (last, _) = word_of(g, &found, n - 1);
                let mut leave = g.b.ins().iconst(types::I8, 0);
                for w in [first, last] {
                    let code = marked(g, cx, found.base, w);
                    leave = g.b.ins().bor(leave, code);
                }
                let go = g.b.create_block();
                g.b.ins().brif(leave, found.slow, &[], go, &[]);
                g.b.switch_to_block(go);
                let mut broke = g.b.ins().iconst(types::I8, 0);
                for k in 0..n {
                    // The bytes of value mod 2^32, low first
                    // (alu::binary_split), or of its low 8n bits, most
                    // significant first (alu::network_split): in two's
                    // complement those are exactly its low bits.
                    let shift = if code == BINARY { 8 * k } else { 8 * (n - 1 - k) };
                    let shifted = g.b.ins().ushr_imm_s(value, shift);
                    let byte = g.b.ins().band_imm_s(shifted, 255);
                    let cleared = store_tryte(g, &found, k, byte);
                    broke = g.b.ins().bor(broke, cleared);
                }
                after_clearing(g, cx, broke, next);
                g.b.ins().jump(join, &[]);
                slow_store(g, found.slow, cx, store, addr, code, value, join, pc, next);
                g.b.switch_to_block(join);
            }
            Kind::Lt | Kind::Lw => {
                let width = if d.op.kind == Kind::Lt { 1 } else { 3 };
                let addr = address(g, d);
                let found = find_page(g, addr, width, false);
                let join = g.b.create_block();
                g.b.append_block_param(join, types::I64);
                g.b.switch_to_block(found.fast);
                let v = if width == 1 {
                    load_tryte(g, &found, 0)
                } else {
                    let (_, at) = aligned_word(g, &found);
                    let w = g.b.ins().load(types::I64, g.trusted, at, 0);
                    let lo = lane(g, w, 0);
                    let mid = lane(g, w, 1);
                    let hi = lane(g, w, 2);
                    let v = g.b.ins().imul_imm_s(hi, TRYTE_MOD);
                    let v = g.b.ins().iadd(v, mid);
                    let v = g.b.ins().imul_imm_s(v, TRYTE_MOD);
                    g.b.ins().iadd(v, lo)
                };
                g.b.ins().jump(join, &[BlockArg::Value(v)]);
                slow_load(g, found.slow, cx, load, addr, width, join, pc);
                g.b.switch_to_block(join);
                let v = g.b.block_params(join)[0];
                g.set(regs, d.rd, v);
            }
            Kind::St | Kind::Sw => {
                let width = if d.op.kind == Kind::St { 1 } else { 3 };
                let value = g.reg(regs, d.rs2);
                let addr = address(g, d);
                let found = find_page(g, addr, width, true);
                let join = g.b.create_block();
                g.b.switch_to_block(found.fast);
                // The value's trytes, low first, as Bus::write splits it.
                let (rest, lo) = g.split(value);
                if width == 1 {
                    let (w, _) = word_of(g, &found, 0);
                    let code = marked(g, cx, found.base, w);
                    let go = g.b.create_block();
                    g.b.ins().brif(code, found.slow, &[], go, &[]);
                    g.b.switch_to_block(go);
                    let cleared = store_tryte(g, &found, 0, lo);
                    after_clearing(g, cx, cleared, next);
                } else {
                    let (rest, mid) = g.split(rest);
                    let (_, hi) = g.split(rest);
                    let (w, at) = aligned_word(g, &found);
                    let old = g.b.ins().load(types::I64, g.trusted, at, 0);
                    let held = has_epoch(g, old);
                    let code = marked(g, cx, found.base, w);
                    let leave = g.b.ins().bor(held, code);
                    let go = g.b.create_block();
                    g.b.ins().brif(leave, found.slow, &[], go, &[]);
                    g.b.switch_to_block(go);
                    // packed.rs's `pack`: the three lanes, no epoch.
                    let lo = g.b.ins().band_imm_s(lo, MASK);
                    let mid = g.b.ins().band_imm_s(mid, MASK);
                    let mid = g.b.ins().ishl_imm_s(mid, layout::LANE as i64);
                    let hi = g.b.ins().band_imm_s(hi, MASK);
                    let hi = g.b.ins().ishl_imm_s(hi, 2 * layout::LANE as i64);
                    let new = g.b.ins().bor(lo, mid);
                    let new = g.b.ins().bor(new, hi);
                    g.b.ins().store(g.trusted, new, at, 0);
                }
                g.b.ins().jump(join, &[]);
                slow_store(g, found.slow, cx, store, addr, width, value, join, pc, next);
                g.b.switch_to_block(join);
            }
            kind => unreachable!("{kind:?} is not a load or a store"),
        }
    }
}

/// An access's address: rs1 plus the immediate, in the word range.
fn address(g: &mut Gen<'_>, d: &Decoded) -> Value {
    let a = g.reg(g.regs, d.rs1);
    let addr = g.b.ins().iadd_imm_s(a, d.imm);
    g.reduce(addr)
}

/// A page found, or not, for an access.
struct Found {
    /// The page's first word (in `fast`).
    base: Value,
    /// The access's first tryte, from the page's centre (balanced).
    offset: Value,
    /// For a word access, its word's index plus 1 (the alignment test's
    /// product, which for a multiple of 3 is exactly that).
    word_plus_one: Option<Value>,
    fast: Block,
    slow: Block,
}

/// Look up the page an access of `width` trytes at addr reaches: as
/// TryteRam's `find_page`, the page known and a word aligned, or for a
/// binary access its last tryte in the page, but the slot holds the
/// page's first word. Ends in a branch to `fast` or `slow`; leaves
/// neither current.
fn find_page(g: &mut Gen<'_>, addr: Value, width: i64, store: bool) -> Found {
    let (vpage, offset) = g.split(addr);
    let table = if store { g.store_pages } else { g.load_pages };
    let index = g.b.ins().band_imm_s(vpage, PAGE_SLOTS as i64 - 1);
    let index = g.b.ins().imul_imm_s(index, SLOT_BYTES);
    let index = if g.ptr == types::I64 { index } else { g.b.ins().ireduce(g.ptr, index) };
    let slot = g.b.ins().iadd(table, index);
    let known = g.b.ins().load(types::I64, g.trusted, slot, 0);
    let hit = g.b.ins().icmp(IntCC::Equal, known, vpage);
    let mut word_plus_one = None;
    let hit = if width != 1 && width != 3 {
        // A binary access (4 trytes, or 2 for bldnh and bstnh) starts
        // at addr: its last tryte must be in the page too, or the slow
        // path makes it, all or nothing.
        let inside =
            g.b.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, offset, PAGE / 2 - (width - 1));
        g.b.ins().band(hit, inside)
    } else if width == 3 {
        // Aligned: offset a multiple of 3; offset + PAGE/2 + 2 is one
        // too, never negative, and a third of it is the word's index
        // (offset + PAGE/2 over 3) plus 1.
        let x = g.b.ins().iadd_imm_s(offset, PAGE / 2 + 2);
        let x = g.b.ins().imul_imm_s(x, INV3 as i64);
        word_plus_one = Some(x);
        let aligned =
            g.b.ins().icmp_imm_s(IntCC::UnsignedLessThanOrEqual, x, (u64::MAX / 3) as i64);
        g.b.ins().band(hit, aligned)
    } else {
        hit
    };
    let (fast, slow, found) = (g.b.create_block(), g.b.create_block(), g.b.create_block());
    g.b.ins().brif(hit, found, &[], slow, &[]);
    g.b.switch_to_block(found);
    let base = g.b.ins().load(g.ptr, g.trusted, slot, SLOT_HOST);
    g.b.ins().jump(fast, &[]);
    Found { base, offset, word_plus_one, fast, slow }
}

/// The host address of word `w` (an index) of the page at base.
fn word_at(g: &mut Gen<'_>, base: Value, w: Value) -> Value {
    let bytes = g.b.ins().imul_imm_s(w, 8);
    let bytes = if g.ptr == types::I64 { bytes } else { g.b.ins().ireduce(g.ptr, bytes) };
    g.b.ins().iadd(base, bytes)
}

/// A word access's word: (its index, its host address).
fn aligned_word(g: &mut Gen<'_>, found: &Found) -> (Value, Value) {
    let x = found.word_plus_one.expect("a word access");
    let w = g.b.ins().iadd_imm_s(x, -1);
    (w, word_at(g, found.base, w))
}

/// The word holding the access's tryte k: (its index, its host address).
fn word_of(g: &mut Gen<'_>, found: &Found, k: i64) -> (Value, Value) {
    let (w, at, _) = tryte_at(g, found, k);
    (w, at)
}

/// Where the access's tryte k is: its word's index, that word's host
/// address, and its lane (0 low, 2 high), as packed.rs's `at`.
fn tryte_at(g: &mut Gen<'_>, found: &Found, k: i64) -> (Value, Value, Value) {
    let i = g.b.ins().iadd_imm_s(found.offset, PAGE / 2 + k);
    let w = g.b.ins().imul_imm_s(i, WORD_MAGIC);
    let w = g.b.ins().ushr_imm_s(w, WORD_SHIFT);
    let three = g.b.ins().imul_imm_s(w, 3);
    let l = g.b.ins().isub(i, three);
    let at = word_at(g, found.base, w);
    (w, at, l)
}

/// Lane `l` (a constant) of host word w, sign-extended (packed.rs's `lane`).
fn lane(g: &mut Gen<'_>, w: Value, l: i64) -> Value {
    let up = g.b.ins().ishl_imm_s(w, TOP - layout::LANE as i64 * l);
    g.b.ins().sshr_imm_s(up, TOP)
}

/// The access's tryte k, loaded.
fn load_tryte(g: &mut Gen<'_>, found: &Found, k: i64) -> Value {
    let (_, at, l) = tryte_at(g, found, k);
    let w = g.b.ins().load(types::I64, g.trusted, at, 0);
    let by = g.b.ins().imul_imm_s(l, layout::LANE as i64);
    let top = g.b.ins().iconst(types::I64, TOP);
    let by = g.b.ins().isub(top, by);
    let up = g.b.ins().ishl(w, by);
    g.b.ins().sshr_imm_s(up, TOP)
}

/// Store tryte t as the access's tryte k: a compare-and-swap of its
/// word from the word read to that word with the lane replaced and no
/// epoch (packed.rs's `set_lane`), read again and tried again if
/// another thread wrote it first. Like `PackedRam::store_tryte` it
/// clears an epoch the word holds in that same access: whether it did.
/// Leaves the builder after the store.
fn store_tryte(g: &mut Gen<'_>, found: &Found, k: i64, t: Value) -> Value {
    let (_, at, l) = tryte_at(g, found, k);
    let by = g.b.ins().imul_imm_s(l, layout::LANE as i64);
    let lane_bits = g.b.ins().iconst(types::I64, MASK);
    let lane_bits = g.b.ins().ishl(lane_bits, by);
    let keep = g.b.ins().bnot(lane_bits);
    let keep = g.b.ins().band_imm_s(keep, layout::TRYTE_BITS as i64);
    let t = g.b.ins().band_imm_s(t, MASK);
    let t = g.b.ins().ishl(t, by);
    let first = g.b.ins().load(types::I64, g.trusted, at, 0);
    let (again, done) = (g.b.create_block(), g.b.create_block());
    g.b.append_block_param(again, types::I64);
    g.b.ins().jump(again, &[BlockArg::Value(first)]);
    g.b.switch_to_block(again);
    let old = g.b.block_params(again)[0];
    let new = g.b.ins().band(old, keep);
    let new = g.b.ins().bor(new, t);
    let now = g.b.ins().atomic_cas(g.trusted, at, old, new);
    let stored = g.b.ins().icmp(IntCC::Equal, now, old);
    g.b.ins().brif(stored, done, &[], again, &[BlockArg::Value(now)]);
    g.b.switch_to_block(done);
    has_epoch(g, old)
}

/// After tryte stores of the instruction at pc, which goes on at
/// `next`: if `broke`, one cleared an epoch, so call `helper_cleared`,
/// which counts the break, tells the memory and ends the run, and leave
/// after the instruction. Cold: a store meets an epoch only on a word
/// some hart has reserved.
fn after_clearing(g: &mut Gen<'_>, cx: Value, broke: Value, next: i64) {
    let (cold, on) = (g.b.create_block(), g.b.create_block());
    g.b.ins().brif(broke, cold, &[], on, &[]);
    g.b.switch_to_block(cold);
    g.b.set_cold_block(cold);
    let cleared = g.cleared();
    g.b.ins().call(cleared, &[cx]);
    g.leave(1, next);
    g.b.switch_to_block(on);
}

/// Whether host word w holds an epoch: a reservation a store must break.
fn has_epoch(g: &mut Gen<'_>, w: Value) -> Value {
    g.b.ins().icmp_imm_s(IntCC::UnsignedGreaterThan, w, layout::TRYTE_BITS as i64)
}

/// Whether word `w` (an index) of the page at base may be decoded code,
/// so that its store must go to the core: its mark is set and the
/// page's marks were made at the count the call began with
/// (`Ctx::code_writes`) or later. In rounds mode the count cannot move
/// during a call and no page's `code_at` is ever above it, so this is
/// the RAM's own test (`PackedRam::is_code`) exactly. Under threads
/// another hart may move the count and decode the word again during
/// the call; `>=` sends such a store to the core, whose test is exact,
/// where `==` would store over the fresh mark uncounted.
fn marked(g: &mut Gen<'_>, cx: Value, base: Value, w: Value) -> Value {
    let at = g.b.ins().load(types::I64, g.trusted, base, layout::CODE_AT);
    let count = g.b.ins().load(types::I64, g.trusted, cx, CTX_CODE_WRITES);
    let current = g.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, at, count);
    let bits = g.b.ins().ushr_imm_s(w, 6);
    let bits = word_at(g, base, bits);
    let bits = g.b.ins().load(types::I64, g.trusted, bits, layout::CODE);
    let bit = g.b.ins().band_imm_s(w, 63);
    let bits = g.b.ins().ushr(bits, bit);
    let set = g.b.ins().band_imm_s(bits, 1);
    let set = g.b.ins().icmp_imm_s(IntCC::NotEqual, set, 0);
    g.b.ins().band(current, set)
}

/// The load through the core, in `slow`, joining `join` with the value;
/// a refusal ends the block before the instruction.
#[allow(clippy::too_many_arguments)] // the access's parts, as the caller has them
fn slow_load(
    g: &mut Gen<'_>,
    slow: Block,
    cx: Value,
    load: FuncRef,
    addr: Value,
    width: i64,
    join: Block,
    pc: i64,
) {
    g.b.switch_to_block(slow);
    let w = g.b.ins().iconst(types::I64, width);
    let call = g.b.ins().call(load, &[cx, addr, w]);
    let v = g.b.inst_results(call)[0];
    let refused = g.b.ins().icmp_imm_s(IntCC::Equal, v, REFUSED);
    g.exit_if(refused, 0, pc);
    g.b.ins().jump(join, &[BlockArg::Value(v)]);
}

/// The store through the core, in `slow`, joining `join`: a refusal
/// ends the block before the instruction, a store that must end it
/// (it broke a reservation or hit decoded code) after.
#[allow(clippy::too_many_arguments)] // the access's parts, as the caller has them
fn slow_store(
    g: &mut Gen<'_>,
    slow: Block,
    cx: Value,
    store: FuncRef,
    addr: Value,
    width: i64,
    value: Value,
    join: Block,
    pc: i64,
    next: i64,
) {
    g.b.switch_to_block(slow);
    let w = g.b.ins().iconst(types::I64, width);
    let call = g.b.ins().call(store, &[cx, addr, w, value]);
    let status = g.b.inst_results(call)[0];
    let refused = g.b.ins().icmp_imm_s(IntCC::Equal, status, 1);
    g.exit_if(refused, 0, pc);
    let ends = g.b.ins().icmp_imm_s(IntCC::Equal, status, 2);
    g.exit_if(ends, 1, next);
    g.b.ins().jump(join, &[]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_of_a_tryte_is_its_index_over_three() {
        for i in 0..PAGE {
            assert_eq!((i * WORD_MAGIC) >> WORD_SHIFT, i / 3, "{i}");
        }
    }
}
