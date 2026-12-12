//! Every width the in-line variable `shl` serves (21..=32), at every
//! count up to past the width: exact within it, 0 and no trap past it
//! (#151). Its own target so the run stays one program per width.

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

/// `k`-th case: load a and n from globals (no constant to fold), narrow
/// to `ty`, then `body` computes `%r{k}` of `ty`; compare with `want`.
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
    let signed =
        |v: u128| if v >> (bits - 1) == 1 { v as i128 - (1i128 << bits) } else { v as i128 };
    code += body;
    code += &format!(
        "  %ok{k} = icmp eq {ty} %r{k}, {}\n  br i1 %ok{k}, label %c{}, label %bad{k}\nbad{k}:\n  ret i32 {}\n",
        signed(want),
        k + 1,
        k + 1
    );
    (globals, code)
}

fn program(cases: Vec<(String, String)>) -> String {
    let n = cases.len();
    let (mut g, mut b) = (String::new(), String::from("start:\n  br label %c0\n"));
    for (gg, bb) in cases {
        g += &gg;
        b += &bb;
    }
    b += &format!("c{n}:\n  ret i32 0\n");
    format!("{g}define i32 @main(i32 %argc, ptr %argv) {{\n{b}}}\n")
}

#[test]
fn a_variable_shl_is_exact_below_the_width_and_never_traps_past_it_on_every_width_of_that_arm() {
    // Every width the in-line variable arm serves (21..=32: MAX_BITS),
    // every count from 0 to bits + 3 and some huge ones.
    for bits in 21u32..=32 {
        let ty = format!("i{bits}");
        let max = (1u128 << bits) - 1;
        let mut counts: Vec<u128> = (0..=bits as u128 + 3).collect();
        counts.extend([1 << (bits - 1), max]);
        let vals = [max, 0x5a5a_5a5a & max, 1, 1 << (bits - 1), max - 1];
        let mut cases = Vec::new();
        let mut want_of = Vec::new();
        for &n in &counts {
            for &a in &vals {
                let k = cases.len();
                let want = if n < bits as u128 { (a << n) & max } else { 0 };
                let body = format!(
                    "  %in{k} = icmp ult {ty} %v{k}_1, {bits}\n  %s{k} = shl {ty} %v{k}_0, %v{k}_1\n  %r{k} = select i1 %in{k}, {ty} %s{k}, {ty} 0\n"
                );
                cases.push(case_ir(bits, k, &[a, n], &body, want));
                want_of.push((a, n));
            }
        }
        let failed = run_ir(&program(cases));
        assert_eq!(
            failed,
            0,
            "shl {ty}: (a, n) = {:x?}",
            want_of.get((failed - 1).max(0) as usize)
        );
    }
}
