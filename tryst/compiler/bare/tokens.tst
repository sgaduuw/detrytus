// Writes tokens as the Rust's `{:?}` writes its own, so that the Rust side
// of the comparison is that alone, and no field can be left out.

use asm::names::Names;
use disk::Out;
use front::known;
use front::lex::Tok;
use front::lex::Token;

// `[a, b]`: `n` of them, each written by `f`.
pub fn all[F: Fn(inout Out, Word)](inout w: Out, n: Word, f: F) {
    w.write("[");
    for i in 0..n {
        if i > 0 { w.write(", "); }
        f(inout w, i);
    }
    w.write("]");
}

pub fn tokens(names: Names, toks: [Token], inout w: Out) {
    all(inout w, toks.len(), fn(inout w, i) {
        w.write("Token { tok: ");
        match toks[i].tok {
            Tok::Ident(n) => write(inout w, "Ident(\"{}\")", names.text(n)),
            Tok::Int(n) => write(inout w, "Int({})", n),
            Tok::Float(n) => write(inout w, "Float(\"{}\")", names.text(n)),
            Tok::Str(n) => { w.write("Str("); trytes(names, n, inout w); w.write(")"); }
            Tok::Char(c) => write(inout w, "Char({})", c),
            Tok::Fixed(k) => {
                w.write(if known::is_keyword(k) { "Keyword" } else { "Punct" });
                write(inout w, "(\"{}\")", names.text(k));
            }
        }
        write(inout w, ", line: {} }}", toks[i].line);
    });
}

pub fn trytes(names: Names, n: Word, inout w: Out) {
    let s = names.text(n);
    all(inout w, s.len(), fn(inout w, i) write(inout w, "{}", s[i]));
}
