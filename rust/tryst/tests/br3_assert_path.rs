mod common;
use common::*;

/// The br3 reach check quotes the source path in an `.assert` string, so
/// a path holding a backslash or a quote must still assemble.
#[test]
fn a_trit_match_assembles_whatever_its_file_is_called() {
    let src =
        "fn f(t: Trit) -> Word { match t { Trit::Neg => 1, Trit::Zero => 2, Trit::Pos => 3 } }
               fn main() -> Word { f(Trit::Pos) }";
    for name in ["b\\x.tst", "q\"x.tst"] {
        let out = with_files(&[(name, src)], |p| detrytus_tryst::compile(p))
            .unwrap_or_else(|e| panic!("{name}: does not compile: {e}"));
        let image = detrytus_asm::assemble(&out.assembly, Some("main.s"));
        assert!(image.is_ok(), "{name}: {}", image.err().unwrap());
    }
}
