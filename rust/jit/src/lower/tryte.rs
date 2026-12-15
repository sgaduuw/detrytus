//! The lowering for rounds mode's RAM, `TryteRam`: a page slot holds
//! the address of the page's centre tryte, an `i16`, and an inline
//! access reads or writes its trytes in place. Moved here unchanged from
//! `compile` (#114, stage 5); tests/clif/tryte.clif pins what it builds.

use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{BlockArg, FuncRef, InstBuilder, Value, types};

use detrytus_core::bus::PAGE;
use detrytus_core::isa::{Decoded, Kind};
use detrytus_core::ram::TryteRam;
use detrytus_core::trits::TRYTE_MOD;

use super::Lower;
use crate::{
    BINARY, BINARY_SIGNED, Gen, INV3, NETWORK, PAGE_SLOTS, REFUSED, SLOT_BYTES, SLOT_HOST,
};

impl Lower for TryteRam {
    fn access(
        g: &mut Gen<'_>,
        cx: Value,
        load: FuncRef,
        store: FuncRef,
        d: &Decoded,
        pc: i64,
        next: i64,
    ) {
        let (regs, trusted) = (g.regs, g.trusted);
        match d.op.kind {
            Kind::Bld | Kind::Blds => {
                let signed = d.op.kind == Kind::Blds;
                let a = g.reg(regs, d.rs1);
                let addr = g.b.ins().iadd_imm_s(a, d.imm);
                let addr = g.reduce(addr);
                let (host, fast, slow) = find_page(g, addr, BINARY, false);
                let join = g.b.create_block();
                g.b.append_block_param(join, types::I64);
                g.b.switch_to_block(fast);
                // t0 + t1*256 + t2*256^2 + t3*256^3, the top byte
                // signed for blds (alu::binary_join).
                let mut v = g.b.ins().sload16(types::I64, trusted, host, 6);
                if signed {
                    let big = g.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, v, 128);
                    let less = g.b.ins().iadd_imm_s(v, -256);
                    v = g.b.ins().select(big, less, v);
                }
                for k in [2, 1, 0] {
                    let t = g.b.ins().sload16(types::I64, trusted, host, 2 * k);
                    let up = g.b.ins().imul_imm_s(v, 256);
                    v = g.b.ins().iadd(up, t);
                }
                g.b.ins().jump(join, &[BlockArg::Value(v)]);
                g.b.switch_to_block(slow);
                let code = if signed { BINARY_SIGNED } else { BINARY };
                let w = g.b.ins().iconst(types::I64, code);
                let call = g.b.ins().call(load, &[cx, addr, w]);
                let v = g.b.inst_results(call)[0];
                let refused = g.b.ins().icmp_imm_s(IntCC::Equal, v, REFUSED);
                g.exit_if(refused, 0, pc);
                g.b.ins().jump(join, &[BlockArg::Value(v)]);
                g.b.switch_to_block(join);
                let v = g.b.block_params(join)[0];
                g.set(regs, d.rd, v);
            }
            Kind::Bst => {
                let (a, value) = (g.reg(regs, d.rs1), g.reg(regs, d.rs2));
                let addr = g.b.ins().iadd_imm_s(a, d.imm);
                let addr = g.reduce(addr);
                let (host, fast, slow) = find_page(g, addr, BINARY, true);
                let join = g.b.create_block();
                g.b.switch_to_block(fast);
                // The bytes of value mod 2^32, low first
                // (alu::binary_split): in two's complement the
                // low 32 bits are exactly that.
                for k in 0..BINARY {
                    let shifted = g.b.ins().ushr_imm_s(value, 8 * k);
                    let byte = g.b.ins().band_imm_s(shifted, 255);
                    g.b.ins().istore16(trusted, byte, host, 2 * k as i32);
                }
                g.b.ins().jump(join, &[]);
                g.b.switch_to_block(slow);
                let w = g.b.ins().iconst(types::I64, BINARY);
                let call = g.b.ins().call(store, &[cx, addr, w, value]);
                let status = g.b.inst_results(call)[0];
                let refused = g.b.ins().icmp_imm_s(IntCC::Equal, status, 1);
                g.exit_if(refused, 0, pc);
                let ends = g.b.ins().icmp_imm_s(IntCC::Equal, status, 2);
                g.exit_if(ends, 1, next);
                g.b.ins().jump(join, &[]);
                g.b.switch_to_block(join);
            }
            Kind::Bldn | Kind::Bldnh => {
                let n = if d.op.kind == Kind::Bldn { 4 } else { 2 };
                let a = g.reg(regs, d.rs1);
                let addr = g.b.ins().iadd_imm_s(a, d.imm);
                let addr = g.reduce(addr);
                let (host, fast, slow) = find_page(g, addr, n, false);
                let join = g.b.create_block();
                g.b.append_block_param(join, types::I64);
                g.b.switch_to_block(fast);
                // Most significant first (alu::network_join).
                let mut v = g.b.ins().sload16(types::I64, trusted, host, 0);
                for k in 1..n as i32 {
                    let t = g.b.ins().sload16(types::I64, trusted, host, 2 * k);
                    let up = g.b.ins().imul_imm_s(v, 256);
                    v = g.b.ins().iadd(up, t);
                }
                g.b.ins().jump(join, &[BlockArg::Value(v)]);
                g.b.switch_to_block(slow);
                let w = g.b.ins().iconst(types::I64, NETWORK + n);
                let call = g.b.ins().call(load, &[cx, addr, w]);
                let v = g.b.inst_results(call)[0];
                let refused = g.b.ins().icmp_imm_s(IntCC::Equal, v, REFUSED);
                g.exit_if(refused, 0, pc);
                g.b.ins().jump(join, &[BlockArg::Value(v)]);
                g.b.switch_to_block(join);
                let v = g.b.block_params(join)[0];
                g.set(regs, d.rd, v);
            }
            Kind::Bstn | Kind::Bstnh => {
                let n = if d.op.kind == Kind::Bstn { 4 } else { 2 };
                let (a, value) = (g.reg(regs, d.rs1), g.reg(regs, d.rs2));
                let addr = g.b.ins().iadd_imm_s(a, d.imm);
                let addr = g.reduce(addr);
                let (host, fast, slow) = find_page(g, addr, n, true);
                let join = g.b.create_block();
                g.b.switch_to_block(fast);
                // The low 8n bits of the two's complement value,
                // most significant byte first (alu::network_split).
                for k in 0..n {
                    let shifted = g.b.ins().ushr_imm_s(value, 8 * (n - 1 - k));
                    let byte = g.b.ins().band_imm_s(shifted, 255);
                    g.b.ins().istore16(trusted, byte, host, 2 * k as i32);
                }
                g.b.ins().jump(join, &[]);
                g.b.switch_to_block(slow);
                let w = g.b.ins().iconst(types::I64, NETWORK + n);
                let call = g.b.ins().call(store, &[cx, addr, w, value]);
                let status = g.b.inst_results(call)[0];
                let refused = g.b.ins().icmp_imm_s(IntCC::Equal, status, 1);
                g.exit_if(refused, 0, pc);
                let ends = g.b.ins().icmp_imm_s(IntCC::Equal, status, 2);
                g.exit_if(ends, 1, next);
                g.b.ins().jump(join, &[]);
                g.b.switch_to_block(join);
            }
            Kind::Lt | Kind::Lw => {
                let width = if d.op.kind == Kind::Lt { 1 } else { 3 };
                let a = g.reg(regs, d.rs1);
                let addr = g.b.ins().iadd_imm_s(a, d.imm);
                let addr = g.reduce(addr);
                let (host, fast, slow) = find_page(g, addr, width, false);
                let join = g.b.create_block();
                g.b.append_block_param(join, types::I64);
                g.b.switch_to_block(fast);
                let v = if width == 1 {
                    g.b.ins().sload16(types::I64, trusted, host, 0)
                } else {
                    let lo = g.b.ins().sload16(types::I64, trusted, host, -2);
                    let mid = g.b.ins().sload16(types::I64, trusted, host, 0);
                    let hi = g.b.ins().sload16(types::I64, trusted, host, 2);
                    let v = g.b.ins().imul_imm_s(hi, TRYTE_MOD);
                    let v = g.b.ins().iadd(v, mid);
                    let v = g.b.ins().imul_imm_s(v, TRYTE_MOD);
                    g.b.ins().iadd(v, lo)
                };
                g.b.ins().jump(join, &[BlockArg::Value(v)]);
                g.b.switch_to_block(slow);
                let w = g.b.ins().iconst(types::I64, width);
                let call = g.b.ins().call(load, &[cx, addr, w]);
                let v = g.b.inst_results(call)[0];
                let refused = g.b.ins().icmp_imm_s(IntCC::Equal, v, REFUSED);
                g.exit_if(refused, 0, pc);
                g.b.ins().jump(join, &[BlockArg::Value(v)]);
                g.b.switch_to_block(join);
                let v = g.b.block_params(join)[0];
                g.set(regs, d.rd, v);
            }
            Kind::St | Kind::Sw => {
                let width = if d.op.kind == Kind::St { 1 } else { 3 };
                let (a, value) = (g.reg(regs, d.rs1), g.reg(regs, d.rs2));
                let addr = g.b.ins().iadd_imm_s(a, d.imm);
                let addr = g.reduce(addr);
                let (host, fast, slow) = find_page(g, addr, width, true);
                let join = g.b.create_block();
                g.b.switch_to_block(fast);
                // The value's trytes, low first, as Bus::write
                // splits it.
                let (rest, lo) = g.split(value);
                if width == 1 {
                    g.b.ins().istore16(trusted, lo, host, 0);
                } else {
                    let (rest, mid) = g.split(rest);
                    let (_, hi) = g.split(rest);
                    g.b.ins().istore16(trusted, lo, host, -2);
                    g.b.ins().istore16(trusted, mid, host, 0);
                    g.b.ins().istore16(trusted, hi, host, 2);
                }
                g.b.ins().jump(join, &[]);
                g.b.switch_to_block(slow);
                let w = g.b.ins().iconst(types::I64, width);
                let call = g.b.ins().call(store, &[cx, addr, w, value]);
                let status = g.b.inst_results(call)[0];
                let refused = g.b.ins().icmp_imm_s(IntCC::Equal, status, 1);
                g.exit_if(refused, 0, pc);
                let ends = g.b.ins().icmp_imm_s(IntCC::Equal, status, 2);
                g.exit_if(ends, 1, next);
                g.b.ins().jump(join, &[]);
                g.b.switch_to_block(join);
            }
            kind => unreachable!("{kind:?} is not a load or a store"),
        }
    }
}

/// Look up the page an access of `width` trytes at addr reaches.
/// Ends in a branch to `fast`, where the host address of addr's
/// tryte is the value returned, when the page is known and a word
/// is aligned; otherwise to `slow`, which must make the access
/// through the core. Leaves neither block current.
fn find_page(
    g: &mut Gen<'_>,
    addr: Value,
    width: i64,
    store: bool,
) -> (Value, cranelift_codegen::ir::Block, cranelift_codegen::ir::Block) {
    let (vpage, offset) = g.split(addr);
    let table = if store { g.store_pages } else { g.load_pages };
    let index = g.b.ins().band_imm_s(vpage, PAGE_SLOTS as i64 - 1);
    let index = g.b.ins().imul_imm_s(index, SLOT_BYTES);
    let index = if g.ptr == types::I64 { index } else { g.b.ins().ireduce(g.ptr, index) };
    let slot = g.b.ins().iadd(table, index);
    let known = g.b.ins().load(types::I64, g.trusted, slot, 0);
    let hit = g.b.ins().icmp(IntCC::Equal, known, vpage);
    let hit = if width != 1 && width != 3 {
        // A binary access (4 trytes, or 2 for bldnh and bstnh)
        // starts at addr: its last tryte must be in the page too, or
        // the slow path makes it, all or nothing.
        let inside =
            g.b.ins().icmp_imm_s(IntCC::SignedLessThanOrEqual, offset, PAGE / 2 - (width - 1));
        g.b.ins().band(hit, inside)
    } else if width == 3 {
        // Aligned: addr, and so its offset, a multiple of 3; offset
        // + PAGE/2 + 2 is one too and never negative.
        let x = g.b.ins().iadd_imm_s(offset, PAGE / 2 + 2);
        let x = g.b.ins().imul_imm_s(x, INV3 as i64);
        let aligned =
            g.b.ins().icmp_imm_s(IntCC::UnsignedLessThanOrEqual, x, (u64::MAX / 3) as i64);
        g.b.ins().band(hit, aligned)
    } else {
        hit
    };
    let (fast, slow, found) = (g.b.create_block(), g.b.create_block(), g.b.create_block());
    g.b.ins().brif(hit, found, &[], slow, &[]);
    g.b.switch_to_block(found);
    let centre = g.b.ins().load(g.ptr, g.trusted, slot, SLOT_HOST);
    let bytes = g.b.ins().imul_imm_s(offset, 2);
    let bytes = if g.ptr == types::I64 { bytes } else { g.b.ins().ireduce(g.ptr, bytes) };
    let host = g.b.ins().iadd(centre, bytes);
    g.b.ins().jump(fast, &[]);
    (host, fast, slow)
}
