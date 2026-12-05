//! The assembler refuses register combinations that decode makes
//! illegal (isa.md 7.8 lwm/swm, 7.14 block operations), with and
//! without automatic bundling, instead of emitting a word that traps
//! at run time or panicking. The same holds for older rules on operand
//! values that the syntax alone does not catch.

use detrytus_asm::assemble;

const ILLEGAL: &[&str] = &[
    "tmove a1, a1, a2",
    "bsum  a1, a2, a2",
    "tfill r0, a1, a2",
    "tcmp  a1, r0, a2",
    "tscan a1, a2, r0",
    "wsum  a1, r0, a2",
    "lwm   a3, a0, (sp)",
    "swm   r13, r-13, (sp)",
    // fn[9] of a tlut table and the trits above a CSR number must be 0.
    "tlut  a0, a1, a2, 19683",
    "csrrw a0, 9842, a1",
];

fn outcome(src: &str) -> Result<Result<(), String>, ()> {
    let src = src.to_string();
    std::panic::catch_unwind(move || assemble(&src, None).map(|_| ()).map_err(|e| e.message))
        .map_err(|_| ())
}

#[test]
fn legal_neighbours_assemble() {
    for insn in [
        "tmove a1, a2, a3",
        "tfill a1, r0, a3",
        "tscan a1, r0, a3",
        "lwm a0, a3, (sp)",
        "lwm a3, a3, (sp)",
        "swm r-13, r13, (sp)",
        "stx a3, (a1, a2)",
        "tlut a0, a1, a2, 9841",
    ] {
        assert_eq!(outcome(&format!("        {insn}\n")), Ok(Ok(())), "{insn}");
        let bundled = format!("        .compress\n        {insn}\n        addi a0, a0, 1\n");
        assert_eq!(outcome(&bundled), Ok(Ok(())), "{insn} under .compress");
    }
}

#[test]
fn illegal_register_forms_are_refused() {
    for insn in ILLEGAL {
        let got = outcome(&format!("        {insn}\n"));
        assert!(matches!(got, Ok(Err(_))), "{insn}: {got:?} (want an assembly error)");
    }
    assert_eq!(
        outcome("        tmove a1, a1, a2\n"),
        Ok(Err("tmove: rd, rs1 and rs2 must be three different registers".into()))
    );
    assert_eq!(
        outcome("        lwm a3, a0, (sp)\n"),
        Ok(Err("lwm: rd must not be above rs2".into()))
    );
}

#[test]
fn illegal_register_forms_are_refused_under_compress() {
    for insn in ILLEGAL {
        let got = outcome(&format!("        .compress\n        {insn}\n        addi a0, a0, 1\n"));
        assert!(matches!(got, Ok(Err(_))), "{insn}: {got:?} (Err(()) is a panic)");
    }
}
