//! A `Copy` struct whose only field is a word is that word (docs/tryst.md
//! section 7, abi.md 2.2): in registers wherever it is passed, returned
//! or held, and as any struct is in memory. Each program is run twice,
//! with the struct and with a second field beside its first, which keeps
//! it in memory: the two must do the same.

mod common;

use common::*;
use detrytus_tryst::{Options, compile_with};

const P: &str = "
#[derive(Copy, Clone, Eq, Ord)]
struct P { at: Word }
impl P {
    fn get(self) -> Word { self.at }
    fn up(inout self) { self.at += 1; }
    fn next(self) -> P { P {at: self.at + 1} }
}
#[derive(Copy, Clone, Eq, Ord)]
struct Q { p: P }
fn mk(at: Word) -> P { P {at: at} }
fn up(inout p: P) -> Word { p.at += 1; p.at }
fn add(inout n: Word, by: Word) { n += by; }
";

/// The instructions of the function `name` in a section made of `src`,
/// one a line, single-spaced.
fn code(src: &str, name: &str) -> Vec<String> {
    let options = Options { tests: false, checks: false, section: Some("k".into()) };
    let asm = with_file(src, |p| compile_with(p, &[], &options))
        .unwrap_or_else(|e| panic!("does not compile: {e}\n{src}"))
        .assembly;
    let start = format!("k${name}:");
    let lines: Vec<String> = asm
        .lines()
        .skip_while(|l| *l != start)
        .skip(1)
        .take_while(|l| l.starts_with(' ') || l.starts_with(&format!("k${name}$")))
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    assert!(!lines.is_empty(), "no {start}\n{asm}");
    lines
}

/// `src` with `P` given a second field, which only its literals name:
/// they are written `P {at: x}`, and its patterns `P { at }` or with a
/// `..`.
fn wide(src: &str) -> String {
    src.replace("struct P { at: Word }", "struct P { at: Word, more: Word }")
        .replace("P {at: ", "P {more: 0, at: ")
        .replace("P { at }", "P { at, .. }")
}

/// `main`'s value with the body `b` and the items `more`, which must be
/// the same for the wide struct.
#[track_caller]
fn both(more: &str, b: &str) -> i64 {
    let src = format!("{P}{more}\nfn main() -> Word {{ {b} }}");
    let narrow = exit(&src);
    assert_eq!(exit(&wide(&src)), narrow, "the wide struct does otherwise");
    narrow
}

#[test]
fn a_method_on_one_has_no_frame_and_no_load() {
    let src = format!("{P}pub fn f(p: P, n: Word) -> Word {{ p.get() * n + p.next().at }}");
    let lines = code(&src, "f");
    assert!(lines.iter().all(|l| !l.contains('(') && !l.contains("sp")), "{lines:#?}");
    // The wide one is read from memory: the check can fail.
    assert!(code(&wide(&src), "f").iter().any(|l| l.starts_with("lw ")));
}

#[test]
fn it_returns_in_a0() {
    let f =
        |body: &str, ret: &str| code(&format!("{P}pub fn f(n: Word) -> {ret} {{ {body} }}"), "f");
    assert_eq!(f("P {at: n + 5}", "P"), ["addi a0, a0, 5", "ret"]);
    assert_eq!(f("Q { p: P {at: n + 5} }", "Q"), ["addi a0, a0, 5", "ret"]);
}

#[test]
fn a_generic_one_is_one_at_word_and_a_pointer_and_not_at_tryte() {
    let f = |ty: &str| {
        code(
            &format!(
                "#[derive(Copy, Clone)] struct G[T] {{ v: T }}
                pub fn f(g: G[{ty}]) -> {ty} {{ g.v }}"
            ),
            "f",
        )
    };
    assert_eq!(f("Word"), ["ret"]);
    assert_eq!(f("*mut Tryte"), ["ret"]);
    assert_eq!(f("Tryte"), ["lt a0, 0(a0)", "ret"]);
    let ptr = "#[derive(Copy, Clone)] struct A[T] { at: *mut T }
        pub fn f(a: A[Tryte]) -> *mut Tryte { a.at }";
    assert_eq!(code(ptr, "f"), ["ret"]);
}

/// One through a raw pointer is one load and one store.
#[test]
fn one_behind_a_raw_pointer_is_one_access() {
    let src = format!("{P}pub fn f(p: *mut P) {{ unsafe {{ let a = *p; *p = a; *p; }} }}");
    let lines = code(&src, "f");
    let ops: Vec<&str> = lines.iter().map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(ops, ["lw", "sw", "lw", "ret"]);
}

#[test]
fn an_extern_fn_takes_and_gives_one_in_a_register() {
    let src = format!(
        "{P}extern fn twice(p: P) -> P;
        fn main() -> Word {{ let p = P {{ at: 21 }}; let q = unsafe {{ twice(p) }}; q.at + p.at }}"
    );
    assert_eq!(run_with(&src, "twice: add a0, a0, a0\n ret").0, 63);
}

/// What keeps its address: a type that is not `Copy`, one of two fields,
/// and one whose field is anything else.
#[test]
fn others_stay_in_memory() {
    for item in [
        "struct S { at: Word }",
        "#[derive(Copy, Clone)] struct S { at: Word, more: Word }",
        "#[derive(Copy, Clone)] struct S { at: [Word; 1] }",
        "#[derive(Copy, Clone)] struct S { at: (Word, Word) }",
        "#[derive(Copy, Clone)] struct S { at: Float }",
        "#[derive(Copy, Clone)] struct S { at: DWord }",
    ] {
        let lines = code(&format!("{item} pub fn f(sink s: S) -> S {{ s }}"), "f");
        assert!(lines.iter().any(|l| l.starts_with("sw ")), "{item}: {lines:#?}");
    }
    let lines =
        code("#[derive(Copy, Clone)] struct S { at: Word } pub fn f(sink s: S) -> S { s }", "f");
    assert_eq!(lines, ["ret"]);
    // The cell's address is what an atomic needs.
    let atomic = "static A: AtomicWord = AtomicWord::new(4);
        fn see(a: AtomicWord) -> Word { a.fetch_add(1, Order::Relaxed) + a.load(Order::Relaxed) }
        fn main() -> Word { see(A) }";
    assert_eq!(exit(atomic), 9);
}

#[test]
fn fields_are_read_and_written() {
    assert_eq!(both("", "let mut p = mk(3); p.at = p.at * 2; p.at += 1; p.at"), 7);
    assert_eq!(
        both(
            "",
            "let mut q = Q { p: mk(3) }; q.p.at += 4; let r = q; q.p = mk(9); r.p.at * 10 + q.p.at"
        ),
        79
    );
    assert_eq!(
        both("", "let mut p: P; if mk(1).at == 1 { p = mk(5); } else { p = mk(6); } p.at"),
        5
    );
    assert_eq!(both("", "Q { p: mk(8) }.p.at + mk(1).next().next().at"), 11);
    assert_eq!(
        both("", "let p = if mk(2).at == 2 { mk(4) } else { mk(5) }; let r = { p }.at; r"),
        4
    );
}

/// Each way to give one an address: the write is seen through its name.
#[test]
fn one_passed_inout_is_changed() {
    assert_eq!(both("", "let mut p = mk(3); up(inout p); p.at"), 4);
    assert_eq!(both("", "let mut p = mk(3); p.up(); p.at"), 4);
    assert_eq!(both("", "let mut q = Q { p: mk(3) }; q.p.up(); q.p.at"), 4);
    assert_eq!(both("", "let mut p = mk(3); add(inout p.at, 5); p.at"), 8);
    assert_eq!(
        both(
            "",
            "let mut q = Q { p: mk(3) }; q.p.up(); add(inout q.p.at, 5); up(inout q.p); q.p.at"
        ),
        10
    );
    assert_eq!(
        both(
            "fn f(inout p: P) { p.up(); add(inout p.at, 2); up(inout p); }",
            "let mut p = mk(3); f(inout p); p.at"
        ),
        7
    );
    assert_eq!(
        both("fn f(sink mut p: P) -> Word { p.up(); p.at }", "let p = mk(3); f(p) * 10 + p.at"),
        43
    );
    assert_eq!(
        both(
            "",
            "let mut a = [mk(1), mk(2)]; a[1].up(); add(inout a[0].at, 6); a[0].at * 10 + a[1].at"
        ),
        73
    );
}

#[test]
fn an_address_is_of_the_local_itself() {
    let at = "let mut p = mk(3); unsafe { let a = builtin::addr_mut(p.at); *a = 9; let b = builtin::addr_mut(p); (*b).at += 1; } p.at";
    assert_eq!(both("", at), 10);
    assert_eq!(both("fn f(p: P) -> Word { unsafe { *builtin::addr(p.at) } }", "f(mk(6))"), 6);
}

/// Names a pattern binds in an `inout` place write through to it.
#[test]
fn inout_patterns_write_through() {
    let m = |body: &str| format!("fn f(inout p: P) {{ {body} }}");
    let run = "let mut p = mk(3); f(inout p); p.at";
    assert_eq!(both(&m("match p { P { at } => { at += 1; } }"), run), 4);
    assert_eq!(both(&m("match p { P { at } => add(inout at, 5), }"), run), 8);
    assert_eq!(both(&m("match p { P { at: 3, .. } => {} P { at } => { at = 0; } }"), run), 3);
    assert_eq!(
        both(&m("match p { P { at: 1 | 2, .. } => {} P { at: n, .. } => { n = 40; } }"), run),
        40
    );
    assert_eq!(both(&m("if let P { at } = p { at += 2; }"), run), 5);
    assert_eq!(both(&m("match p { q => { q.at += 1; q.up(); } }"), run), 5);
    let nested = "fn f(inout q: Q) { match q { Q { p: P { at } } => { at += 1; } } match q { Q { p } => { p.up(); } } }";
    assert_eq!(both(nested, "let mut q = Q { p: mk(3) }; f(inout q); q.p.at"), 5);
    let part = "struct S { n: Word, p: P } fn f(inout s: S) { match s { S { n, p: P { at } } => { at += n; } } match s.p { P { at } => { at += 1; } } }";
    assert_eq!(both(part, "let mut s = S { n: 5, p: mk(3) }; f(inout s); s.p.at"), 9);
    let each = "fn f(inout v: [P]) { for inout p in v { p.at += 1; match p { P { at } => { at *= 2; } } } }";
    assert_eq!(
        both(each, "let mut a = [mk(1), mk(2)]; f(inout a[..]); a[0].at * 10 + a[1].at"),
        46
    );
    let some = "fn f(inout o: Option[P]) { if let Some(p) = o { p.up(); } if let Some(P { at }) = o { at *= 2; } }";
    assert_eq!(both(some, "let mut o = Some(mk(3)); f(inout o); o.unwrap().at"), 8);
}

#[test]
fn patterns_read_it() {
    let f = "fn f(p: P) -> Word { match p { P { at: 1, .. } => 10, P { at: 2 | 3, .. } => 20, P { at: 4..=9, .. } => 30, P { at } => at } }";
    assert_eq!(both(f, "f(mk(1)) + f(mk(3)) + f(mk(7)) + f(mk(40))"), 100);
    assert_eq!(
        both(
            "",
            "let (P { at }, n) = (mk(6), 2); let (Q { p }, P { .. }) = (Q { p: mk(at) }, mk(1)); p.at * n"
        ),
        12
    );
    assert_eq!(both("", "match (mk(2), 5) { (P { at }, n) => at * n }"), 10);
    // A binding by copy keeps its value as the place goes on.
    assert_eq!(both("", "let mut p = mk(3); let n = match p { P { at } => at }; p.at = 9; n"), 3);
}

/// In a struct, an array, a static, an enum's payload, a `Vec`.
#[test]
fn it_is_laid_out_in_memory_as_any_struct() {
    let s = "struct S { a: Tryte, p: P, b: Tryte } static mut T: [P; 3] = [P {at: 1}, P {at: 2}, P {at: 3}]; static mut Z: Q = Q { p: P {at: 0} };";
    assert_eq!(
        both(
            s,
            "let mut s = S { a: 1, p: mk(5), b: 2 }; let p = s.p; s.p = mk(7); p.at * 100 + s.p.at * 10 + s.a as Word + s.b as Word"
        ),
        573
    );
    assert_eq!(
        both(
            s,
            "unsafe { T[1] = T[2]; T[2].up(); Z.p.at = 4; T[0].at * 1000 + T[1].at * 100 + T[2].at * 10 + Z.p.at }"
        ),
        1344
    );
    assert_eq!(
        both(
            "",
            "let a = [mk(4); 12]; let mut t = 0; for p in a[..] { t += p.at; } for i in 0..12 { t += a[i].get(); } t"
        ),
        96
    );
    assert_eq!(
        both(
            "fn f(n: Word) -> Option[P] { if n > 0 { Some(mk(n)) } else { None } } fn g(n: Word) -> Option[P] { let p = f(n)?; Some(p.next()) }",
            "let a = match g(4) { Some(p) => p.at, None => 0 }; let b = match g(0) { Some(P { at }) => at, None => 7 }; a * 10 + b"
        ),
        57
    );
    assert_eq!(
        both(
            "fn f(n: Word) -> Result[P, P] { if n > 0 { Ok(mk(n)) } else { Err(mk(9)) } } fn g(n: Word) -> Result[Word, P] { Ok(f(n)?.at + 1) }",
            "let a = match g(3) { Ok(n) => n, Err(p) => p.at }; let b = match g(0) { Ok(n) => n, Err(p) => p.at }; a * 10 + b"
        ),
        49
    );
    assert_eq!(
        both(
            "",
            "let mut v: Vec[P] = Vec::new(); for i in 0..9 { v.push(mk(i)); } v[3].up(); let p = v.pop().unwrap(); v[3].at * 10 + p.at"
        ),
        48
    );
}

#[test]
fn closures_keep_it() {
    assert_eq!(
        both(
            "fn call[F: Fn(Word) -> Word](f: F) -> Word { f(2) }",
            "let p = mk(5); call(fn(n) p.at * n + p.get())"
        ),
        15
    );
    assert_eq!(
        both(
            "fn call[F: FnMut(P)](inout f: F) { f(mk(2)); f(mk(3)); }",
            "let mut p = mk(5); let mut g = fn(q: P) { p.at += q.at; p.up(); }; call(inout g); p.at"
        ),
        12
    );
    assert_eq!(
        both(
            "fn call[F: FnMut(P)](inout f: F) { f(mk(2)); f(mk(3)); }",
            "let mut p = mk(5); let mut g = fn(q: P) { add(inout p.at, q.at); }; call(inout g); p.at"
        ),
        10
    );
    assert_eq!(
        both("fn call[F: Fn(P) -> P](f: F) -> P { f(f(mk(2))) }", "call(fn(p) p.next()).at"),
        4
    );
}

/// The seventh argument is on the stack.
#[test]
fn it_goes_on_the_stack_as_a_word() {
    let f = "fn f(a: P, b: P, c: P, d: P, e: P, g: P, h: P, i: P) -> Word { a.at + b.at + c.at + d.at + e.at + g.at + h.at * 10 + i.at * 100 }";
    assert_eq!(both(f, "f(mk(1), mk(1), mk(1), mk(1), mk(1), mk(1), mk(2), mk(3))"), 326);
}

#[test]
fn comparisons_are_the_words() {
    assert_eq!(
        both(
            "",
            "let mut n = 0; if mk(1) == mk(1) { n += 1; } if mk(1) != mk(2) { n += 10; } if mk(-1) < mk(1) { n += 100; } if (Q { p: mk(3) }) >= (Q { p: mk(3) }) { n += 1000; } n"
        ),
        1111
    );
    assert_eq!(both("", "(mk(1) <=> mk(5)) as Word + 5 + ((mk(7) <=> mk(5)) as Word) * 10"), 14);
}

#[test]
fn generic_code_and_traits_take_it() {
    let g = "trait Get { fn val(self) -> Word; fn set(inout self, n: Word); }
        impl Get for P { fn val(self) -> Word { self.at } fn set(inout self, n: Word) { self.at = n; } }
        fn both[T: Get](inout a: T, b: T) -> Word { a.set(b.val() + 1); a.val() + b.val() }
        fn pick[T: Copy](a: T, b: T, first: bool) -> T { if first { a } else { b } }";
    assert_eq!(both(g, "let mut p = mk(1); both(inout p, mk(4)) * 10 + p.at"), 95);
    assert_eq!(both(g, "pick(mk(3), mk(4), false).at * 10 + pick(mk(3), mk(4), true).at"), 43);
}

/// It is copied where it is read, as a `Word` is, so a later operand may
/// change the place it was in; `wide` is refused.
#[test]
fn an_argument_is_read_before_a_later_one_changes_it() {
    let two = "fn two(p: P, n: Word) -> Word { p.at * 100 + n }";
    let src = |b: &str| format!("{P}{two}\nfn main() -> Word {{ let mut p = mk(3); {b} }}");
    for (b, is) in [
        ("two(p, up(inout p))", 304),
        ("Q { p: p }.p.at * 10 + up(inout p)", 34),
        ("if p == { p.up(); p } { 1 } else { 2 }", 2),
        ("let mut v: Vec[P] = Vec::new(); v.push(p); two(v[0], v.pop().unwrap().at + 1)", 304),
        ("let mut b = Box::new(p); two(*b, { b = Box::new(mk(8)); (*b).at })", 308),
    ] {
        assert_eq!(exit(&src(b)), is, "{b}");
    }
    says(&wide(&src("two(p, up(inout p))")), "`p`");
}

/// Code that is generic is held to the rule for a type that is kept.
#[test]
fn generic_code_keeps_the_stricter_rule() {
    for ty in ["T", "G[T]"] {
        says(
            &format!(
                "#[derive(Copy, Clone)] struct G[T] {{ v: T }}
                fn see[T: Copy](t: {ty}, n: Word) -> Word {{ n }}
                fn change[T: Copy](inout t: {ty}) -> Word {{ 1 }}
                fn f[T: Copy](inout t: {ty}) -> Word {{ see(t, change(inout t)) }}
                fn main() -> Word {{ 1 }}"
            ),
            "`t`",
        );
    }
}

/// A view taken through one still borrows it: what is copied is the
/// address, not what is there.
#[test]
fn a_view_through_one_borrows_it() {
    let src = |b: &str| {
        format!(
            "#[derive(Copy, Clone)] struct F {{ at: *mut Word }}
            impl F {{
                fn see(self) -> [Word] from self {{ unsafe {{ builtin::slice(self.at as *const Word, 1) }} }}
                fn change(inout self) -> [Word] from self {{ unsafe {{ builtin::slice(self.at as *const Word, 1) }} }}
            }}
            fn main() -> Word {{
                let mut x = 5;
                let mut f = F {{ at: unsafe {{ builtin::addr_mut(x) }} }};
                {b}
            }}"
        )
    };
    says(&src("let a = f.see(); let b = f.change(); b[0] = 9; a[0]"), "`a` (line 9) borrows `f`");
    says(&src("let a = f.see(); f = f; a[0]"), "borrows `f`");
    assert_eq!(exit(&src("let b = f.change(); b[0] = 9; f.see()[0]")), 9);
}
