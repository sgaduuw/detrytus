//! `extern static NAME: T;` (docs/tryst.md section 28): data written in
//! assembly under that name, read and written only in `unsafe`.

mod common;

use common::*;

const HOST: &str = "
        .section data, 78732
HOST_WORDS:
        .word 4, 5, 6
HOST_ONE:
        .word 11
";

fn runs(body: &str) -> i64 {
    let src =
        format!("extern static HOST_WORDS: [Word; 3];\nextern static HOST_ONE: Word;\n{body}");
    // The extra assembly goes after the program's, so its section is the
    // program's: put the host's data in a RAM page of its own.
    let (mut machine, assembly) = load_with(&src, HOST);
    match machine.run(STEPS) {
        detrytus_core::Outcome::Exit { code, .. } => code,
        other => panic!("{other:?}\n{assembly}"),
    }
}

#[test]
fn an_extern_static_is_read_and_written_in_unsafe() {
    let body = "fn main() -> Word {
        unsafe {
            HOST_WORDS[1] = HOST_WORDS[1] + HOST_ONE;
            HOST_WORDS[0] + HOST_WORDS[1] + HOST_WORDS[2]
        }
    }";
    assert_eq!(runs(body), 4 + 16 + 6);
}

#[test]
fn an_extern_static_is_reached_by_its_name_as_written() {
    let asm = compiled("extern static HOST_ONE: Word;\nfn main() -> Word { unsafe { HOST_ONE } }")
        .assembly;
    assert!(asm.contains("la    ") && asm.contains(", HOST_ONE"), "{asm}");
    assert!(!asm.contains("HOST_ONE:"), "the program defines it:\n{asm}");
}

#[test]
fn an_extern_static_needs_unsafe() {
    let e = refused("extern static HOST_ONE: Word;\nfn main() -> Word { HOST_ONE }");
    assert!(e.contains("extern static") && e.contains("unsafe"), "{e}");
    let e = refused("extern static HOST_ONE: Word;\nfn main() { HOST_ONE = 1; }");
    assert!(e.contains("unsafe"), "{e}");
}

#[test]
fn an_extern_static_has_no_initialiser() {
    let e = refused("extern static X: Word = 1;\nfn main() {}");
    assert!(e.contains("initialiser") || e.contains("`;`"), "{e}");
}

#[test]
fn an_extern_static_is_an_array_or_a_primitive() {
    let e = refused("struct P { a: Word }\nextern static X: P;\nfn main() {}");
    assert!(e.contains("extern static") && e.contains("array or a primitive"), "{e}");
    let e = refused("extern static X: [(Word, Word); 2];\nfn main() {}");
    assert!(e.contains("array or a primitive"), "{e}");
}

#[test]
fn two_declarations_of_one_name_must_agree() {
    let e = refused("extern static X: Word;\nextern static X: [Word; 2];\nfn main() {}");
    assert!(e.contains("`X`"), "{e}");
}

#[test]
fn a_definition_may_not_take_an_extern_statics_name() {
    let e = refused("extern static X: Word;\nstatic X: Word = 1;\nfn main() {}");
    assert!(e.contains("`X`"), "{e}");
}

#[test]
fn the_start_codes_names_stay_taken() {
    let e = refused("extern static putc: Word;\nfn main() {}");
    assert!(e.contains("putc"), "{e}");
}
