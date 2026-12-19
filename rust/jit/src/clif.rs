//! The code the JIT builds, pinned: a fixed set of blocks covering every
//! inline load and store, `tlut`, the arithmetic, branches and the
//! helper calls, compiled and compared, as Cranelift IR, with
//! tests/clif/tryte.clif, and on `PackedRam` with tests/clif/packed.clif.
//! Moving code between modules must leave every line the same; a change
//! to what compiled code does shows here first.
//!
//! `UPDATE_CLIF=1 cargo test -p detrytus-jit --lib clif` rewrites the
//! files, for a change that means to alter the code.

use std::cell::RefCell;

use cranelift_codegen::ir::Function;

use detrytus_core::accel::JitMemory;
use detrytus_core::bus::{Bus, page_of};
use detrytus_core::hart::Hart;
use detrytus_core::packed::PackedRam;
use detrytus_core::ram::Ram;

use super::Jit;

thread_local! {
    static BUILT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Keep the IR of a function `compile` just built, before Cranelift
/// compiles it.
pub(crate) fn capture(func: &Function) {
    BUILT.with(|b| b.borrow_mut().push(func.display().to_string()));
}

/// Inline loads of every width, at offsets on both sides of the base,
/// into r0 too, and one whose offset is the largest an immediate holds.
const LOADS: &str = r#"
        lt    a0, 0(t0)
        lt    a1, -5(t1)
        lw    a2, 3(t0)
        lw    a3, -9(t2)
        lw    r0, 0(t0)
        bld   a4, 0(t0)
        blds  a5, 7(t1)
        bldn  s1, 0(t2)
        bldnh s2, -4(t0)
        lw    s3, 21523359(t0)
        jalr  r0, 0(ra)
"#;

/// Inline stores of every width, and of r0.
const STORES: &str = r#"
        st    a0, 0(t0)
        st    a1, -5(t1)
        sw    a2, 3(t0)
        sw    a3, -9(t2)
        sw    r0, 0(t0)
        bst   a4, 0(t0)
        bstn  a5, 7(t1)
        bstnh s1, -4(t2)
        sw    s3, -21523359(t0)
        jalr  r0, 0(ra)
"#;

/// The arithmetic compiled inline, `tlut`, a register-only instruction
/// the core runs (`mulh`), and every kind of branch and jump, with
/// targets inside and outside the block.
const COMPUTE: &str = r#"
top:    add   t0, t1, t2
        sub   t0, t0, r0
        addi  t1, t1, -1
        lui   t2, 5
        auipc t3, 1
        cmp   t4, t0, t1
        cmpi  t4, t4, 7
        min   t5, t0, t1
        max   t6, t0, t1
        mul   a0, t0, t1
        div   a1, t0, t1
        rem   a2, t0, t1
        band  a3, t0, t1
        bor   a4, t0, t1
        bxor  a5, t0, t1
        sel   s1, t0, t1, t2
        tlut  s2, t0, t1, tmin
        tabs  s3, t0
        mulh  s4, t0, t1
        beq   t0, t1, top
        blt   t0, t1, skip
        bge   t0, t1, 81
        br3   t1, top, skip
skip:   jal   ra, top
"#;

/// What the core runs whole (`lwm`, `tmove`), then a CSR access, which
/// ends the block.
const SYSTEM: &str = r#"
        lwm   t3, t5, (t2)
        tmove a2, a1, a3
        csrrw t2, mscratch, s2
"#;

/// A run that reaches the end of its page, where the block ends.
const PAGE_END: &str = r#"
        .org  9834
        addi  t0, t0, 1
        sw    t0, 0(t1)
        addi  t1, t1, 3
"#;

/// Fences, which the packed lowering keeps in place (`Lower::FENCE`):
/// in TryteRam's code the block would end at the first, so this case
/// is in packed.clif only, and tryte.clif stays as it was.
const FENCES: &str = r#"
        fence w, r
        addi  t0, t0, 1
        fence
        fence rw, o
        jalr  r0, 0(ra)
"#;

/// The IR the JIT builds for the code at `entry` in `source`, on a bus
/// of 9 pages on `ram`, with what differs between hosts and runs made
/// the same: the calling convention and the addresses of `tlut` tables.
fn built<R: Ram>(ram: R, source: &str, entry: i64) -> String
where
    Bus<R>: JitMemory,
    <Bus<R> as JitMemory>::Layout: super::lower::Lower,
{
    let image = detrytus_asm::assembler::assemble(source, None).expect("assembles");
    let mut bus = Bus::with_ram(9, &[0], ram);
    for (&addr, &tryte) in &image.trytes {
        bus.poke(addr, tryte);
    }
    let mut hart = Hart::new(0);
    let mut jit = Jit::<Bus<R>>::new();
    let code = Jit::gather(&mut hart, &mut bus, entry);
    BUILT.with(|b| b.borrow_mut().clear());
    // No paging: the entry is its own physical address.
    Jit::track(&mut jit.code, &bus, (entry, entry));
    let block = jit.compile(page_of(entry), code, entry).expect("compiles");
    let mut text = BUILT.with(|b| b.borrow_mut().pop()).expect("one function");
    let conv = jit.isa.default_call_conv().to_string();
    text = text.replace(&format!(" {conv}"), " host");
    for (i, table) in block._tables.iter().enumerate() {
        let at = table.groups().as_ptr() as i64;
        let shown = shown(at);
        assert!(text.contains(&shown), "the table's address {shown} in\n{text}");
        text = text.replace(&shown, &format!("TABLE{i}"));
    }
    text
}

/// A large constant as Cranelift shows it: hex, in groups of 4 digits.
fn shown(v: i64) -> String {
    let hex = format!("{v:x}");
    let hex = format!("{}{hex}", "0".repeat((4 - hex.len() % 4) % 4));
    let groups: Vec<&str> =
        hex.as_bytes().chunks(4).map(|g| std::str::from_utf8(g).unwrap()).collect();
    format!("0x{}", groups.join("_"))
}

const CASES: [(&str, &str, i64); 5] = [
    ("loads", LOADS, 0),
    ("stores", STORES, 0),
    ("compute", COMPUTE, 0),
    ("system", SYSTEM, 0),
    ("page end", PAGE_END, 9834),
];

/// Compare what `build` gives for each case with tests/clif/`file`.
fn matches_the_snapshot(
    file: &str,
    cases: &[(&str, &str, i64)],
    build: impl Fn(&str, i64) -> String,
) {
    let mut all = String::new();
    for &(name, source, entry) in cases {
        all.push_str(&format!("; === {name}\n{}\n", build(source, entry)));
    }
    let path = format!("{}/tests/clif/{file}", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("UPDATE_CLIF").is_some() {
        std::fs::write(&path, &all).expect("writes the snapshot");
    }
    let want = std::fs::read_to_string(&path).expect("the snapshot");
    // Line by line, so a failure names the first line that differs.
    for (i, (got, want)) in all.lines().zip(want.lines()).enumerate() {
        assert_eq!(got, want, "line {} of tests/clif/{file}", i + 1);
    }
    assert_eq!(all.lines().count(), want.lines().count(), "lines in tests/clif/{file}");
}

#[test]
fn the_code_built_matches_the_snapshot() {
    matches_the_snapshot("tryte.clif", &CASES, |source, entry| {
        built(detrytus_core::ram::TryteRam::default(), source, entry)
    });
}

#[test]
fn the_code_built_on_packed_ram_matches_its_snapshot() {
    let mut cases = CASES.to_vec();
    cases.push(("fences", FENCES, 0));
    matches_the_snapshot("packed.clif", &cases, |source, entry| {
        built(PackedRam::new(9), source, entry)
    });
}
