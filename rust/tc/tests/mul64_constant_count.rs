//! #147: a 64-bit multiply by a constant is not a full multiply. It
//! neither counts toward `ll$mul64` nor goes to it, so a module with one
//! full multiply and multiplies by constants does the full one in line.

use std::path::Path;

use detrytus_core::{Machine, Outcome};

fn translate(src: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ll");
    let bare = dir.join("bare.s").display().to_string();
    detrytus_tc::ll::translate_text(src, &[bare])
        .unwrap_or_else(|e| panic!("does not translate: {e}"))
        .assembly
}

fn run_asm(asm: &str) -> i64 {
    let image = detrytus_asm::assemble(asm, None)
        .unwrap_or_else(|e| panic!("does not assemble: {e}\n{asm}"));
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
fn multiplies_by_a_constant_do_not_count_toward_the_64_bit_helper() {
    // @f: the module's one full multiply. @k1, @k2: by constants past
    // 32 bits, either side.
    let src = "define i64 @f(i64 %x, i64 %y) noinline {\nstart:\n\
               \x20 %p = mul i64 %x, %y\n  ret i64 %p\n}\n\
               define i64 @k1(i64 %x) noinline {\nstart:\n\
               \x20 %p = mul i64 %x, 4294967297\n  ret i64 %p\n}\n\
               define i64 @k2(i64 %x) noinline {\nstart:\n\
               \x20 %p = mul i64 8589934593, %x\n  ret i64 %p\n}\n\
               define i32 @main(i32 %argc, ptr %argv) {\nstart:\n\
               \x20 %a = call i64 @f(i64 -1, i64 -4)\n\
               \x20 %b = call i64 @k1(i64 -1)\n\
               \x20 %c = call i64 @k2(i64 -1)\n\
               \x20 %s = add i64 %a, %b\n  %t = add i64 %s, %c\n\
               \x20 %r = trunc i64 %t to i32\n  ret i32 %r\n}\n";
    let asm = translate(src);
    assert!(!asm.contains("ll$mul64"), "no helper in the module:\n{asm}");
    // 4 + (-4294967297) + (-8589934593), truncated to i32: 4 - 1 - 1.
    assert_eq!(run_asm(&asm), 2);
}
