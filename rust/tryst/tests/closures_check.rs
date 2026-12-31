//! Closures and the `Fn` traits in the checker (docs/tryst.md section
//! 24, and section 26 for a closure that captures a borrow): what a
//! closure captures and which trait it is, the bounds it meets, calls of
//! values, parameters inferred from a bound, and the move and
//! exclusivity checks over captures. Each program is loaded and checked,
//! then put through the exhaustiveness, move and exclusivity checks.
//! tests/closures_run.rs runs closures.

mod common;

use common::with_file;
use detrytus_tryst::check::{Typed, check};
use detrytus_tryst::exclusive::check_exclusive;
use detrytus_tryst::exhaust::check_matches;
use detrytus_tryst::load;
use detrytus_tryst::moves::check_moves;
use detrytus_tryst::resolve::Def;
use detrytus_tryst::syntax::FnKind;
use detrytus_tryst::types::{CaptureMode, ClosureInfo, Ty};

/// The checked program, or the first refusal of any check, as printed.
fn run(src: &str) -> Result<Typed, String> {
    let p = with_file(src, |p| load(p)).map_err(|e| e.to_string())?;
    let t = check(p).map_err(|e| e.to_string())?;
    check_matches(&t).map_err(|e| e.to_string())?;
    check_moves(&t).map_err(|e| e.to_string())?;
    check_exclusive(&t).map_err(|e| e.to_string())?;
    Ok(t)
}

fn ok(src: &str) -> Typed {
    run(src).unwrap_or_else(|e| panic!("refused: {e}\n{src}"))
}

/// Refused with an error on `line` that says `msg`.
fn refused(src: &str, line: usize, msg: &str) {
    match run(src) {
        Ok(_) => panic!("accepted, but should be refused with {msg:?}:\n{src}"),
        Err(e) => {
            assert!(e.contains(msg), "error {e:?} does not say {msg:?}\n{src}");
            assert!(e.contains(&format!("main.tst:{line}: ")), "error {e:?} is not on line {line}");
        }
    }
}

/// The program's only closure: the library, which is checked with it, has
/// some of its own.
fn closure(t: &Typed) -> &ClosureInfo {
    let own = |c: &&ClosureInfo| match c.within {
        Def::Fn(i) | Def::Method(i, _) | Def::TraitMethod(i, _) => {
            t.program.meta[i.0].module != ["prelude"]
        }
        other => panic!("a closure in {other:?}"),
    };
    let found: Vec<_> = t.adts.closures.iter().filter(own).collect();
    assert_eq!(found.len(), 1, "one closure");
    found[0]
}

/// The captures of the program's only closure, by name, and its trait.
fn captures(t: &Typed) -> (Vec<(String, CaptureMode)>, FnKind) {
    let c = closure(t);
    let caps = c
        .captures
        .iter()
        .map(|k| (t.program.locals[k.place.0 as usize].name.clone(), k.mode))
        .collect();
    (caps, c.kind)
}

const APPLY: &str = "fn apply[F: Fn(Word) -> Word](f: F, x: Word) -> Word {\n    f(x)\n}\n";

fn with_apply(body: &str) -> String {
    format!("{APPLY}{body}")
}

#[test]
fn a_closure_meets_fn() {
    let t = ok(&with_apply("fn main() -> Word {\n    let k = 5;\n    apply(fn(x) x + k, 10)\n}\n"));
    // A `Copy` value read is copied in.
    assert_eq!(captures(&t), (vec![("k".to_string(), CaptureMode::Copy)], FnKind::Fn));
    // A value that is not `Copy` is borrowed.
    let t = ok(&with_apply(
        "struct P { k: Word }\nfn main() -> Word {\n    let p = P { k: 5 };\n    apply(fn(x) x + p.k, 10)\n}\n",
    ));
    assert_eq!(captures(&t), (vec![("p".to_string(), CaptureMode::Let)], FnKind::Fn));
    // A closure that captures nothing is `Fn` too, and so is one with a
    // block body and a written type.
    let t = ok(&with_apply("fn main() -> Word { apply(fn(x: Word) { x * x }, 4) }\n"));
    assert_eq!(captures(&t), (vec![], FnKind::Fn));
    // The closure's signature is the bound's.
    let sig = &closure(&t).sig;
    assert_eq!((sig.params.len(), &sig.params[0].ty, &sig.ret), (1, &Ty::Word, &Ty::Word));
}

#[test]
fn a_changing_closure_is_fnmut_not_fn() {
    let src = "fn each[F: FnMut(Word)](inout f: F) {\n    f(1);\n    f(2);\n}\n\
               fn main() -> Word {\n    let mut n = 0;\n    each(fn(x) { n += x; });\n    n\n}\n";
    let t = ok(src);
    assert_eq!(captures(&t), (vec![("n".to_string(), CaptureMode::Inout)], FnKind::FnMut));
    // One that moves a capture out is `FnOnce`.
    let src = "struct Token { n: Word }\nfn spend(sink t: Token) -> Word { t.n }\n\
               fn once[F: FnOnce() -> Word](sink f: F) -> Word { f() }\n\
               fn main() -> Word {\n    let t = Token { n: 7 };\n    once(fn() spend(t))\n}\n";
    let t = ok(src);
    assert_eq!(captures(&t), (vec![("t".to_string(), CaptureMode::Move)], FnKind::FnOnce));
    // Changing a capture needs it mutable, as anywhere.
    refused(
        "fn each[F: FnMut(Word)](inout f: F) { f(1); }\n\
         fn main() {\n    let n = 0;\n    each(fn(x) { n += x; });\n}\n",
        4,
        "`n` is not mutable, so it cannot be assigned to",
    );
    // Calling an `FnMut` value changes it: the parameter is `inout`.
    refused(
        "fn each[F: FnMut(Word)](f: F) {\n    f(1);\n}\nfn main() {}\n",
        2,
        "`f` is not mutable, so it cannot be called as `FnMut`",
    );
}

#[test]
fn an_fnmut_where_fn_is_bound_is_refused() {
    refused(
        &with_apply(
            "fn main() -> Word {\n    let mut n = 0;\n    apply(fn(x) { n += 1; x }, 1)\n}\n",
        ),
        6,
        "`apply` needs `F` to be `Fn(Word) -> Word`, and the closure is `FnMut`: it changes `n`",
    );
    refused(
        "struct Token { n: Word }\nfn spend(sink t: Token) -> Word { t.n }\n\
         fn twice[F: FnMut() -> Word](inout f: F) -> Word { f() }\n\
         fn main() -> Word {\n    let t = Token { n: 7 };\n    twice(fn() spend(t))\n}\n",
        6,
        "the closure is `FnOnce`: it moves `t`",
    );
    // A parameter bounded `Fn` meets `FnMut`, never the other way.
    ok("fn each[F: FnMut(Word)](inout f: F) { f(1); }\n\
        fn pass[G: Fn(Word)](sink mut g: G) { each(inout g); }\nfn main() {}\n");
}

#[test]
fn an_fnonce_closure_called_twice_is_refused() {
    refused(
        "fn twice[F: FnOnce() -> Word](sink f: F) -> Word {\n    f() + f()\n}\nfn main() {}\n",
        2,
        "`f` is used after it was moved on line 2: it is `FnOnce`, and a call uses it up",
    );
    // Calling an `FnOnce` value moves it, so it cannot be borrowed.
    refused(
        "fn once[F: FnOnce() -> Word](f: F) -> Word {\n    f()\n}\nfn main() {}\n",
        2,
        "`f` is borrowed, so it cannot be moved: take the parameter `sink`",
    );
    // A closure held in a local, called twice.
    refused(
        "struct Token { n: Word }\nfn spend(sink t: Token) -> Word { t.n }\n\
         fn main() -> Word {\n    let t = Token { n: 7 };\n    let c = fn() spend(t);\n    c() + c()\n}\n",
        6,
        "`c` is used after it was moved on line 6: it is `FnOnce`",
    );
    // Once is fine.
    ok("fn once[F: FnOnce() -> Word](sink f: F) -> Word { f() }\nfn main() {}\n");
}

#[test]
fn a_named_function_meets_a_bound() {
    ok(&with_apply(
        "fn double(x: Word) -> Word { x * 2 }\nfn main() -> Word { apply(double, 4) }\n",
    ));
    // A method by its path, and a generic function its bound fixes.
    ok(&with_apply(
        "struct Dev { n: Word }\nimpl Dev {\n    fn twice(x: Word) -> Word { x * 2 }\n    fn run() -> Word { apply(Self::twice, 1) + apply(Dev::twice, 2) }\n}\n\
         fn same[T: Copy](x: T) -> T { x }\nfn main() -> Word { apply(same, 3) }\n",
    ));
    refused(
        &with_apply(
            "fn neg(x: Tryte) -> Tryte { -x }\nfn main() -> Word {\n    apply(neg, 4)\n}\n",
        ),
        6,
        "`apply` needs `F` to be `Fn(Word) -> Word`, and `neg` is `fn(Tryte) -> Tryte`",
    );
    // A function is no value otherwise.
    refused(
        "fn double(x: Word) -> Word { x * 2 }\nfn main() {\n    let g = double;\n}\n",
        3,
        "`double` is a function: call it",
    );
}

#[test]
fn params_are_inferred_from_the_bound() {
    // Types and modes both: `x` is an `inout Word` here.
    let src = "fn each[F: FnMut(inout Word)](inout v: [Word; 3], inout f: F) {\n    f(inout v[0]);\n}\n\
               fn main() -> Word {\n    let mut v = [1, 2, 3];\n    each(inout v, fn(x) { x += 1; });\n    v[0]\n}\n";
    let t = ok(src);
    let sig = &closure(&t).sig;
    assert_eq!(sig.params[0].mode, detrytus_tryst::syntax::Mode::Inout);
    // A written mode or type is checked against the bound.
    refused(
        &with_apply("fn main() -> Word {\n    apply(fn(inout x) x, 1)\n}\n"),
        5,
        "the closure takes `x` as `inout x`, and the bound `Fn(Word) -> Word` takes it as `x`",
    );
    refused(
        &with_apply("fn main() -> Word {\n    apply(fn(x: Tryte) 1, 1)\n}\n"),
        5,
        "the closure takes `x` as `Tryte`, and the bound `Fn(Word) -> Word` takes it as `Word`",
    );
    refused(
        &with_apply("fn main() -> Word {\n    apply(fn(x, y) x, 1)\n}\n"),
        5,
        "the closure takes 2 parameters, and the bound `Fn(Word) -> Word` 1",
    );
    // The bound a closure meets may come later than the closure: here,
    // from the `impl` whose method is called (section 24's example).
    ok("struct Holder[F] { f: F }\n\
        impl[F: Fn(Word) -> Word] Holder[F] {\n    fn call(self, x: Word) -> Word { (self.f)(x) }\n}\n\
        fn pick(v: [Word], i: Word) -> Word {\n    let h = Holder { f: fn(j) v[j] };\n    h.call(i)\n}\n\
        fn main() -> Word {\n    let v = [4, 5, 6];\n    pick(v[..], 1)\n}\n");
    // With no bound at all, a type must be written.
    refused(
        "fn main() {\n    let f = fn(x) x;\n}\n",
        2,
        "the type of `x` is not known: write it, as `x: T`, or pass the closure where an `Fn` bound gives it",
    );
    ok("fn main() -> Word {\n    let f = fn(x: Word) x + 1;\n    f(2)\n}\n");
}

#[test]
fn an_escaping_closure_cannot_capture_a_borrow() {
    // `P` is not `Copy`, so a closure that reads it borrows it.
    refused(
        "struct P { x: Word }\nfn main() {\n    let k = P { x: 1 };\n    let fs = [fn() k.x + 1];\n}\n",
        4,
        "a closure that escapes cannot capture `k`, a borrow",
    );
    // A block's value cannot hold a borrow of the block's own binding.
    refused(
        "struct P { x: Word }\nfn main() {\n    let c = {\n        let w = P { x: 1 };\n        fn() w.x\n    };\n}\n",
        3,
        "a closure that escapes cannot capture `w`, a borrow",
    );
    refused(
        "struct P { x: Word }\nstruct Holder[F] { f: F }\nfn main() {\n    let h = {\n        let w = P { x: 1 };\n        Holder { f: fn() w.x }\n    };\n}\n",
        4,
        "`h` holds a borrow of `w`, which cannot outlive its block",
    );
    // One that captures by move only holds no borrow.
    ok("struct Token { n: Word }\nfn spend(sink t: Token) -> Word { t.n }\n\
        fn main() {\n    let t = Token { n: 1 };\n    let fs = [fn() spend(t)];\n}\n");
    // A closure that captures a borrow may be passed to any parameter,
    // `sink` included, and put in a borrow-holding value.
    ok("fn keep[F: Fn() -> Word](sink f: F) -> Word { f() }\n\
        struct Holder[F] { f: F }\nstruct P { x: Word }\n\
        fn main() -> Word {\n    let k = P { x: 1 };\n    let h = Holder { f: fn() k.x };\n    keep(fn() k.x + 1) + (h.f)()\n}\n");
    // Returned through a generic function's `sink` parameter, it keeps
    // its borrow, and its result holds it.
    refused(
        "fn id[F](sink f: F) -> F { f }\nstruct P { x: Word }\nfn main() {\n    let g = {\n        let w = P { x: 1 };\n        id(fn() w.x)\n    };\n}\n",
        4,
        "a closure that escapes cannot capture `w`, a borrow",
    );
    ok(
        "fn id[F](sink f: F) -> F { f }\nstruct P { x: Word }\nfn main() -> Word {\n    let k = P { x: 1 };\n    let g = id(fn() k.x);\n    g()\n}\n",
    );
}

/// A closure's read of a `Copy` value copies it in, so the closure holds
/// no borrow of it: it may leave the block, and the place stays free.
#[test]
fn a_closure_copies_what_it_reads_of_a_copy_value() {
    ok("fn main() {\n    let k = 1;\n    let fs = [fn() k + 1];\n}\n");
    ok(
        "fn id[F](sink f: F) -> F { f }\nfn main() -> Word {\n    let g = {\n        let w = 5;\n        id(fn() w + 1)\n    };\n    g()\n}\n",
    );
    // The value is the one at the closure's making: a later change of the
    // place is no conflict (what the call sees is lowering's to show).
    let t = ok(
        "fn main() -> Word {\n    let mut n = 1;\n    let f = fn() n + 1;\n    n = 2;\n    f() + n\n}\n",
    );
    assert_eq!(captures(&t), (vec![("n".to_string(), CaptureMode::Copy)], FnKind::Fn));
    // A change of a `Copy` capture is still a borrow.
    let t = ok(
        "fn main() -> Word {\n    let mut n = 1;\n    let mut f = fn() { n += 1; };\n    f();\n    n\n}\n",
    );
    assert_eq!(captures(&t), (vec![("n".to_string(), CaptureMode::Inout)], FnKind::FnMut));
    // A read of a value that is not `Copy` is still a borrow, even of a
    // `Copy` part of it.
    refused(
        "fn id[F](sink f: F) -> F { f }\nstruct P { x: Word }\nfn main() -> Word {\n    let g = {\n        let w = P { x: 5 };\n        id(fn() w.x + 1)\n    };\n    g()\n}\n",
        4,
        "a closure that escapes cannot capture `w`, a borrow",
    );
}

#[test]
fn a_capture_keeps_its_place_borrowed() {
    refused(
        "fn main() {\n    let mut n = 0;\n    let mut c = fn() { n += 1; };\n    n = 5;\n    c();\n}\n",
        4,
        "cannot assign to `n`: `c` (line 3) borrows `n` and is used later",
    );
    // After the closure's last use, the place is free again.
    ok(
        "fn main() -> Word {\n    let mut n = 0;\n    let mut c = fn() { n += 1; };\n    c();\n    n = 5;\n    n\n}\n",
    );
    // A shared capture keeps writes out, not reads.
    refused(
        "struct P { x: Word }\nfn main() -> Word {\n    let mut n = P { x: 0 };\n    let c = fn() n.x;\n    n.x += 1;\n    c()\n}\n",
        5,
        "`c` (line 4) borrows `n` and is used later",
    );
    ok(
        "struct P { x: Word }\nfn main() -> Word {\n    let n = P { x: 2 };\n    let c = fn() n.x;\n    n.x + c()\n}\n",
    );
}

/// A closure that changes a capture while the place is borrowed
/// elsewhere is an exclusivity error.
#[test]
fn a_changing_capture_of_a_borrowed_place_is_refused() {
    refused(
        "struct P { x: Word }\nfn main() {\n    let mut n = P { x: 0 };\n    let r = fn() n.x;\n    let mut w = fn() { n.x += 1; };\n    w();\n    r();\n}\n",
        5,
        "`r` (line 4) borrows `n` and is used later",
    );
    // A closure passed to a call keeps its captures borrowed for the call.
    refused(
        "fn both[F: FnMut()](inout x: Word, inout f: F) { f(); }\n\
         fn main() {\n    let mut n = 0;\n    both(inout n, fn() { n += 1; });\n}\n",
        4,
        "`n` is already passed `inout` to this call",
    );
    // So the closure first: what it borrows stays borrowed for the call.
    refused(
        "fn both[F: Fn() -> Word](f: F, inout x: P) { x.x = f(); }\nstruct P { x: Word }\n\
         fn main() {\n    let mut n = P { x: 0 };\n    both(fn() n.x + 1, inout n);\n}\n",
        5,
        "cannot pass `n` `inout`: `n` is borrowed by this call",
    );
}

#[test]
fn calling_what_is_not_a_closure_is_refused() {
    refused("fn main() {\n    let x = 1;\n    x();\n}\n", 3, "`x` is not a function");
    // A bound without `Fn` gives no call.
    refused(
        "fn g[T: Copy](t: T) {\n    t();\n}\nfn main() {}\n",
        2,
        "`T` has no `Fn` bound, so `t` cannot be called",
    );
    // A closure local called directly takes its own signature.
    refused(
        "fn main() {\n    let f = fn(x: Word) x;\n    f(true);\n}\n",
        3,
        "expected `Word`, found `bool`",
    );
}

#[test]
fn a_closure_returns_no_view() {
    refused(
        "fn main() {\n    let v = [1, 2];\n    let f = fn() v[..];\n    f();\n}\n",
        3,
        "a closure cannot return a slice",
    );
}

/// A closure's code is one for every instance of the function it is
/// written in, and a call through an `Fn` bound passes values: neither
/// has the constant an `Order` parameter needs (section 22).
#[test]
fn an_order_parameter_does_not_reach_a_closure() {
    refused(
        "fn st(p: *mut Word, o: Order) {\n    let f = fn() unsafe {\n        builtin::store(p, 1, o);\n    };\n    f();\n}\nfn main() {}\n",
        3,
        "in a closure a parameter is none",
    );
    refused(
        "fn ld(w: Word, o: Order) -> Word { w }\nfn two[F: Fn(Word, Order) -> Word](f: F) -> Word { f(1, Order::SeqCst) }\nfn main() -> Word {\n    two(ld)\n}\n",
        4,
        "`ld` takes `o` as a constant `Order`, which a call through an `Fn` bound cannot give",
    );
    // A variant written in a closure is a constant.
    ok(
        "fn st(p: *mut Word) {\n    let f = fn() unsafe { builtin::store(p, 1, Order::Release); };\n    f();\n}\nfn main() {}\n",
    );
}

#[test]
fn a_fn_item_in_a_block_is_named() {
    let src = "fn main() {\n    fn g() {}\n}\n";
    match with_file(src, |p| load(p)) {
        Ok(_) => panic!("loaded"),
        Err(e) => assert!(
            e.message.contains("a `fn` item is not allowed inside a block"),
            "{}",
            e.message
        ),
    }
}

/// An impl's method keeps the trait's `Fn` bounds, as it keeps its other
/// bounds (section 14).
#[test]
fn an_impl_keeps_a_trait_method_s_fn_bound() {
    let tr = "trait Each {\n    fn each[F: Fn(Word) -> Word](self, f: F) -> Word;\n}\nstruct S { n: Word }\n";
    ok(&format!(
        "{tr}impl Each for S {{\n    fn each[G: Fn(Word) -> Word](self, f: G) -> Word {{ f(self.n) }}\n}}\nfn main() {{}}\n"
    ));
    refused(
        &format!(
            "{tr}impl Each for S {{\n    fn each[F: Fn(Tryte) -> Word](self, f: F) -> Word {{ 0 }}\n}}\nfn main() {{}}\n"
        ),
        6,
        "the impl of `Each` for `S` changes the signature of `each`: `F` is bounded otherwise than the trait's `F`",
    );
    refused(
        &format!(
            "{tr}impl Each for S {{\n    fn each[F: FnMut(Word) -> Word](self, f: F) -> Word {{ 0 }}\n}}\nfn main() {{}}\n"
        ),
        6,
        "`F` is bounded otherwise than the trait's `F`",
    );
}

/// A closure's parameters are read from its bound once the rest of the
/// call has fixed the types the bound names.
#[test]
fn a_closure_argument_waits_for_the_others() {
    // Only `t`, after the closure, fixes `T`: nothing around the call does.
    ok("fn map1[T, F: Fn(T) -> T](f: F, x: T) -> T { f(x) }\n\
        fn main() {\n    let t: Tryte = 2;\n    let r = map1(fn(x) x + 1, t);\n}\n");
    ok(
        "fn map1[T, F: Fn(T) -> T](f: F, x: T) -> T { f(x) }\nfn main() -> Word { map1(fn(x) x + 1, 2) }\n",
    );
}

/// Two closures are two types, and the error says why.
#[test]
fn two_closures_are_two_types() {
    refused(
        "fn main() {\n    let mut f = fn() 1;\n    f = fn() 1;\n}\n",
        3,
        "expected `closure`, found `closure`: each closure has a type of its own",
    );
}

/// A function whose result views a parameter meets no `Fn` bound.
#[test]
fn a_function_with_from_is_no_closure() {
    refused(
        "struct Window { rows: [Word], at: Word }\n\
         fn mk(v: [Word]) -> Window from v { Window { rows: v, at: 0 } }\n\
         fn use_it[F: Fn([Word]) -> Window](f: F) {}\n\
         fn main() {\n    use_it(mk);\n}\n",
        5,
        "`mk` returns a view (`from`), which an `Fn` bound cannot say: pass a closure",
    );
}

/// A value call's result keeps the borrows its `sink` arguments hold, as
/// a named function's result does (section 26): a closure, or a value
/// with an `Fn` bound, passed a borrow-holding value through a `sink`
/// parameter may hand it back.
#[test]
fn a_value_call_s_result_keeps_what_its_sink_arguments_borrow() {
    let window = "struct Window { rows: [Word], at: Word }\n";
    // A closure in a local, returned from.
    refused(
        &format!(
            "{window}fn leak() -> Window {{\n    let a = [1, 2, 3];\n    let c = fn(sink w: Window) w;\n    c(Window {{ rows: a[..], at: 0 }})\n}}\nfn main() {{}}\n"
        ),
        5,
        "a borrow of `a`",
    );
    // A value with an `Fn` bound.
    refused(
        &format!(
            "{window}fn run[F: FnOnce(sink Window) -> Window](sink f: F) -> Window {{\n    let a = [1, 2, 3];\n    f(Window {{ rows: a[..], at: 0 }})\n}}\nfn main() {{}}\n"
        ),
        4,
        "a borrow of `a`",
    );
    // A `let` argument's borrows cannot reach the result: the closure
    // that would hand it back is refused in its own body.
    refused(
        &format!(
            "{window}fn run[F: FnOnce(Window) -> Window](sink f: F) -> Word {{\n    let a = [1, 2, 3];\n    f(Window {{ rows: a[..], at: 0 }}).at\n}}\nfn main() -> Word {{\n    run(fn(w) w)\n}}\n"
        ),
        7,
        "`w` holds a borrow its caller gave it, so it cannot be returned",
    );
    // Kept past the block of what it borrows.
    refused(
        &format!(
            "{window}fn main() -> Word {{\n    let c = fn(sink w: Window) w;\n    let h = {{\n        let a = [1, 2, 3];\n        c(Window {{ rows: a[..], at: 0 }})\n    }};\n    h.rows[0]\n}}\n"
        ),
        4,
        "a borrow of `a`",
    );
}

/// A function whose result views a parameter (`from`, section 19) passed
/// where an `Fn` bound takes it: the bound has no `from`, so the generic
/// code that calls it cannot see the borrow. Refused, by whichever check.
#[test]
fn a_function_returning_a_view_does_not_leak_through_a_bound() {
    let src = "struct Window { rows: [Word], at: Word }\n\
               fn mk(v: [Word]) -> Window from v { Window { rows: v, at: 0 } }\n\
               fn leak[F: Fn([Word]) -> Window](f: F) -> Window {\n    let a = [1, 2, 3];\n    f(a[..])\n}\n\
               fn main() -> Word { leak(mk).rows[0] }\n";
    assert!(run(src).is_err(), "accepted, but `leak` returns a view of its own `a`:\n{src}");
}

/// Calling an `FnMut` value changes it, so an element of a `let` borrow
/// is no more callable that way than a `let` local is.
#[test]
fn an_fnmut_element_of_a_let_borrow_cannot_be_called() {
    refused(
        "fn g[F: FnMut()](fs: [F; 2]) {\n    (fs[0])();\n}\nfn main() {}\n",
        2,
        "cannot be called as `FnMut`",
    );
    refused(
        "fn g[F: FnMut()](fs: [F]) {\n    (fs[0])();\n}\nfn main() {}\n",
        2,
        "cannot be called as `FnMut`",
    );
}

/// A closure with its parameters written meets a trait impl's `Fn` bound
/// (section 24: a bound is met by every closure at least as capable).
#[test]
fn a_closure_meets_a_trait_impl_s_fn_bound() {
    ok("trait Run { fn run(self) -> Word; }\nstruct H[F] { f: F }\n\
        impl[F: Fn(Word) -> Word] Run for H[F] {\n    fn run(self) -> Word { (self.f)(1) }\n}\n\
        fn go[R: Run](r: R) -> Word { r.run() }\n\
        fn main() -> Word { go(H { f: fn(j: Word) j + 1 }) }\n");
}

/// A closure whose parameter types are written still reads their modes
/// from the bound it meets later (section 24): here an inherent impl's
/// `FnMut(inout Word)`, met at the method call after the struct literal.
#[test]
fn a_written_type_still_takes_its_mode_from_a_later_bound() {
    ok("struct H[F] { f: F }\n\
        impl[F: FnMut(inout Word)] H[F] {\n    fn call(inout self, inout x: Word) { (self.f)(inout x); }\n}\n\
        fn main() -> Word {\n    let mut h = H { f: fn(x: Word) { x += 1; } };\n    let mut n = 1;\n    h.call(inout n);\n    n\n}\n");
}

/// A trait's bound gives a closure in a type argument no parameter types,
/// so one with a type unwritten is refused by name, saying to write it.
#[test]
fn an_unwritten_type_behind_a_trait_bound_is_named() {
    refused(
        "trait Run { fn run(self) -> Word; }\nstruct H[F] { f: F }\n\
         impl[F: Fn(Word) -> Word] Run for H[F] {\n    fn run(self) -> Word { (self.f)(1) }\n}\n\
         fn go[R: Run](r: R) -> Word { r.run() }\n\
         fn main() -> Word {\n    go(H { f: fn(j) j + 1 })\n}\n",
        8,
        "the closure's parameter `j` has no type written, and a bound behind a trait gives it none: write it, as `j: T`",
    );
}

/// The hint to write a closure's parameter types goes only with a trait
/// bound an `Fn` bound behind it could have met: a type that lacks the
/// trait for another reason is not helped by writing them.
#[test]
fn an_unrelated_trait_bound_does_not_ask_for_parameter_types() {
    let src = "struct H[F] { f: F }\nfn cp[R: Copy](r: R) {}\nfn main() {\n    cp(H { f: fn(j) j + 1 });\n}\n";
    match run(src) {
        Ok(_) => panic!("accepted, but `H[closure]` is not `Copy`:\n{src}"),
        Err(e) => {
            assert!(e.contains("`cp` needs `H[closure]` to be `Copy`"), "{e}");
            assert!(!e.contains("has no type written"), "a hint that cannot help: {e}");
        }
    }
}

/// A closure whose parameters' types are written is checked when a trait
/// bound needs it, its modes `let`; when an impl's `Fn` bound then
/// refuses it, the error says why, and for a mode, what to write.
#[test]
fn a_written_closure_refused_by_an_impl_bound_says_why() {
    let head = "trait Run { fn run(inout self); }\nstruct H[F] { f: F }\nimpl[F: FnMut(inout Word)] Run for H[F] {\n    fn run(inout self) { let mut w = 0; (self.f)(inout w); }\n}\nfn go[R: Run](r: R) {}\n";
    for (body, why) in [
        ("go(H { f: fn(x: Word) {} });", "write `inout`"),
        ("go(H { f: fn(x: Word, y: Word) {} });", "the closure is `Fn(Word, Word)`"),
        ("go(H { f: fn(x: bool) {} });", "the closure is `Fn(bool)`"),
    ] {
        let src = format!("{head}fn main() {{\n    {body}\n}}\n");
        match run(&src) {
            Ok(_) => panic!("accepted:\n{src}"),
            Err(e) => {
                assert!(e.contains("`go` needs `H[closure]` to be `Run`"), "{e}");
                assert!(e.contains(why), "{e} does not say {why:?}");
            }
        }
    }
}

/// Nor does an impl whose bound on the closure is not an `Fn` bound.
#[test]
fn an_impl_bound_that_is_not_fn_gives_no_closure_hint() {
    let src = "trait Tr {}\nstruct H[F] { f: F }\nimpl[F: Ord] Tr for H[F] {}\nfn go[R: Tr](r: R) {}\nfn main() {\n    go(H { f: fn(j) j + 1 });\n}\n";
    match run(src) {
        Ok(_) => panic!("accepted, but a closure is not `Ord`:\n{src}"),
        Err(e) => {
            assert!(e.contains("`go` needs `H[closure]` to be `Tr`"), "{e}");
            assert!(!e.contains("has no type written"), "a hint that cannot help: {e}");
        }
    }
}
