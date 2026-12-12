//! `llvm.fshl` and `llvm.fshr` on every kind of width, a constant and a
//! variable count, checked against LangRef (#153). The count is taken
//! mod the width, which a mask does only for a power of two. Its own
//! target so each run stays one small program per width and operation.

use std::path::Path;

use detrytus_core::{Machine, Outcome};

fn run_ir(src: &str) -> i64 {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let bare = dir.join("bare.s").display().to_string();
    let out = detrytus_tc::ll::translate_text(src, &[bare])
        .unwrap_or_else(|e| panic!("does not translate: {e}"));
    let image = detrytus_asm::assemble(&out.assembly, None)
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{}", out.assembly));
    let mut machine = Machine::with_harts(10, 1, 1);
    for (addr, tryte) in image.trytes {
        machine.bus.poke(addr, tryte);
    }
    match machine.run(20_000_000) {
        Outcome::Exit { code, .. } => code,
        other => panic!("{other:?}"),
    }
}

fn signed(bits: u32, v: u128) -> i128 {
    if v >> (bits - 1) == 1 { v as i128 - (1i128 << bits) } else { v as i128 }
}

/// Case `k`: load the operands `vals` from globals (nothing for the
/// translator to fold), narrow them to `iBITS`, then `body` computes
/// `%r{k}`; compare it with `want`. A failing case returns `k + 1`.
fn case_ir(bits: u32, k: usize, vals: &[u128], body: &str, want: u128) -> (String, String) {
    let ty = format!("i{bits}");
    let mut globals = String::new();
    let mut code = format!("c{k}:\n");
    for (j, &v) in vals.iter().enumerate() {
        globals += &format!("@g{k}_{j} = global i32 {}\n", v as u32 as i32);
        code += &format!("  %w{k}_{j} = load i32, ptr @g{k}_{j}\n");
        if bits < 32 {
            code += &format!("  %v{k}_{j} = trunc i32 %w{k}_{j} to {ty}\n");
        } else {
            code += &format!("  %v{k}_{j} = add i32 %w{k}_{j}, 0\n");
        }
    }
    code += body;
    code += &format!(
        "  %ok{k} = icmp eq {ty} %r{k}, {}\n  br i1 %ok{k}, label %c{}, label %bad{k}\nbad{k}:\n  ret i32 {}\n",
        signed(bits, want),
        k + 1,
        k + 1
    );
    (globals, code)
}

fn program(decl: &str, cases: Vec<(String, String)>) -> String {
    let n = cases.len();
    let (mut g, mut b) = (String::new(), String::from("start:\n  br label %c0\n"));
    for (gg, bb) in cases {
        g += &gg;
        b += &bb;
    }
    b += &format!("c{n}:\n  ret i32 0\n");
    format!("{decl}\n{g}define i32 @main(i32 %argc, ptr %argv) {{\n{b}}}\n")
}

/// LangRef: fshl(a, b, c) is the top `w` bits of (a:b) << (c mod w).
fn fshl_ref(a: u128, b: u128, c: u128, w: u32) -> u128 {
    let m = (1u128 << w) - 1;
    let s = (c % w as u128) as u32;
    if s == 0 { a } else { ((a << s) | (b >> (w - s))) & m }
}

/// LangRef: fshr(a, b, c) is the low `w` bits of (a:b) >> (c mod w).
fn fshr_ref(a: u128, b: u128, c: u128, w: u32) -> u128 {
    let m = (1u128 << w) - 1;
    let s = (c % w as u128) as u32;
    if s == 0 { b } else { ((a << (w - s)) | (b >> s)) & m }
}

/// Every count that tells the mod from a mask: 0, 1, w - 1, w, w + 1,
/// 2w, and all ones (the largest count the type holds).
fn counts(w: u32) -> Vec<u128> {
    let w = w as u128;
    vec![0, 1, w - 1, w, w + 1, 2 * w, (1u128 << w) - 1]
}

/// Operand pairs: a lone bit moving, a bit at the top, equal operands
/// (a rotate), all ones against zero, and two unlike patterns.
fn operands(w: u32) -> Vec<(u128, u128)> {
    let m = (1u128 << w) - 1;
    vec![
        (1, 0),
        (0, 1 << (w - 1)),
        (0x123456 & m, 0x123456 & m),
        (m, 0),
        (0xabcdef & m, 0x13579b & m),
    ]
}

/// Run `op` on width `w`, with the count as a variable or a literal,
/// over every count and operand pair; a failure names its case.
fn check(op: &str, w: u32, constant_count: bool) {
    let reference = if op == "fshl" { fshl_ref } else { fshr_ref };
    let ty = format!("i{w}");
    let mut cases = Vec::new();
    let mut seen = Vec::new();
    for c in counts(w) {
        for (a, b) in operands(w) {
            let k = cases.len();
            let (vals, count) = if constant_count {
                (vec![a, b], signed(w, c).to_string())
            } else {
                (vec![a, b, c], format!("%v{k}_2"))
            };
            let body = format!(
                "  %r{k} = call {ty} @llvm.{op}.{ty}({ty} %v{k}_0, {ty} %v{k}_1, {ty} {count})\n"
            );
            cases.push(case_ir(w, k, &vals, &body, reference(a, b, c, w)));
            seen.push((a, b, c));
        }
    }
    let decl = format!("declare {ty} @llvm.{op}.{ty}({ty}, {ty}, {ty})");
    let failed = run_ir(&program(&decl, cases));
    let kind = if constant_count { "constant" } else { "variable" };
    assert_eq!(
        failed,
        0,
        "{kind} {op}.{ty} (a, b, c) = {:x?}",
        seen.get((failed - 1).max(0) as usize)
    );
}

/// Widths that are not a power of two: the mask is wrong for these.
const ODD: [u32; 4] = [24, 21, 31, 12];
/// Controls: a power of two keeps its mask, so these must keep passing.
const POW2: [u32; 2] = [16, 32];

#[test]
fn a_variable_fshl_takes_its_count_mod_the_width_on_a_width_that_is_not_a_power_of_two() {
    for w in ODD {
        check("fshl", w, false);
    }
}

#[test]
fn a_constant_fshl_takes_its_count_mod_the_width_on_a_width_that_is_not_a_power_of_two() {
    for w in ODD {
        check("fshl", w, true);
    }
}

#[test]
fn a_variable_fshr_takes_its_count_mod_the_width_on_a_width_that_is_not_a_power_of_two() {
    for w in ODD {
        check("fshr", w, false);
    }
}

#[test]
fn a_constant_fshr_takes_its_count_mod_the_width_on_a_width_that_is_not_a_power_of_two() {
    for w in ODD {
        check("fshr", w, true);
    }
}

#[test]
fn a_funnel_shift_on_a_power_of_two_width_still_takes_its_count_mod_the_width() {
    for w in POW2 {
        for op in ["fshl", "fshr"] {
            for constant in [false, true] {
                check(op, w, constant);
            }
        }
    }
}
