//! An integer whose width is not a whole number of bytes, loaded from a
//! global it was initialised in, is the value in the type's own bits
//! (LangRef, `load`: the bits past the width are not part of the value).
//! A load does not mask, so a global's bytes must be canonical in the
//! width, as a store writes them. `bytes` once wrote a negative
//! initializer sign-extended to the whole bytes, and the load kept the
//! bits above the width.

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
    match machine.run(5_000_000) {
        Outcome::Exit { code, .. } => code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_odd_width_integer_initialised_negative_loads_as_its_width() {
    // `@g = global iN -1`, loaded and zero-extended: 2^N - 1. Byte
    // widths (8, 16, 24) beside them hold already.
    let mut wrong = Vec::new();
    for w in [4u32, 8, 9, 12, 16, 17, 20, 23, 24, 25, 31] {
        let src = format!(
            "@g = global i{w} -1\n\
             define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n\
             \x20 %v = load i{w}, ptr @g\n  %z = zext i{w} %v to i32\n  ret i32 %z\n}}\n"
        );
        let got = run_ir(&src);
        let want = (1i64 << w) - 1;
        if got != want {
            wrong.push(format!("i{w}: {got}, not {want}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("; "));
}

#[test]
fn a_wide_odd_width_integer_initialised_negative_loads_as_its_width() {
    // The same past 32 bits: the bits above the width, read through a
    // zext to i128, are 0. i40 and i64 (whole bytes) beside them.
    let mut wrong = Vec::new();
    for w in [33u32, 36, 40, 44, 57, 63, 64] {
        let src = format!(
            "@g = global i{w} -1\n\
             define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n\
             \x20 %v = load i{w}, ptr @g\n  %z = zext i{w} %v to i128\n\
             \x20 %h = lshr i128 %z, {w}\n  %ok = icmp eq i128 %h, 0\n\
             \x20 %r = zext i1 %ok to i32\n  ret i32 %r\n}}\n"
        );
        if run_ir(&src) != 1 {
            wrong.push(format!("i{w}"));
        }
    }
    assert!(wrong.is_empty(), "bits above the width set: {}", wrong.join(", "));
}

#[test]
fn odd_width_fields_of_a_struct_and_an_array_initialised_negative_load_as_their_width() {
    // The aggregate path writes each field through the same arm: an
    // i20 field in a struct (after an i8, so it is not at offset 0),
    // an array of i12, and a packed struct holding an i4 and an i9.
    let src = "\
@s = global { i8, i20, i33 } { i8 -1, i20 -1, i33 -1 }
@a = global [3 x i12] [i12 -1, i12 -2, i12 5]
@p = global <{ i4, i9 }> <{ i4 -1, i9 -3 }>
define i32 @main(i32 %argc, ptr %argv) {
start:
  %f1 = getelementptr { i8, i20, i33 }, ptr @s, i32 0, i32 1
  %v1 = load i20, ptr %f1
  %z1 = zext i20 %v1 to i32
  %f2 = getelementptr { i8, i20, i33 }, ptr @s, i32 0, i32 2
  %v2 = load i33, ptr %f2
  %z2 = zext i33 %v2 to i64
  %h2 = lshr i64 %z2, 32
  %a0 = getelementptr [3 x i12], ptr @a, i32 0, i32 0
  %w0 = load i12, ptr %a0
  %y0 = zext i12 %w0 to i32
  %a1 = getelementptr [3 x i12], ptr @a, i32 0, i32 1
  %w1 = load i12, ptr %a1
  %y1 = zext i12 %w1 to i32
  %a2 = getelementptr [3 x i12], ptr @a, i32 0, i32 2
  %w2 = load i12, ptr %a2
  %y2 = zext i12 %w2 to i32
  %q0 = load i4, ptr @p
  %u0 = zext i4 %q0 to i32
  %pp = getelementptr <{ i4, i9 }>, ptr @p, i32 0, i32 1
  %q1 = load i9, ptr %pp
  %u1 = zext i9 %q1 to i32
  ; a checksum of the values, each in its own width
  %c1 = icmp eq i32 %z1, 1048575
  %c2 = icmp eq i64 %h2, 1
  %c3 = icmp eq i32 %y0, 4095
  %c4 = icmp eq i32 %y1, 4094
  %c5 = icmp eq i32 %y2, 5
  %c6 = icmp eq i32 %u0, 15
  %c7 = icmp eq i32 %u1, 509
  %r1 = and i1 %c1, %c2
  %r2 = and i1 %r1, %c3
  %r3 = and i1 %r2, %c4
  %r4 = and i1 %r3, %c5
  %r5 = and i1 %r4, %c6
  %r6 = and i1 %r5, %c7
  %r = zext i1 %r6 to i32
  ret i32 %r
}
";
    assert_eq!(run_ir(src), 1);
}

#[test]
fn a_past_128_odd_width_integer_initialised_negative_has_no_bits_above_its_width() {
    // Past 128 bits `v` is an i128, sign-extended to the whole width;
    // the bytes above the width must still be zero.
    let mut wrong = Vec::new();
    for w in [130u32, 150, 200] {
        let src = format!(
            "@g = global i{w} -1\n\
             define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n\
             \x20 %v = load i{w}, ptr @g\n  %z = zext i{w} %v to i256\n\
             \x20 %h = lshr i256 %z, {w}\n  %ok = icmp eq i256 %h, 0\n\
             \x20 %r = zext i1 %ok to i32\n  ret i32 %r\n}}\n"
        );
        if run_ir(&src) != 1 {
            wrong.push(format!("i{w}"));
        }
    }
    assert!(wrong.is_empty(), "bits above the width set: {}", wrong.join(", "));
}

#[test]
fn an_odd_width_integer_between_64_and_128_bits_initialised_negative_has_no_bits_above_its_width() {
    let mut wrong = Vec::new();
    for w in [65u32, 100, 127, 128] {
        let src = format!(
            "@g = global i{w} -1\n\
             define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n\
             \x20 %v = load i{w}, ptr @g\n  %z = zext i{w} %v to i256\n\
             \x20 %h = lshr i256 %z, {w}\n  %ok = icmp eq i256 %h, 0\n\
             \x20 %r = zext i1 %ok to i32\n  ret i32 %r\n}}\n"
        );
        if run_ir(&src) != 1 {
            wrong.push(format!("i{w}"));
        }
    }
    assert!(wrong.is_empty(), "bits above the width set: {}", wrong.join(", "));
}

#[test]
fn an_odd_width_initializer_other_than_minus_one_loads_as_its_value() {
    let cases = [
        ("i20", "74565", "i32", "74565"),
        ("i20", "-74565", "i32", "974011"),
        ("i44", "-4886718345", "i64", "17587299326071"),
    ];
    let mut wrong = Vec::new();
    for (t, v, wide, want) in cases {
        let src = format!(
            "@g = global {t} {v}\n\
             define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n\
             \x20 %v = load {t}, ptr @g\n  %z = zext {t} %v to {wide}\n\
             \x20 %ok = icmp eq {wide} %z, {want}\n\
             \x20 %r = zext i1 %ok to i32\n  ret i32 %r\n}}\n"
        );
        if run_ir(&src) != 1 {
            wrong.push(format!("{t} {v}"));
        }
    }
    assert!(wrong.is_empty(), "loads wrong: {}", wrong.join(", "));
}

#[test]
fn a_past_128_integer_initialised_positive_has_no_bits_above_the_i128() {
    // 3 * 2^120 in i130 and 2^126 in i150: every bit from 128 up is zero.
    let cases = [
        ("i130", "3987683987354747618711421180841033728", 120, 3),
        ("i150", "85070591730234615865843651857942052864", 126, 1),
    ];
    let mut wrong = Vec::new();
    for (t, v, at, want) in cases {
        let src = format!(
            "@g = global {t} {v}\n\
             define i32 @main(i32 %argc, ptr %argv) {{\nstart:\n\
             \x20 %v = load {t}, ptr @g\n  %z = zext {t} %v to i256\n\
             \x20 %h = lshr i256 %z, {at}\n  %ok = icmp eq i256 %h, {want}\n\
             \x20 %r = zext i1 %ok to i32\n  ret i32 %r\n}}\n"
        );
        if run_ir(&src) != 1 {
            wrong.push(format!("{t} {v}"));
        }
    }
    assert!(wrong.is_empty(), "wrong bits: {}", wrong.join(", "));
}

#[test]
fn a_ptrtoint_initializer_to_a_narrow_width_keeps_exactly_its_low_bits() {
    // @y on a 2^20 boundary, so 0xDA5A5 past it has exactly those low
    // 20 bits: the i20 keeps 0xDA5A5 (bits 16 to 19 are 1101), the i4
    // keeps 5. Both live in one global emitted before @y.
    let src = "\
@g = global { i20, i4 } { i20 ptrtoint (ptr getelementptr (i8, ptr @y, i32 894373) to i20), i4 ptrtoint (ptr getelementptr (i8, ptr @y, i32 894373) to i4) }
@y = global i32 0, align 1048576
define i32 @main(i32 %argc, ptr %argv) {
start:
  %v = load i20, ptr @g
  %z = zext i20 %v to i32
  %ok1 = icmp eq i32 %z, 894373
  %hp = getelementptr { i20, i4 }, ptr @g, i32 0, i32 1
  %w = load i4, ptr %hp
  %x = zext i4 %w to i32
  %ok2 = icmp eq i32 %x, 5
  %ok = and i1 %ok1, %ok2
  %r = zext i1 %ok to i32
  ret i32 %r
}
";
    assert_eq!(run_ir(src), 1);
}
