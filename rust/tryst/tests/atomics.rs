//! The atomic builtins and the ordered load and store (docs/tryst.md
//! section 22): what each gives on the machine, the instruction and
//! fences each `Order` makes, an `Order` parameter instantiated per value
//! (ruling E), and the misuses refused.

mod common;

use common::*;

/// `cell()` gives the address of a word of RAM shared by every function,
/// and `tcell()` that of a tryte. A test inside one function takes a
/// local's address instead (`builtin::addr_mut`).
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

/// The symbols of the instances `asm` defines a label for, and of those
/// it notes as copied into every caller.
fn instances(asm: &str) -> Vec<&str> {
    asm.lines()
        .filter_map(|l| match l.split_once(": copied into every caller, as ") {
            Some((_, sym)) => Some(sym),
            None => l.strip_suffix(':').filter(|l| !l.starts_with(' ') && l.contains('$')),
        })
        .collect()
}

/// The forms of `amoadd` the program's code uses, each once, in order.
fn amoadds(asm: &str) -> Vec<&str> {
    let program = asm.split("# Tryst functions").nth(1).expect("the program's part");
    let mut forms: Vec<&str> = program
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|op| op.starts_with("amoadd"))
        .collect();
    forms.sort();
    forms.dedup();
    forms
}

/// `cas` stores `new` only when the word is `expect`, and gives the old
/// word either way.
#[test]
fn cas_succeeds_and_fails() {
    let src = "fn main() -> Word {
        let mut w = 5;
        unsafe {
            let p = builtin::addr_mut(w);
            let a = builtin::cas(p, 5, 9, Order::SeqCst);
            let b = builtin::cas(p, 5, 1, Order::Relaxed);
            a * 100 + b * 10 + w
        }
    }";
    assert_eq!(run(src).0, 5 * 100 + 9 * 10 + 9);
}

/// `amoadd` wraps at the edge of a word, in a plain build and in a test
/// build alike (section 21: the builtins keep their meaning).
#[test]
fn amoadd_wraps_at_the_top_of_a_word() {
    let src = "fn main() -> Word {
        let mut w = 3812798742493;
        unsafe {
            let old = builtin::amoadd(builtin::addr_mut(w), 1, Order::AcqRel);
            if old == 3812798742493 { w } else { 0 }
        }
    }";
    assert_eq!(run(src).0, -H27);
    let test = "fn main() {}
        #[test]
        fn wraps() {
            let mut w = 3812798742493;
            unsafe {
                assert_eq(builtin::amoadd(builtin::addr_mut(w), 1, Order::Relaxed), 3812798742493);
            }
            assert_eq(w, -3812798742493);
        }";
    let (code, text, _) = run_tests_with(&[("main.tst", test)], "", STEPS);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("wraps"), "the test ran: {text}");
}

/// `amotlut` with `tmin`'s table (5792, isa.md 7.5) clears the trits the
/// operand has negative and keeps the rest at most the operand's.
#[test]
fn amotlut_applies_its_table() {
    // 13 is +++ and 8 is +0-: their tritwise min is +0-.
    let src = "fn main() -> Word {
        let mut w = 13;
        let old = unsafe { builtin::amotlut(builtin::addr_mut(w), 8, 5792, Order::Release) };
        old * 100 + w
    }";
    assert_eq!(run(src).0, 13 * 100 + 8);
}

/// The other read-modify-writes give the old word and store what their
/// names say.
#[test]
fn swap_min_and_max() {
    let src = "fn main() -> Word {
        let mut w = 5;
        unsafe {
            let p = builtin::addr_mut(w);
            let a = builtin::amoswap(p, 7, Order::Acquire);
            let b = builtin::amomin(p, 3, Order::SeqCst);
            let c = builtin::amomax(p, 10, Order::Relaxed);
            a * 10000 + b * 1000 + c * 100 + w
        }
    }";
    assert_eq!(run(src).0, 5 * 10000 + 7 * 1000 + 3 * 100 + 10);
}

/// `lr` then `sc` with nothing between succeeds (`Trit::Zero`) and stores;
/// an `sc` with no reservation fails (`Trit::Pos`) and stores nothing.
#[test]
fn lr_and_sc_pair() {
    let src = "fn main() -> Word {
        let mut w = 7;
        unsafe {
            let p = builtin::addr_mut(w);
            let v = builtin::lr(p, Order::Acquire);
            let ok = builtin::sc(p, v + 1, Order::Release);
            let again = builtin::sc(p, 50, Order::Relaxed);
            (ok as Word + 1) * 1000 + (again as Word + 1) * 100 + w
        }
    }";
    assert_eq!(run(src).0, 1000 + 2 * 100 + 8);
}

/// The ordered load and store read and write the word.
#[test]
fn load_and_store() {
    let src = "fn main() -> Word {
        let mut w = 0;
        unsafe {
            let p = builtin::addr_mut(w);
            builtin::store(p, 42, Order::SeqCst);
            let a = builtin::load(p, Order::Acquire);
            builtin::store(p, a + 1, Order::Release);
            builtin::store(p, builtin::load(p, Order::SeqCst) + 1, Order::Relaxed);
            builtin::load(p, Order::Relaxed) * 100 + w
        }
    }";
    assert_eq!(run(src).0, 44 * 100 + 44);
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
    let made = instances(&asm);
    for sym in ["bump$Acquire", "bump$Release", "twice$Release"] {
        assert!(made.contains(&sym), "no {sym} in {made:?}:\n{asm}");
    }
    assert!(!made.contains(&"bump"), "an Order function made with no value:\n{asm}");
    // Each value's code, wherever it was copied, has its own suffix.
    assert_eq!(amoadds(&asm), ["amoadd.aq", "amoadd.rl"], "{asm}");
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
/// in a default body: each value makes its own instance, as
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
    let labels = instances(&asm);
    for order in ["Acquire", "Release", "SeqCst"] {
        let found = labels.iter().any(|l| l.ends_with(&format!("${order}")));
        assert!(found, "no {order} instance among {labels:?}");
    }
    // Each value's code, wherever it was copied, has its own suffix:
    // `.aqrl` for SeqCst and for AcqRel (`twice`).
    assert_eq!(amoadds(&asm), ["amoadd.aq", "amoadd.aqrl", "amoadd.rl"], "{asm}");
    assert!(labels.iter().any(|l| l.contains("twice") && l.ends_with("$AcqRel")), "{labels:?}");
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

// --- `UnsafeCell`, `addr`, `Sync` and `AtomicWord` ----------------------------

/// A `static` `AtomicWord` counts across calls, and a `let` parameter
/// borrows the static itself, never a copy: two `fetch_add`s through one
/// both land in it (section 7: an aggregate is passed by its place).
#[test]
fn a_static_atomic_word_counts_through_a_borrow() {
    let src = "static COUNT: AtomicWord = AtomicWord::new(0);
fn next() -> Word { COUNT.fetch_add(1, Order::Relaxed) }
fn bump(a: AtomicWord) -> Word { a.fetch_add(1, Order::SeqCst) }
fn main() -> Word {
    let x = next();
    let y = next();
    let z = bump(COUNT);
    let w = bump(COUNT);
    x * 1000 + y * 100 + z * 10 + w + COUNT.load(Order::Acquire) * 10000
}";
    assert_eq!(run(src).0, 4 * 10000 + 100 + 2 * 10 + 3);
}

/// A struct holding an `AtomicWord` is `Sync` (ruling I) and its counter
/// is reached through a borrowed field.
#[test]
fn a_struct_of_atomic_words_in_a_static() {
    let src = "struct Counter { hits: AtomicWord, misses: AtomicWord }
static C: Counter = Counter { hits: AtomicWord::new(5), misses: AtomicWord::new(-2) };
fn hit(c: Counter) -> Word { c.hits.fetch_add(1, Order::Relaxed) }
fn main() -> Word {
    hit(C);
    hit(C);
    C.misses.fetch_add(-1, Order::Relaxed);
    C.hits.load(Order::Relaxed) * 10 + C.misses.load(Order::SeqCst)
}";
    assert_eq!(run(src).0, 7 * 10 - 3);
}

/// Each of `AtomicWord`'s operations on the machine, on a local made at
/// run time: `new` is a `const fn` called as any function there.
#[test]
fn atomic_word_operations() {
    let src = "fn main() -> Word {
    let a = AtomicWord::new(5);
    let s = a.swap(7, Order::AcqRel);
    let lo = a.fetch_min(3, Order::Relaxed);
    let hi = a.fetch_max(10, Order::Release);
    let ok = match a.compare_exchange(10, 12, Order::SeqCst) { Ok(v) => v, Err(_) => -1 };
    let bad = match a.compare_exchange(10, 99, Order::Acquire) { Ok(_) => -1, Err(v) => v };
    a.store(20, Order::Release);
    s + lo * 100 + hi * 10000 + ok * 1000000 + bad * 100000000 + a.load(Order::SeqCst) * 10000000000
}";
    assert_eq!(
        run(src).0,
        5 + 7 * 100 + 3 * 10000 + 10 * 1000000 + 12 * 100000000 + 20 * 10000000000
    );
}

/// `fetch_add` wraps in a test build too (section 21's exception).
#[test]
fn fetch_add_wraps_in_a_test_build() {
    let test = "fn main() {}
#[test]
fn wraps() {
    let a = AtomicWord::new(3812798742493);
    assert_eq(a.fetch_add(1, Order::Relaxed), 3812798742493);
    assert_eq(a.load(Order::Relaxed), -3812798742493);
}";
    let (code, text, _) = run_tests_with(&[("main.tst", test)], "", STEPS);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("wraps ... ok"), "the test ran: {text}");
}

/// A loop that reads `a.load(Relaxed)` around an `inout` call that changes
/// it sees each new value: nothing read through the cell is kept.
#[test]
fn a_load_around_a_call_that_changes_the_cell_sees_the_change() {
    let src = "fn set(inout a: AtomicWord, w: Word) { a.store(w, Order::Relaxed); }
fn main() -> Word {
    let mut a = AtomicWord::new(0);
    let mut sum = 0;
    let mut i = 0;
    while i < 5 {
        sum = sum + a.load(Order::Relaxed);
        set(inout a, i + 1);
        sum = sum + a.load(Order::Relaxed) * 100;
        i = i + 1;
    }
    sum
}";
    assert_eq!(run(src).0, 10 + 15 * 100);
}

/// `UnsafeCell::get` gives the cell's own address, so a write through it
/// is what the next read of the cell sees, from a borrowed parameter too.
#[test]
fn unsafe_cell_get_addresses_the_cell() {
    let src = "struct Slot { cell: UnsafeCell[Word] }
fn put(s: Slot, w: Word) { unsafe { *s.cell.get() = w; } }
fn read(s: Slot) -> Word { unsafe { *s.cell.get() } }
fn main() -> Word {
    let s = Slot { cell: UnsafeCell::new(4) };
    let a = read(s);
    put(s, 9);
    a * 10 + read(s)
}";
    assert_eq!(run(src).0, 4 * 10 + 9);
}

/// `addr` and `addr_mut` give the address of a local, a field, an element,
/// a `static` and a parameter, and the atomics act on it.
#[test]
fn the_address_of_a_place() {
    let src = "struct P { x: Word, y: Word }
static K: Word = 6;
static mut G: Word = 1;
fn of_param(x: Word) -> Word { unsafe { *builtin::addr(x) } }
fn of_sink(sink mut x: Word) -> Word { unsafe { *builtin::addr_mut(x) = x + 1; } x }
fn main() -> Word {
    let mut w = 5;
    let mut p = P { x: 1, y: 2 };
    let mut a = [10, 20, 30];
    let mut sum = 0;
    for i in 0..3 { sum = sum + unsafe { *builtin::addr(i) }; }
    unsafe {
        *builtin::addr_mut(w) = 7;
        *builtin::addr_mut(p.y) = 9;
        *builtin::addr_mut(a[2]) = 33;
        *builtin::addr_mut(G) = 4;
        builtin::amoadd(builtin::addr_mut(w), 1, Order::Relaxed);
        w + p.y * 10 + a[2] * 100 + G * 10000 + *builtin::addr(p.x) * 100000
            + *builtin::addr(K) * 1000000 + of_param(8) * 10000000 + of_sink(2) * 100000000
            + sum * 1000000000
    }
}";
    let want = 8
        + 9 * 10
        + 33 * 100
        + 4 * 10000
        + 100000
        + 6 * 1000000
        + 8 * 10000000
        + 3 * 100000000
        + 3 * 1000000000;
    assert_eq!(run(src).0, want);
}

/// A word reached by `addr` in a `match` arm's binding and a mutable
/// binding: each has a home in memory.
#[test]
fn the_address_of_a_pattern_binding() {
    let src = "fn main() -> Word {
    let o = Some(7);
    match o {
        Some(v) => unsafe { *builtin::addr(v) },
        None => 0,
    }
}";
    assert_eq!(run(src).0, 7);
}

/// A `const fn` builds a static at compile time, through another `const
/// fn` and a generic one, and runs as a function at run time.
#[test]
fn const_fns_build_statics_and_run() {
    let src = "struct P { a: Word, b: Tryte, c: AtomicWord }
const BASE: Word = 40;
const fn mk(a: Word, b: Tryte) -> P { P { a: a, b: b, c: AtomicWord::new(BASE + 2) } }
static S: P = mk(1, -3);
fn main() -> Word {
    let r = mk(5, 6);
    S.a + S.b as Word * 10 + S.c.load(Order::Relaxed) * 100 + r.a * 10000 + r.b as Word * 100000
        + r.c.load(Order::Relaxed) * 1000000
}";
    assert_eq!(run(src).0, 1 - 30 + 42 * 100 + 5 * 10000 + 6 * 100000 + 42 * 1000000);
}

/// The prelude's functions are code only where a program calls them: a
/// program that names none of them compiles to none of them.
#[test]
fn a_program_without_atomics_has_none_of_their_code() {
    let asm = compiled("fn main() -> Word { 0 }").assembly;
    assert!(!asm.contains("AtomicWord"), "{asm}");
    assert!(!asm.contains("UnsafeCell"), "{asm}");
}

// --- addresses of bindings, and statics of atomics -----------------------------

/// A word bound by a plain pattern straight from a scalar scrutinee
/// (`match w { v => .. }`, `if let v = w`) has a home in memory when its
/// address is taken, as a binding inside `Some(v)` has (section 22).
#[test]
fn the_address_of_a_binding_of_a_whole_scalar() {
    let src = "fn f(w: Word) -> Word { match w { 1 => 0, v => unsafe { *builtin::addr(v) } } }
fn main() -> Word {
    let w = 2;
    let x = if let v = w { unsafe { *builtin::addr(v) } } else { 0 };
    f(3) * 10 + x
}";
    assert_eq!(run(src).0, 32);
}

/// An or-pattern's alternatives share one binding, so an addressed one
/// gets one home, whichever alternative matched; and the other scalar
/// scrutinees the review found: a call's result and a field.
#[test]
fn the_address_of_a_binding_in_an_or_pattern_and_of_other_scrutinees() {
    let src = "struct P { a: Word }
fn g() -> Word { 4 }
fn f(w: Word) -> Word { match w { v | v => unsafe { *builtin::addr(v) } } }
fn main() -> Word {
    let p = P { a: 5 };
    let x = match g() { v => unsafe { *builtin::addr(v) } };
    let y = match p.a { v => unsafe { *builtin::addr(v) } };
    f(3) * 100 + x * 10 + y
}";
    assert_eq!(run(src).0, 345);
}

/// A pattern binding of a static's `AtomicWord`, by `match` and `if
/// let`, through a struct and an enum, reaches the static's own word.
#[test]
fn a_pattern_binding_of_a_static_atomic_is_the_static() {
    let src = "struct Counter { hits: AtomicWord }
static C: Counter = Counter { hits: AtomicWord::new(0) };
static S: Option[AtomicWord] = Some(AtomicWord::new(10));
fn main() -> Word {
    match C { Counter { hits } => hits.fetch_add(1, Order::Relaxed) };
    if let Counter { hits } = C { hits.fetch_add(1, Order::Relaxed); }
    match S { Some(a) => a.fetch_add(1, Order::Relaxed), None => 0 };
    if let Some(a) = S { a.fetch_add(1, Order::Relaxed); }
    let s = match S { Some(a) => a.load(Order::Relaxed), None => -1 };
    C.hits.load(Order::Relaxed) * 100 + s
}";
    assert_eq!(run(src).0, 2 * 100 + 12);
}

/// A static array of `AtomicWord`s indexed at run time, and passed as an
/// array and as a slice `let` parameter: every update lands in the static.
/// (`[AtomicWord::new(0); 3]` is refused: a repeat copies, and an
/// `AtomicWord` is not `Copy`.)
#[test]
fn a_static_array_of_atomics_is_never_copied() {
    let src =
        "static A: [AtomicWord; 3] = [AtomicWord::new(0), AtomicWord::new(0), AtomicWord::new(0)];
fn bump_all(a: [AtomicWord; 3]) { for i in 0..3 { a[i].fetch_add(1, Order::Relaxed); } }
fn bump_view(s: [AtomicWord]) { for i in 0..s.len() { s[i].fetch_add(10, Order::Relaxed); } }
fn main() -> Word {
    for i in 0..3 { A[i].fetch_add(i * 100, Order::Relaxed); }
    bump_all(A);
    bump_view(A[1..3]);
    A[0].load(Order::Relaxed) + A[1].load(Order::Relaxed) * 1000
        + A[2].load(Order::Relaxed) * 1000000
}";
    assert_eq!(run(src).0, 1 + 111 * 1000 + 211 * 1000000);
}

/// A cell, or a type that holds one, cannot be cloned: deriving `Clone`
/// would not help, since a copy of a cell is a second cell.
#[test]
fn a_type_holding_a_cell_cannot_be_cloned() {
    let cases = [
        ("AtomicWord::new(0)", "`AtomicWord` holds a cell, so it cannot be cloned"),
        ("UnsafeCell::new(0)", "`UnsafeCell[Word]` is a cell, so it cannot be cloned"),
    ];
    for (init, want) in cases {
        let got = refused(&format!("fn main() {{ let a = {init}; let b = a.clone(); }}"));
        assert!(got.contains(want), "want: {want}\ngot:  {got}");
        assert!(!got.contains("derive"), "{got}");
    }
}

/// A static read, bumped by a call that is never
/// copied into its caller (it recurses), and read again.
#[test]
fn a_static_read_around_a_recursive_call() {
    let src = "static C: AtomicWord = AtomicWord::new(3);
fn bump(n: Word) -> Word { if n > 0 { bump(n - 1) } else { C.fetch_add(1, Order::Relaxed) } }
fn main() -> Word {
    let a = C.load(Order::Relaxed);
    bump(2);
    let b = C.load(Order::Relaxed);
    a * 10 + b
}";
    assert_eq!(run(src).0, 34);
}

/// An `extern fn` taking an `Order` gets it at run time, as any enum
/// argument (docs/tryst.md section 22): the address of a copy of its
/// one-tryte tag, 0 for `Relaxed` to 4 for `SeqCst`, whether the call
/// passes a variant or an `Order` parameter of an instanced caller.
#[test]
fn an_extern_fn_receives_an_order_as_its_tag() {
    let src = "
        extern fn tag(o: Order) -> Word;
        fn pass(o: Order) -> Word { unsafe { tag(o) } }
        fn twice[T: Copy](x: T, o: Order) -> Word { pass(o) * 10 + unsafe { tag(o) } }
        fn main() -> Word {
            let a = unsafe { tag(Order::Relaxed) };
            a + pass(Order::SeqCst) * 100 + unsafe { tag(Order::Release) } * 1000
                + twice(true, Order::AcqRel) * 10000
        }";
    let tag = "tag:    lt    a0, 0(a0)\n        ret\n";
    assert_eq!(run_with(src, tag).0, 400 + 2000 + 330_000);
}
