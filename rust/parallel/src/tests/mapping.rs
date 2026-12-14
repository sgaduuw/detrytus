//! From instruction to Port call (#114, stage 4): which `Memory` call
//! each ordering instruction makes, with which arguments, as a hart
//! runs it on a Port. The litmus table (litmus.rs) calls the Port
//! directly, and a guest program cannot see a wrong mapping (a
//! `fence w, r` decoded as `fence r, w` still runs, with a weaker
//! barrier), so this pins it: one instruction is stepped on a
//! recording `Memory` around a Port, and its calls are compared.

use detrytus_asm::assemble;
use detrytus_core::alu;
use detrytus_core::hart::Hart;
use detrytus_core::isa::{FENCE_ALL, TMAX};

use super::*;

/// Where the data word is, and what it holds before the instruction.
const DATA: i64 = 19683;
const OLD: i64 = 7;
/// The source register's value (t1).
const SRC: i64 = 5;

/// `fence`'s sets (isa.md 7.12): one trit each.
const R: i64 = 1;
const W: i64 = 3;
const I: i64 = 9;
const O: i64 = 27;

/// A `Memory` call that orders or reaches memory, as the hart made it.
/// The rest (fetches, `check`, the reservation queries, code marks,
/// `time`) are not recorded.
#[derive(Debug, PartialEq, Eq)]
enum Call {
    Read(i64, u32),
    Write(i64, u32, i64),
    /// An AMO's one access: the word, the value it held, the value
    /// written back.
    Update(i64, i64, i64),
    Lr(i64),
    Sc(i64, i64),
    Fence(i64, i64),
    FenceI,
    Run,
}

/// A Port that notes each call it is given.
struct Recording {
    port: Port,
    calls: Vec<Call>,
}

impl Memory for Recording {
    fn read(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        width: u32,
        access: Access,
    ) -> Result<i64, BusError> {
        if access != Access::Fetch {
            self.calls.push(Call::Read(addr, width));
        }
        self.port.read(ctx, addr, width, access)
    }

    fn write(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        width: u32,
        value: i64,
    ) -> Result<(), BusError> {
        self.calls.push(Call::Write(addr, width, value));
        self.port.write(ctx, addr, width, value)
    }

    fn walk_read(&self, addr: i64, width: u32) -> Result<i64, BusError> {
        self.port.walk_read(addr, width)
    }

    fn update(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        f: impl Fn(i64) -> i64,
    ) -> Result<i64, BusError> {
        let old = self.port.update(ctx, addr, &f)?;
        self.calls.push(Call::Update(addr, old, f(old)));
        Ok(old)
    }

    fn check(&self, addr: i64, access: Access) -> Result<(), BusError> {
        self.port.check(addr, access)
    }

    fn is_ram(&self, addr: i64) -> bool {
        self.port.is_ram(addr)
    }

    fn is_memory(&self, addr: i64, store: bool) -> bool {
        self.port.is_memory(addr, store)
    }

    fn copy_trytes(&mut self, ctx: &mut Context, from: i64, to: i64, k: i64, down: bool) -> bool {
        self.calls.push(Call::Run);
        self.port.copy_trytes(ctx, from, to, k, down)
    }

    fn fill_trytes(&mut self, ctx: &mut Context, to: i64, k: i64, tryte: i64) -> bool {
        self.calls.push(Call::Run);
        self.port.fill_trytes(ctx, to, k, tryte)
    }

    fn read_trytes<const N: usize>(
        &mut self,
        first: i64,
        chunks: i64,
        each: impl FnMut(&[i16; N]),
    ) -> bool {
        self.calls.push(Call::Run);
        self.port.read_trytes(first, chunks, each)
    }

    fn load_reserved(&mut self, ctx: &mut Context, addr: i64) -> Result<i64, BusError> {
        self.calls.push(Call::Lr(addr));
        self.port.load_reserved(ctx, addr)
    }

    fn store_conditional(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        value: i64,
    ) -> Result<bool, BusError> {
        self.calls.push(Call::Sc(addr, value));
        self.port.store_conditional(ctx, addr, value)
    }

    fn holds_reservation(&self, ctx: &Context) -> bool {
        self.port.holds_reservation(ctx)
    }

    fn take_reservation(&mut self, ctx: &mut Context) -> bool {
        self.port.take_reservation(ctx)
    }

    fn mark_code(&mut self, addr: i64) {
        self.port.mark_code(addr);
    }

    fn code_writes(&self) -> u64 {
        self.port.code_writes()
    }

    fn fence(&mut self, pred: i64, succ: i64) {
        self.calls.push(Call::Fence(pred, succ));
        self.port.fence(pred, succ);
    }

    fn fence_i(&mut self) -> bool {
        self.calls.push(Call::FenceI);
        self.port.fence_i()
    }

    fn time(&self, cached: i64) -> i64 {
        self.port.time(cached)
    }
}

/// Run `before` (each line an instruction), then `insn`, on a hart over
/// a recording Port, with t0 holding `DATA`'s address, t1 `SRC`, t3
/// `OLD` and the word at `DATA` `OLD`: the calls `insn` made, and the
/// hart after it.
fn calls(before: &str, insn: &str) -> (Vec<Call>, Hart) {
    let source = format!(
        "        li    t0, {DATA}\n        li    t1, {SRC}\n        li    t3, {OLD}\n\
         {before}\nunder:  {insn}\n"
    );
    let image = assemble(&source, None).unwrap_or_else(|e| panic!("{insn}: {e:?}"));
    let mut m = Parallel::new(2, 1, 1);
    for (&addr, &tryte) in &image.trytes {
        m.bus().poke(addr, tryte);
    }
    poke_word(&mut m, DATA, OLD);
    let under = image.labels["under"] as i64;
    let mut memory =
        Recording { port: Port::new(Arc::clone(&m.shared), Fpu::default()), calls: Vec::new() };
    let mut hart = Hart::new(1);
    while hart.pc != under {
        hart.step(&mut memory).expect("the setup runs");
    }
    memory.calls.clear();
    hart.step(&mut memory).expect("the instruction runs");
    assert_ne!(hart.pc, under, "{insn} retired");
    (memory.calls, hart)
}

/// `fence pred, succ` hands the Port its sets as they are written, pred
/// first: swapped, a `fence w, r` would get a Release barrier where it
/// needs a full one.
#[test]
fn a_fence_hands_the_port_pred_and_succ_as_written() {
    let fences = [
        ("fence", FENCE_ALL, FENCE_ALL),
        ("fence w, r", W, R),
        ("fence r, w", R, W),
        ("fence w, w", W, W),
        ("fence r, r", R, R),
        ("fence rw, rw", R + W, R + W),
        ("fence w, o", W, O),
        ("fence i, r", I, R),
        ("fence o, i", O, I),
    ];
    for (insn, pred, succ) in fences {
        assert_eq!(calls("", insn).0, [Call::Fence(pred, succ)], "{insn}");
    }
}

/// `fence.i` asks the Port, which says the hart's decoded code may be
/// stale; `fence.vm` orders every set, as a `fence` with all of them.
#[test]
fn fence_i_and_fence_vm_reach_the_port() {
    assert_eq!(calls("", "fence.i").0, [Call::FenceI]);
    for insn in ["fence.vm zero, zero", "fence.vm t0, zero", "fence.vm zero, t1"] {
        assert_eq!(calls("", insn).0, [Call::Fence(FENCE_ALL, FENCE_ALL)], "{insn}");
    }
}

/// Every `lr` is one `load_reserved`, every `sc` whose reservation holds
/// one `store_conditional`, whatever their `aq` and `rl`: the Port
/// orders both as strongly as any of them asks (platform.md, Fences).
#[test]
fn lr_and_sc_reach_the_port_as_one_call_each_whatever_their_ordering() {
    for suffix in ["", ".aq", ".rl", ".aqrl"] {
        let lr = format!("lr{suffix} a0, (t0)");
        let (calls_lr, hart) = calls("", &lr);
        assert_eq!(calls_lr, [Call::Lr(DATA)], "{lr}");
        assert_eq!(hart.reg("a0"), Some(OLD), "{lr}");
        let sc = format!("sc{suffix} a1, t1, (t0)");
        let (calls_sc, hart) = calls("        lr    a0, (t0)", &sc);
        assert_eq!(calls_sc, [Call::Sc(DATA, SRC)], "{sc}");
        assert_eq!(hart.reg("a1"), Some(0), "{sc} stored");
    }
}

/// Every AMO, `cas` included, is one `update` of the word, whatever its
/// `aq` and `rl`, with nothing else around it: the Port's update is a
/// sequentially consistent host read-modify-write, which orders as much
/// as any of them asks.
#[test]
fn every_amo_reaches_the_port_as_one_update_whatever_its_ordering() {
    let amos = [
        ("amoswap", "a0, t1, (t0)", SRC),
        ("amoadd", "a0, t1, (t0)", OLD + SRC),
        ("amomin", "a0, t1, (t0)", SRC.min(OLD)),
        ("amomax", "a0, t1, (t0)", SRC.max(OLD)),
        ("amotlut", "a0, t1, (t0), tmax", alu::tlut(OLD, SRC, TMAX)),
        ("cas", "t3, t1, (t0)", SRC),
    ];
    for suffix in ["", ".aq", ".rl", ".aqrl"] {
        for (op, operands, new) in amos {
            let insn = format!("{op}{suffix} {operands}");
            assert_eq!(calls("", &insn).0, [Call::Update(DATA, OLD, new)], "{insn}");
        }
    }
}

/// `wrs` is no memory operation (isa.md 7.9): it reaches nothing,
/// though here it does wait. That it orders nothing too is this
/// emulator's design, not the ISA's: isa.md does not forbid a barrier
/// in `wrs`, and this pins that none was added.
#[test]
fn wrs_makes_no_access_and_no_barrier() {
    let (calls, hart) = calls("        lr    a0, (t0)", "wrs   zero");
    assert!(hart.waiting(), "it waits on its reservation");
    assert_eq!(calls, []);
}
