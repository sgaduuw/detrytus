//! A funnel shift past 128 bits on a width that is not a power of two,
//! with a constant count (#153 review). WIDE_BITS is 256, so `i129` is a
//! type the translator takes, and LangRef takes the count mod 129.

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

#[test]
fn a_constant_funnel_shift_past_128_bits_takes_its_count_mod_the_width() {
    // (op, count as written, want). fshl takes a = 1, b = 0 and fshr
    // a = 0, b = 2^20, each loaded from a global, so only the count is a
    // constant. 8 mod 129 = 8, 134 mod 129 = 5, and -1 is 2^129 - 1,
    // which is 7 mod 129.
    let cases = [
        ("fshl", "8", 1u64 << 8),
        ("fshl", "134", 1 << 5),
        ("fshl", "-1", 1 << 7),
        ("fshr", "8", 1 << 12),
        ("fshr", "134", 1 << 15),
        ("fshr", "-1", 1 << 13),
    ];
    let mut body = String::from(
        "start:\n  %w = load i32, ptr @one\n  %one = zext i32 %w to i129\n  %x = load i32, ptr @big\n  %big = zext i32 %x to i129\n  br label %c0\n",
    );
    for (k, (op, count, want)) in cases.iter().enumerate() {
        let (a, b) = if *op == "fshl" { ("%one", "0") } else { ("0", "%big") };
        body += &format!(
            "c{k}:\n  %r{k} = call i129 @llvm.{op}.i129(i129 {a}, i129 {b}, i129 {count})\n  %ok{k} = icmp eq i129 %r{k}, {want}\n  br i1 %ok{k}, label %c{}, label %bad{k}\nbad{k}:\n  ret i32 {}\n",
            k + 1,
            k + 1
        );
    }
    body += &format!("c{}:\n  ret i32 0\n", cases.len());
    let src = format!(
        "declare i129 @llvm.fshl.i129(i129, i129, i129)\ndeclare i129 @llvm.fshr.i129(i129, i129, i129)\n@one = global i32 1\n@big = global i32 1048576\ndefine i32 @main(i32 %argc, ptr %argv) {{\n{body}}}\n"
    );
    assert_eq!(run_ir(&src), 0, "case numbers are 1-based");
}

#[test]
fn an_all_ones_constant_count_wraps_exactly_where_two_to_the_w_stops_fitting_an_i128() {
    // The count is held as an i128, so all ones is -1 at every width.
    // i127 is the first odd width whose 2^w does not fit one; i255 the
    // widest the translator takes. 2^127 - 1 is 1 mod 127 and 2^255 - 1
    // is 127 mod 255 (2^7 is 1 mod 127 and 2^8 is 1 mod 255). fshl(1, 0, c)
    // is 1 << c, so shifting it down by c - 1 leaves 2 only for the
    // right c.
    for (w, c) in [(127u32, 1u32), (255, 127)] {
        let ty = format!("i{w}");
        let src = format!(
            "declare {ty} @llvm.fshl.{ty}({ty}, {ty}, {ty})\n@one = global i32 1\n\
             define i32 @main(i32 %argc, ptr %argv) {{\n  %w = load i32, ptr @one\n  %one = zext i32 %w to {ty}\n  \
             %r = call {ty} @llvm.fshl.{ty}({ty} %one, {ty} 0, {ty} -1)\n  %d = lshr {ty} %r, {}\n  \
             %t = trunc {ty} %d to i32\n  %ok = icmp eq i32 %t, 2\n  %x = select i1 %ok, i32 0, i32 1\n  ret i32 %x\n}}\n",
            c - 1
        );
        assert_eq!(run_ir(&src), 0, "fshl.{ty}(1, 0, -1)");
    }
}
