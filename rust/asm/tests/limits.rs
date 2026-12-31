//! What the assembler counts in, how far an address reaches, how deep an
//! expression nests, and which characters are more than text
//! (docs/assembler.md, Limits).

use detrytus_asm::link::link;
use detrytus_asm::{Image, assemble, assemble_object};

/// The largest `DWord`, (3^54 - 1) / 2, and the largest `Word`.
const DWORD: i128 = 29_074_868_501_520_029_845_195_084;
const WORD: i128 = 3_812_798_742_493;

fn says(src: &str) -> String {
    match assemble(src, None) {
        Ok(_) => panic!("assembled: {src}"),
        Err(e) => e.message,
    }
}

fn image(src: &str) -> Image {
    assemble(src, None).unwrap_or_else(|e| panic!("{src}: {}", e.message))
}

/// What `text` comes to, through a constant.
fn value(text: &str) -> i128 {
    image(&format!("        .equ x, {text}\n")).symbols["x"]
}

fn refused(text: &str) -> String {
    says(&format!("        .equ x, {text}\n"))
}

#[test]
fn a_literal_reaches_a_dword_in_every_base() {
    let trits = format!("0t{}", "+".repeat(54));
    for text in [DWORD.to_string(), format!("{DWORD:#x}"), trits] {
        assert_eq!(value(&text), DWORD, "{text}");
        assert_eq!(value(&format!("-{text}")), -DWORD, "{text}");
    }
    let past = DWORD + 1;
    assert_eq!(refused(&past.to_string()), format!("number too large: '{past}'"));
    assert_eq!(refused(&format!("{past:#x}")), format!("number too large: '{past:x}'"));
    let trits = format!("0t+{}", "-".repeat(54));
    assert_eq!(refused(&trits), format!("number too large: '{trits}'"));
}

#[test]
fn a_sum_or_product_past_a_dword_is_an_error() {
    assert_eq!(value(&format!("{} + 1", DWORD - 1)), DWORD);
    assert_eq!(value(&format!("1 - {DWORD} - 1")), -DWORD);
    assert_eq!(value(&format!("{} * 2", DWORD / 2)), DWORD);
    for text in [
        format!("{DWORD} + 1"),
        format!("-{DWORD} - 1"),
        format!("{} * 2", DWORD / 2 + 1),
        format!("{DWORD} * -{DWORD}"),
        // The way there counts, not only the end.
        format!("{DWORD} + 1 - 1"),
        format!("{DWORD} > -1"),
    ] {
        assert_eq!(refused(&text), format!("value too large in '{text}'"));
    }
}

#[test]
fn a_distance_past_a_dword_is_an_error_and_not_the_linkers() {
    let want = format!("value too large in '{DWORD}'");
    for insn in [format!("j {DWORD}"), format!("beq a0, a1, {DWORD}"), format!("la a0, {DWORD}")] {
        let src = format!("        .section s, -3\n        {insn}\n");
        assert_eq!(says(&src), want, "{insn}");
        let object = assemble_object(&src, None).map(|_| ());
        assert_eq!(object.unwrap_err().message, want, "{insn}");
    }
    // How often an address is counted is a value too.
    let object = assemble_object(&format!("        .word ext * {DWORD} * 2\n"), None).map(|_| ());
    assert_eq!(object.unwrap_err().message, format!("value too large in 'ext * {DWORD} * 2'"));
    // Under .gp the operand is itself the difference.
    let src = format!("        .gp -1\n        lw a0, {DWORD}\n");
    assert_eq!(says(&src), format!("value too large in '(({DWORD}) - (-1))'"));
}

#[test]
fn an_address_fits_a_word() {
    // The last word whose end, the next free tryte, is still in range.
    let top = WORD - 4;
    assert_eq!(image(&format!("        .org {top}\nx:      nop\n")).labels["x"], top);
    assert_eq!(image(&format!("        .org {}\nx:      nop\n", 1 - WORD)).labels["x"], 1 - WORD);
    for (src, at) in [
        (format!(".org {}", WORD + 2), WORD + 2),
        (format!(".org {}", -WORD - 2), -WORD - 2),
        (format!(".org {top}\nnop\nnop"), WORD + 1),
        (format!(".org {top}\n.word 1, 2"), WORD + 1),
        (format!(".org {top}\n.zero 10"), top + 9),
        (format!(".zero -{WORD}"), -WORD - 1),
        (format!(".org {top}\nnop\n.align 2"), WORD + 5),
        (".word 1\n.align 27".to_string(), 2 * WORD + 1),
        (format!(".word 1\n.balign {DWORD}"), DWORD),
        (format!(".section s, {}", WORD + 2), WORD + 2),
        (format!(".section s, {}, 0", WORD + 2), WORD + 2),
        (format!(".section s, 0, {}", WORD + 2), WORD + 2),
        // It runs in range, and loads past it.
        (format!(".section s, {top}, 0\n.word 1, 2, 3"), WORD + 1),
    ] {
        assert_eq!(says(&src), format!("address {at} is out of range"), "{src}");
    }
    // The linker keeps to it too: a load address, and a part placed after
    // another, wherever it loads and whether or not it holds anything.
    let part = |at: &str, body: &str| format!("        .section s{at}\n{body}\n");
    let nop = "        nop";
    for (srcs, at) in [
        (vec![part(&format!(", {top}, 0"), "        .word 1, 2, 3")], WORD + 1),
        (vec![part(&format!(", {top}"), nop), part("", "        nop\n        nop")], WORD + 4),
        (vec![part(&format!(", 0, {top}"), nop), part("", "        nop\n        nop")], WORD + 4),
        // Nothing past it but a label.
        (vec![part(&format!(", {top}"), nop), part("", "        nop\ny:")], WORD + 1),
    ] {
        let object = |s: &String| ("a.o".to_string(), assemble_object(s, None).unwrap().0);
        let linked = link(&srcs.iter().map(object).collect::<Vec<_>>());
        let want = format!("a.o: address {at} is out of range");
        assert_eq!(linked.map(|_| ()).unwrap_err(), want);
    }
    for (name, n) in [(".words", DWORD), (".words", WORD + 1), (".zero", DWORD), (".zero", -DWORD)]
    {
        let want = format!("{name} {n} is more than the address space holds");
        assert_eq!(says(&format!("        {name} {n}\n")), want);
    }
}

#[test]
fn an_expression_nests_a_hundred_deep() {
    let parens = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
    let signs = |n: usize| format!("{}1", "-".repeat(n));
    assert_eq!(value(&parens(100)), 1);
    assert_eq!(value(&signs(100)), 1);
    // Side by side is not nested.
    assert_eq!(value(&vec!["(1)"; 300].join("+")), 300);
    for text in [parens(101), signs(101), parens(1000), signs(1000), "-(".repeat(51)] {
        assert_eq!(refused(&text), format!("nested more than 100 deep in '{text}'"));
    }
}

#[test]
fn only_ascii_is_more_than_text() {
    // Case.
    assert_eq!(says("        ADDÄ a0\n"), "unknown instruction 'addÄ'");
    // Blanks: a no-break space and U+001F are not, a vertical tab and a
    // form feed are.
    assert_eq!(says("        .word 1,\u{a0}2\n"), "cannot parse '\u{a0}2'");
    let object = assemble_object("        .section s\u{a0}, 0\n        nop\n", None).unwrap().0;
    assert_eq!(detrytus_asm::object::Object::parse(&object.to_text(), "a.o"), Ok(object));
    assert_eq!(says("        .float \u{a0}1\n"), "not a floating point number: '\u{a0}1'");
    assert_eq!(says("        .word 1,\u{1f}2\n"), "cannot parse '\\x1f2'");
    assert_eq!(image("\u{b}.word\u{c}1,\u{b}2\n").trytes.len(), 6);
    // Lines end at LF, CR LF and CR only.
    let text = "        .ascii \"a\u{2028}b\u{85}c\" # \u{2029} nop\r\n        nop\r        nop\n";
    assert_eq!(image(text).trytes.len(), 5 + 6);
    // Only an ASCII letter goes on with a name, so this 1b is a reference.
    assert_eq!(says("        .word ä1b\n"), "no local label 1 before this line");
}
