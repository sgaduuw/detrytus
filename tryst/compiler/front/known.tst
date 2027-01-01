// The names the compiler looks for itself, which go in first, so that a
// `match` can be on their numbers: the keywords, the punctuation (lex.rs)
// and what the parser knows by name.

use asm::names;
use asm::names::Names;
use asm::text;

// The assembler has this one already.
pub const DOT: Word = names::HERE;

pub const AS: Word = 25;
pub const BREAK: Word = 26;
pub const CONST: Word = 27;
pub const CONTINUE: Word = 28;
pub const ELSE: Word = 29;
pub const ENUM: Word = 30;
pub const EXTERN: Word = 31;
pub const FALSE: Word = 32;
pub const FN: Word = 33;
pub const FOR: Word = 34;
pub const IF: Word = 35;
pub const IMPL: Word = 36;
pub const IN: Word = 37;
pub const INOUT: Word = 38;
pub const LET: Word = 39;
pub const LOOP: Word = 40;
pub const MATCH: Word = 41;
pub const MOD: Word = 42;
pub const MUT: Word = 43;
pub const PUB: Word = 44;
pub const RETURN: Word = 45;
pub const SELF: Word = 46;
pub const SINK: Word = 47;
pub const STATIC: Word = 48;
pub const STRUCT: Word = 49;
pub const TRAIT: Word = 50;
pub const TRUE: Word = 51;
pub const TYPE: Word = 52;
pub const UNSAFE: Word = 53;
pub const USE: Word = 54;
pub const WHERE: Word = 55;
pub const WHILE: Word = 56;
pub const FROM: Word = 57;
pub const ASYNC: Word = 58;
pub const AWAIT: Word = 59;
pub const DYN: Word = 60;

pub const SHL_SET: Word = 61;           // <<=
pub const SHR_SET: Word = 62;           // >>=
pub const CMP: Word = 63;               // <=>
pub const DOTS: Word = 64;              // ..
pub const COLONS: Word = 65;            // ::
pub const ARROW: Word = 66;             // ->
pub const GIVES: Word = 67;             // =>
pub const SHL: Word = 68;               // <<
pub const SHR: Word = 69;               // >>
pub const LE: Word = 70;                // <=
pub const GE: Word = 71;                // >=
pub const EQ: Word = 72;                // ==
pub const NE: Word = 73;                // !=
pub const AND: Word = 74;               // &&
pub const OR: Word = 75;                // ||
pub const ADD_SET: Word = 76;           // +=
pub const SUB_SET: Word = 77;           // -=
pub const MUL_SET: Word = 78;           // *=
pub const DIV_SET: Word = 79;           // /=
pub const REM_SET: Word = 80;           // %=
pub const TMIN_SET: Word = 81;          // &=
pub const TMAX_SET: Word = 82;          // |=
pub const PLUS: Word = 83;              // +
pub const MINUS: Word = 84;             // -
pub const STAR: Word = 85;              // *
pub const SLASH: Word = 86;             // /
pub const PERCENT: Word = 87;           // %
pub const LT: Word = 88;                // <
pub const GT: Word = 89;                // >
pub const SET: Word = 90;               // =
pub const NOT: Word = 91;               // !
pub const AMP: Word = 92;               // &
pub const BAR: Word = 93;               // |
pub const COLON: Word = 94;             // :
pub const SEMI: Word = 95;              // ;
pub const COMMA: Word = 96;             // ,
pub const QUESTION: Word = 97;          // ?
pub const OPEN: Word = 98;              // (
pub const CLOSE: Word = 99;             // )
pub const OPEN_BRACE: Word = 100;       // {
pub const CLOSE_BRACE: Word = 101;      // }
pub const OPEN_SQUARE: Word = 102;      // [
pub const CLOSE_SQUARE: Word = 103;     // ]
pub const HASH: Word = 104;             // #

pub const CALLS: Word = 105;            // Fn
pub const CALLS_MUT: Word = 106;        // FnMut
pub const CALLS_ONCE: Word = 107;       // FnOnce
pub const CRATE: Word = 108;            // crate
pub const TEST: Word = 109;             // test
pub const DERIVE: Word = 110;           // derive
pub const COPY: Word = 111;             // Copy
pub const CLONE: Word = 112;            // Clone
pub const EQUALS: Word = 113;           // Eq
pub const ORDERS: Word = 114;           // Ord
pub const UNDERSCORE: Word = 115;       // _

pub fn names() -> Names {
    let mut n = Names::new();
    all(inout n, "as break const continue else enum extern false fn for if impl in inout");
    all(inout n, "let loop match mod mut pub return self sink static struct trait true");
    all(inout n, "type unsafe use where while from async await dyn");
    all(inout n, "<<= >>= <=> .. :: -> => << >> <= >= == != && || += -= *= /= %= &= |= +");
    all(inout n, "- * / % < > = ! & | : ; , ? ( ) { } [ ] #");
    all(inout n, "Fn FnMut FnOnce crate test derive Copy Clone Eq Ord _");
    n
}

fn all(inout n: Names, list: [Tryte]) {
    let mut at = 0;
    while at < list.len() { n.id(text::word(list, inout at)); }
}

pub fn is_keyword(n: Word) -> bool { n >= AS && n <= DYN }

pub fn is_punct(n: Word) -> bool { n >= SHL_SET && n <= HASH || n == DOT }

#[test]
fn each_has_its_number() {
    let n = names();
    assert_eq(n.find("as"), AS);
    assert_eq(n.find("dyn"), DYN);
    assert_eq(n.find("<<="), SHL_SET);
    assert_eq(n.find("."), DOT);
    assert_eq(n.find("#"), HASH);
    assert_eq(n.find("Fn"), CALLS);
    assert_eq(n.find("_"), UNDERSCORE);
    assert_eq(n.len(), UNDERSCORE + 1);
}
