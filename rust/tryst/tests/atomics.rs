//! The atomic builtins and the ordered load and store (docs/tryst.md
//! section 22): what each gives on the machine, the instruction and
//! fences each `Order` makes, an `Order` parameter instantiated per value
//! (ruling E), and the misuses refused.

mod common;

use common::*;

/// `cell()` gives the address of a word of RAM the program may use, and
/// `cells()` that of a tryte: the address of a place is Task 11's.
const CELL: &str = "
cell:   la    a0, the_cell
        ret
tcell:  la    a0, the_cell
        ret
the_cell:
        .words 1
        .word 0
";

const EXTERN: &str = "extern fn cell() -> *mut Word;\nextern fn tcell() -> *mut Tryte;\n";

fn run_cell(body: &str) -> i64 {
    run_with(&format!("{EXTERN}{body}"), CELL).0
}

/// `cas` stores `new` only when the word is `expect`, and gives the old
/// word either way.
#[test]
fn cas_succeeds_and_fails() {
    let src = "fn main() -> Word {
        unsafe {
            let p = cell();
            *p = 5;
            let a = builtin::cas(p, 5, 9, Order::SeqCst);
            let b = builtin::cas(p, 5, 1, Order::Relaxed);
            a * 100 + b * 10 + *p
        }
    }";
    assert_eq!(run_cell(src), 5 * 100 + 9 * 10 + 9);
}

/// `amoadd` wraps at the edge of a word, in a plain build and in a test
/// build alike (section 21: the builtins keep their meaning).
#[test]
fn amoadd_wraps_at_the_top_of_a_word() {
    let src = "fn main() -> Word {
        unsafe {
            let p = cell();
            *p = 3812798742493;
            let old = builtin::amoadd(p, 1, Order::AcqRel);
            if old == 3812798742493 { *p } else { 0 }
        }
    }";
    assert_eq!(run_cell(src), -H27);
    let test = format!(
        "{EXTERN}fn main() {{}}
        #[test]
        fn wraps() {{
            unsafe {{
                let p = cell();
                *p = 3812798742493;
                assert_eq(builtin::amoadd(p, 1, Order::Relaxed), 3812798742493);
                assert_eq(*p, -3812798742493);
            }}
        }}"
    );
    let (code, text, _) = run_tests_with(&[("main.tst", &test)], CELL, STEPS);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("wraps"), "the test ran: {text}");
}

/// `amotlut` with `tmin`'s table (5792, isa.md 7.5) clears the trits the
/// operand has negative and keeps the rest at most the operand's.
#[test]
fn amotlut_applies_its_table() {
    // 13 is +++ and 8 is +0-: their tritwise min is +0-.
    let src = "fn main() -> Word {
        unsafe {
            let p = cell();
            *p = 13;
            let old = builtin::amotlut(p, 8, 5792, Order::Release);
            old * 100 + *p
        }
    }";
    assert_eq!(run_cell(src), 13 * 100 + 8);
}

/// The other read-modify-writes give the old word and store what their
/// names say.
#[test]
fn swap_min_and_max() {
    let src = "fn main() -> Word {
        unsafe {
            let p = cell();
            *p = 5;
            let a = builtin::amoswap(p, 7, Order::Acquire);
            let b = builtin::amomin(p, 3, Order::SeqCst);
            let c = builtin::amomax(p, 10, Order::Relaxed);
            a * 10000 + b * 1000 + c * 100 + *p
        }
    }";
    assert_eq!(run_cell(src), 5 * 10000 + 7 * 1000 + 3 * 100 + 10);
}

/// `lr` then `sc` with nothing between succeeds (`Trit::Zero`) and stores;
/// an `sc` with no reservation fails (`Trit::Pos`) and stores nothing.
#[test]
fn lr_and_sc_pair() {
    let src = "fn main() -> Word {
        unsafe {
            let p = cell();
            *p = 7;
            let v = builtin::lr(p, Order::Acquire);
            let ok = builtin::sc(p, v + 1, Order::Release);
            let again = builtin::sc(p, 50, Order::Relaxed);
            (ok as Word + 1) * 1000 + (again as Word + 1) * 100 + *p
        }
    }";
    assert_eq!(run_cell(src), 1000 + 2 * 100 + 8);
}

/// The ordered load and store read and write the word.
#[test]
fn load_and_store() {
    let src = "fn main() -> Word {
        unsafe {
            let p = cell();
            builtin::store(p, 42, Order::SeqCst);
            let a = builtin::load(p, Order::Acquire);
            builtin::store(p, a + 1, Order::Release);
            builtin::store(p, builtin::load(p, Order::SeqCst) + 1, Order::Relaxed);
            builtin::load(p, Order::Relaxed)
        }
    }";
    assert_eq!(run_cell(src), 44);
}

const ORDERS: [(&str, &str); 5] = [
    ("Relaxed", ""),
    ("Acquire", ".aq"),
    ("Release", ".rl"),
    ("AcqRel", ".aqrl"),
    ("SeqCst", ".aqrl"),
];

/// Each `Order` becomes the instruction's suffix (isa.md 7.9), on each
/// atomic: Relaxed none, Acquire `.aq`, Release `.rl`, AcqRel and SeqCst
/// `.aqrl`.
#[test]
fn each_order_is_its_suffix() {
    let ops = [
        ("lr", "builtin::lr(p, O)"),
        ("sc", "builtin::sc(p, 1, O) as Word"),
        ("cas", "builtin::cas(p, 1, 2, O)"),
        ("amoswap", "builtin::amoswap(p, 1, O)"),
        ("amoadd", "builtin::amoadd(p, 1, O)"),
        ("amomin", "builtin::amomin(p, 1, O)"),
        ("amomax", "builtin::amomax(p, 1, O)"),
        ("amotlut", "builtin::amotlut(p, 1, 5792, O)"),
    ];
    for (order, suffix) in ORDERS {
        let calls: Vec<String> =
            ops.iter().map(|(_, c)| c.replace('O', &format!("Order::{order}"))).collect();
        let src = format!(
            "{EXTERN}fn main() -> Word {{ unsafe {{ let p = cell(); {} }} }}",
            calls.join(" + ")
        );
        let asm = compiled(&src).assembly;
        let ops_used: Vec<&str> = asm
            .lines()
            .filter_map(|l| l.split_whitespace().next())
            .filter(|op| ops.iter().any(|(o, _)| op.split('.').next() == Some(*o)))
            .collect();
        for (op, _) in ops {
            let want = format!("{op}{suffix}");
            assert!(ops_used.contains(&want.as_str()), "{order}: no `{want}` in {ops_used:?}");
            assert_eq!(
                ops_used.iter().filter(|o| o.split('.').next() == Some(op)).count(),
                1,
                "{order}: {ops_used:?}"
            );
        }
    }
}

/// The memory operations and fences of `f` in `asm`: `lw`, `sw`, and each
/// fence with its sets.
fn memory_ops(asm: &str, f: &str) -> Vec<String> {
    let body = asm.split(&format!("\n{f}:\n")).nth(1).expect("f's code");
    let body = body.split("\n\n").next().unwrap();
    body.lines()
        .map(str::trim)
        .filter_map(|l| {
            let (op, rest) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
            match op {
                "lw" | "sw" => Some(op.to_string()),
                "fence" => Some(format!("fence {}", rest.trim()).trim().to_string()),
                _ => None,
            }
        })
        .collect()
}

/// An ordered load and store take detrytus#116's fences: an Acquire load
/// is `lw; fence r, rw`, a SeqCst load `fence rw, rw; lw; fence r, rw`, a
/// Release store `fence rw, w; sw`, a SeqCst store `fence rw, w; sw;
/// fence rw, rw`; Relaxed ones are a plain `lw` or `sw`.
#[test]
fn ordered_loads_and_stores_take_their_fences() {
    let cases = [
        ("load", "Relaxed", &["lw"][..]),
        ("load", "Acquire", &["lw", "fence r, rw"][..]),
        ("load", "SeqCst", &["fence rw, rw", "lw", "fence r, rw"][..]),
        ("store", "Relaxed", &["sw"][..]),
        ("store", "Release", &["fence rw, w", "sw"][..]),
        ("store", "SeqCst", &["fence rw, w", "sw", "fence rw, rw"][..]),
    ];
    for (op, order, want) in cases {
        let call = if op == "load" {
            format!("builtin::load(p, Order::{order})")
        } else {
            format!("builtin::store(p, 5, Order::{order}); 0")
        };
        let src = format!(
            "fn f(p: *mut Word) -> Word {{ unsafe {{ {call} }} }}
             fn main() -> Word {{ f(0 as *mut Word) }}"
        );
        let asm = compiled(&src).assembly;
        assert_eq!(memory_ops(&asm, "f"), want, "{op} {order}:\n{asm}");
    }
}

/// A function's `Order` parameter is a constant at each instance (ruling
/// E): one instance per value, each with its own suffix, passed on
/// through another function's `Order` parameter too.
#[test]
fn an_order_parameter_makes_an_instance_per_value() {
    let src = "
        fn bump(p: *mut Word, o: Order) -> Word { unsafe { builtin::amoadd(p, 1, o) } }
        fn twice(p: *mut Word, o: Order) -> Word { bump(p, o) + bump(p, o) }
        fn main() -> Word {
            let p = unsafe { cell() };
            unsafe { *p = 10; }
            let a = bump(p, Order::Acquire);
            let b = twice(p, Order::Release);
            let c = bump(p, Order::Release);
            a * 1000000 + b * 1000 + c * 10 + unsafe { *p }
        }";
    let src = format!("{EXTERN}{src}");
    let asm = compiled(&src).assembly;
    for label in ["bump$Acquire:", "bump$Release:", "twice$Release:"] {
        assert!(asm.contains(&format!("\n{label}\n")), "no {label}:\n{asm}");
    }
    assert!(!asm.contains("\nbump:\n"), "an Order function made with no value:\n{asm}");
    let section = |f: &str| asm.split(&format!("\n{f}:\n")).nth(1).unwrap().split("\n\n").next();
    assert!(section("bump$Acquire").unwrap().contains("amoadd.aq "), "{asm}");
    assert!(section("bump$Release").unwrap().contains("amoadd.rl "), "{asm}");
    // 10, then 11 and 12 (summed), then 13; the word ends at 14.
    assert_eq!(run_with(&src, CELL).0, 10 * 1000000 + 23 * 1000 + 13 * 10 + 14);
}

/// Review Focus: a non-constant `Order`, an atomic on a `*mut Tryte`, and
/// an atomic outside `unsafe` are refused.
#[test]
fn misuses_are_refused() {
    let cases: &[(&str, &str)] = &[
        (
            "fn main() { let o = Order::SeqCst; unsafe { builtin::amoadd(cell(), 1, o); } }",
            "`builtin::amoadd` takes `o` as a constant `Order`",
        ),
        (
            "fn main() { unsafe { builtin::amoadd(tcell(), 1, Order::Relaxed); } }",
            "`builtin::amoadd` takes `p` as a `*mut Word`, not `*mut Tryte`",
        ),
        (
            "fn main() { let p = unsafe { cell() }; builtin::cas(p, 0, 1, Order::Acquire); }",
            "`builtin::cas` needs `unsafe`",
        ),
        (
            "fn main() { unsafe { builtin::lr(cell() as *const Word, Order::Relaxed); } }",
            "`builtin::lr` takes `p` as a `*mut Word`, not `*const Word`",
        ),
        (
            "fn main() { unsafe { builtin::amoadd(cell(), 1); } }",
            "`builtin::amoadd` takes 3 arguments, but 2 are given",
        ),
        (
            "fn main() { unsafe { builtin::amoadd(cell(), 1, 0); } }",
            "expected `Order`, found `Word`",
        ),
        (
            "fn main() { let t = 5792; unsafe { builtin::amotlut(cell(), 1, t, Order::Relaxed); } }",
            "`t` is not a constant",
        ),
        (
            "fn main() { unsafe { builtin::amotlut(cell(), 1, 9842, Order::Relaxed); } }",
            "`builtin::amotlut` takes a nine-trit table",
        ),
        (
            "fn main() { unsafe { builtin::load(cell(), Order::Release); } }",
            "`builtin::load` cannot take `Order::Release`: a load is Relaxed, Acquire or SeqCst",
        ),
        (
            "fn main() { unsafe { builtin::load(cell(), Order::AcqRel); } }",
            "`builtin::load` cannot take `Order::AcqRel`: a load is Relaxed, Acquire or SeqCst",
        ),
        (
            "fn main() { unsafe { builtin::store(cell(), 1, Order::Acquire); } }",
            "`builtin::store` cannot take `Order::Acquire`: a store is Relaxed, Release or SeqCst",
        ),
        (
            "fn main() { unsafe { builtin::store(cell(), 1, Order::AcqRel); } }",
            "`builtin::store` cannot take `Order::AcqRel`: a store is Relaxed, Release or SeqCst",
        ),
        // A function's own `Order` parameter is constant; another local,
        // or a parameter it may change, is not.
        (
            "fn bump(p: *mut Word, o: Order) -> Word { unsafe { builtin::amoadd(p, 1, o) } }
             fn main() { let o = Order::Acquire; bump(unsafe { cell() }, o); }",
            "`bump` takes `o` as a constant `Order`",
        ),
        (
            "fn bump(p: *mut Word, sink mut o: Order) -> Word {
                 o = Order::Relaxed;
                 unsafe { builtin::amoadd(p, 1, o) }
             }
             fn main() {}",
            "an `Order` parameter is a constant (section 22): `o` cannot be `sink mut`",
        ),
        // Ruling AK: refused where it is declared, used or not.
        (
            "fn f(inout o: Order) {} fn main() {}",
            "an `Order` parameter is a constant (section 22): `o` cannot be `inout`",
        ),
        (
            "trait T { fn m(self, sink mut o: Order); } fn main() {}",
            "an `Order` parameter is a constant (section 22): `o` cannot be `sink mut`",
        ),
        (
            "extern fn e(inout o: Order); fn main() {}",
            "an `Order` parameter is a constant (section 22): `o` cannot be `inout`",
        ),
    ];
    for (body, want) in cases {
        let msg = refused(&format!("{EXTERN}{body}"));
        assert!(msg.contains(want), "{body}\nwant: {want}\ngot:  {msg}");
    }
}

/// An `Order` that reaches a load or a store through a parameter is held
/// to the same rule, at the call that makes the instance.
#[test]
fn an_order_parameter_is_held_to_what_its_use_takes() {
    let src = format!(
        "{EXTERN}fn get(p: *mut Word, o: Order) -> Word {{ unsafe {{ builtin::load(p, o) }} }}
fn main() -> Word {{
    get(unsafe {{ cell() }}, Order::Acquire)
        + get(unsafe {{ cell() }}, Order::Release)
}}"
    );
    let e = match with_file(&src, |p| detrytus_tryst::compile(p)) {
        Ok(_) => panic!("compiled, but should not have"),
        Err(e) => e.error,
    };
    assert!(e.message.contains("`builtin::load` cannot take `Order::Release`"), "{}", e.message);
    assert_eq!(e.line, 6, "at the call that passes it: {}", e.message);
}

/// An `Order` parameter on a method with a receiver, and on a trait
/// method called as `x.m(..)` and as `Trait::m(x, ..)`, in an impl and
/// in a default body: each value makes its own instance, as Task 11's
/// `AtomicWord` needs.
#[test]
fn order_parameters_on_methods_and_trait_methods() {
    let src = format!(
        "{EXTERN}struct C {{ at: Word }}
impl C {{
    fn bump(self, p: *mut Word, o: Order) -> Word {{ unsafe {{ builtin::amoadd(p, self.at, o) }} }}
}}
trait Bump {{
    fn add(self, p: *mut Word, o: Order) -> Word;
    fn twice(self, p: *mut Word, o: Order) -> Word {{ self.add(p, o) + Bump::add(self, p, o) }}
}}
impl Bump for C {{
    fn add(self, p: *mut Word, o: Order) -> Word {{ unsafe {{ builtin::amoadd(p, self.at, o) }} }}
}}
fn main() -> Word {{
    let c = C {{ at: 1 }};
    let p = unsafe {{ cell() }};
    unsafe {{ *p = 0; }}
    let a = c.bump(p, Order::Acquire);
    let b = c.add(p, Order::Release);
    let d = Bump::add(c, p, Order::SeqCst);
    let e = c.twice(p, Order::AcqRel);
    a + b * 10 + d * 100 + e * 1000 + unsafe {{ *p }} * 10000
}}"
    );
    let asm = compiled(&src).assembly;
    let labels: Vec<&str> = asm.lines().filter(|l| l.ends_with(':') && l.contains('$')).collect();
    for (order, suffix) in [("Acquire", ".aq"), ("Release", ".rl"), ("SeqCst", ".aqrl")] {
        let label = labels
            .iter()
            .find(|l| l.ends_with(&format!("${order}:")))
            .unwrap_or_else(|| panic!("no {order} instance among {labels:?}"));
        let code = asm.split(&format!("\n{label}\n")).nth(1).unwrap().split("\n\n").next();
        assert!(code.unwrap().contains(&format!("amoadd{suffix} ")), "{label}:\n{asm}");
    }
    assert!(labels.iter().any(|l| l.contains("twice") && l.ends_with("$AcqRel:")), "{labels:?}");
    // 0, then 1, 2, and 3 + 4 from `twice`; the word ends at 5.
    assert_eq!(run_with(&src, CELL).0, 10 + 2 * 100 + 7 * 1000 + 5 * 10000);
}

/// A table out of range is reported on the table's own line, as `p` and
/// `o` are.
#[test]
fn a_bad_table_is_reported_where_it_is_written() {
    let src = format!(
        "{EXTERN}fn main() {{
    unsafe {{
        builtin::amotlut(cell(), 1,
            9842,
            Order::Relaxed);
    }}
}}"
    );
    let e = match with_file(&src, |p| detrytus_tryst::compile(p)) {
        Ok(_) => panic!("compiled, but should not have"),
        Err(e) => e.error,
    };
    assert!(e.message.contains("nine-trit table"), "{}", e.message);
    assert_eq!(e.line, 6, "{}", e.message);
}
