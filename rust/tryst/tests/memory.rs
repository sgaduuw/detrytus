//! The builtins that move values through raw pointers (docs/tryst.md
//! section 30): what each does to a word, a tryte, a struct and `()`,
//! and where each is refused.

mod common;

use common::*;

const NOISY: &str = "
static mut LOG: Word = 0;
struct Noisy { id: Word }
impl Drop for Noisy {
    fn drop(inout self) { unsafe { LOG = LOG * 10 + self.id; } }
}
fn n(id: Word) -> Noisy { Noisy { id: id } }
fn note(d: Word) { unsafe { LOG = LOG * 10 + d; } }
";

/// The log of a `work` with this body.
fn body(b: &str) -> i64 {
    exit(&format!("{NOISY}fn work() {{ {b} }}\nfn main() -> Word {{ work(); unsafe {{ LOG }} }}"))
}

/// Where the refusal of `src` points, and what it says.
fn refused_at(src: &str) -> (usize, String) {
    match with_file(src, |p| detrytus_tryst::compile(p)) {
        Ok(_) => panic!("compiled, but should not have"),
        Err(e) => {
            assert!(e.error.file.ends_with("main.tst"), "{:?}", e.error);
            (e.error.line, e.error.message)
        }
    }
}

// --- what each does -----------------------------------------------------------

#[test]
fn take_and_put_move_a_word_a_tryte_and_a_struct() {
    let src = "
        struct Mix { t: Tryte, w: Word, u: Tryte }
        struct Small { a: Tryte, b: Tryte }
        fn main() -> Word {
            let mut w = 5;
            let mut t: Tryte = 6;
            let mut m = Mix { t: 1, w: 2, u: 3 };
            let mut s = Small { a: 4, b: 5 };
            unsafe {
                builtin::put(builtin::addr_mut(w), builtin::take(builtin::addr(w)) + 1);
                builtin::put(builtin::addr_mut(t), builtin::take(builtin::addr(t)) + 1);
                let old = builtin::take(builtin::addr(m));
                builtin::put(builtin::addr_mut(m), Mix { t: old.u, w: old.w * 2, u: old.t });
                let was = builtin::take(builtin::addr(s));
                builtin::put(builtin::addr_mut(s), Small { a: was.b, b: was.a });
            }
            assert_eq(w, 6);
            assert_eq(t, 7);
            m.t as Word * 10000 + m.w * 1000 + m.u as Word * 100
                + s.a as Word * 10 + s.b as Word
        }";
    assert_eq!(exit(src), 34_154);
}

#[test]
fn copy_moves_values_that_overlap_either_way() {
    let src = "
        fn digits(a: [Word]) -> Word { let mut t = 0; for x in a { t = t * 10 + x; } t }
        fn small(a: [Tryte]) -> Word { let mut t = 0; for x in a { t = t * 10 + x as Word; } t }
        fn main() -> Word {
            let mut a = [1, 2, 3, 4, 5];
            let mut b = [1, 2, 3, 4, 5];
            let mut c: [Tryte; 5] = [1, 2, 3, 4, 5];
            unsafe {
                builtin::copy(builtin::addr_mut(a[1]), builtin::addr(a[0]), 3);
                builtin::copy(builtin::addr_mut(b[0]), builtin::addr(b[1]), 4);
                builtin::copy(builtin::addr_mut(c[2]), builtin::addr(c[0]), 3);
                builtin::copy(builtin::addr_mut(a[0]), builtin::addr(a[4]), 0);
            }
            assert_eq(digits(a[..]), 11235);
            assert_eq(digits(b[..]), 23455);
            small(c[..])
        }";
    assert_eq!(exit(src), 12_123);
}

#[test]
fn copy_moves_structs_whole() {
    let src = "
        struct Mix { t: Tryte, w: Word }
        fn main() -> Word {
            let mut a = [Mix { t: 1, w: 2 }, Mix { t: 3, w: 4 }, Mix { t: 5, w: 6 }];
            unsafe { builtin::copy(builtin::addr_mut(a[1]), builtin::addr(a[0]), 2); }
            let mut t = 0;
            for m in a[..] { t = t * 100 + m.t as Word * 10 + m.w; }
            t
        }";
    assert_eq!(exit(src), 121_234);
}

#[test]
fn size_is_from_one_value_to_the_next() {
    let src = "
        struct Mix { t: Tryte, w: Word }
        struct Small { a: Tryte, b: Tryte }
        fn size_of[T](p: *const T) -> Word { unsafe { builtin::size(p) } }
        fn main() -> Word {
            let at = 0;
            assert_eq(size_of(at as *const Word), 3);
            assert_eq(size_of(at as *const Tryte), 1);
            assert_eq(size_of(at as *const Mix), 6);
            assert_eq(size_of(at as *const Small), 2);
            assert_eq(size_of(at as *const [Small; 5]), 10);
            size_of(at as *const ())
        }";
    assert_eq!(exit(src), 0);
}

#[test]
fn nothing_moves_for_unit() {
    let src = "
        fn main() -> Word {
            let mut u = ();
            unsafe {
                let p = builtin::addr_mut(u);
                builtin::put(p, builtin::take(p as *const ()));
                builtin::copy(p, p as *const (), 1000);
            }
            7
        }";
    assert_eq!(exit(src), 7);
}

#[test]
fn slice_is_a_view_of_a_from_parameter() {
    let src = "
        struct Few { all: [Word; 4], n: Word }
        impl Few {
            fn view(self) -> [Word] from self {
                unsafe { builtin::slice(builtin::addr(self.all[0]), self.n) }
            }
            fn change(inout self) -> [Word] from self {
                if self.n == 0 { return unsafe { builtin::slice(builtin::addr(self.all[0]), 0) }; }
                unsafe { builtin::slice(builtin::addr(self.all[0]), self.n) }
            }
        }
        fn main() -> Word {
            let mut f = Few { all: [1, 2, 3, 4], n: 3 };
            { let c = f.change(); c[1] = 7; }
            let mut t = f.view().len();
            for x in f.view() { t = t * 10 + x; }
            t
        }";
    assert_eq!(exit(src), 3173);
}

#[test]
fn a_view_made_by_slice_borrows_what_it_is_from() {
    let src = "
        struct Few { all: [Word; 4], n: Word }
        impl Few {
            fn view(self) -> [Word] from self {
                unsafe { builtin::slice(builtin::addr(self.all[0]), self.n) }
            }
        }
        fn main() -> Word {
            let mut f = Few { all: [1, 2, 3, 4], n: 3 };
            let v = f.view();
            f.n = 1;
            v[2]
        }";
    let (line, message) = refused_at(src);
    assert_eq!(line, 11, "{message}");
    assert!(message.contains("`f") && message.contains("`v`"), "{message}");
}

// --- dropping -----------------------------------------------------------------

#[test]
fn take_then_scope_end_drops_once() {
    // `put` drops neither what was there nor its argument here.
    let src = "
        let mut a = n(1);
        unsafe {
            let p = builtin::addr_mut(a);
            let old = builtin::take(p as *const Noisy);
            builtin::put(p, n(2));
        }
        note(3);";
    assert_eq!(body(src), 132);
}

#[test]
fn a_value_taken_and_not_kept_is_dropped_at_once() {
    let src = "
        let mut a = n(1);
        unsafe {
            let p = builtin::addr_mut(a);
            builtin::take(p as *const Noisy);
            note(5);
            let b = n(2);
            builtin::put(p, b);
            note(6);
        }";
    assert_eq!(body(src), 1562);
}

// --- refusals -----------------------------------------------------------------

#[test]
fn each_needs_unsafe() {
    for (call, name) in [
        ("builtin::take(p as *const Word);", "take"),
        ("builtin::put(p, 1);", "put"),
        ("builtin::copy(p, p as *const Word, 1);", "copy"),
        ("builtin::size(p as *const Word);", "size"),
        ("builtin::slice(p as *const Word, 1);", "slice"),
    ] {
        let e = refused(&format!("fn f(p: *mut Word) {{ {call} }}\nfn main() {{}}"));
        assert_eq!(e, format!("`builtin::{name}` needs `unsafe`"));
    }
}

#[test]
fn each_says_what_it_takes() {
    for (call, say) in [
        ("builtin::take(p);", "`p` as a `*const T`, not `*mut Word`"),
        ("builtin::put(p as *const Word, 1);", "`p` as a `*mut T`, not `*const Word`"),
        ("builtin::copy(p, 5, 1);", "`from` as a `*const T`, not `Word`"),
        ("builtin::size(5);", "`p` as a `*const T`, not `Word`"),
        ("builtin::put(p, true);", "expected `Word`, found `bool`"),
        ("builtin::copy(p, 0 as *const Tryte, 1);", "expected `*const Word`, found `*const Tryte`"),
        ("builtin::take();", "takes 1 argument, but 0 are given"),
        ("builtin::put(p);", "takes 2 arguments, but 1 are given"),
    ] {
        let e = refused(&format!("fn f(p: *mut Word) {{ unsafe {{ {call} }} }}\nfn main() {{}}"));
        assert!(e.contains(say), "{call}: {e}");
    }
}

#[test]
fn slice_is_only_a_from_result() {
    for body in [
        // Passed on, looked into, or put in a value.
        "{ unsafe { builtin::slice(builtin::addr(a[0]), 1).len() } }",
        "{ unsafe { builtin::slice(builtin::addr(a[0]), 1)[0] } }",
        "{ unsafe { for x in builtin::slice(builtin::addr(a[0]), 1) { return x; } } 0 }",
        "{ unsafe { first(builtin::slice(builtin::addr(a[0]), 1)) } }",
    ] {
        let e = refused(&format!(
            "fn first(a: [Word]) -> Word {{ a[0] }}
             fn f(a: [Word]) -> Word {body}
             fn main() {{}}"
        ));
        assert!(
            e.contains("`builtin::slice` is only the result of a function with `from`"),
            "{body}: {e}"
        );
    }
    let e = refused(
        "fn f(a: [Word]) -> Word { unsafe { let v = builtin::slice(builtin::addr(a[0]), 1); v[0] } }
         fn main() {}",
    );
    assert!(e.contains("a slice is bound by `let` only from"), "{e}");
    let e = refused(
        "fn f(a: [Word]) -> [Word] { unsafe { builtin::slice(builtin::addr(a[0]), 1) } }
         fn main() {}",
    );
    assert!(e.contains("from"), "{e}");
}

const VIEW: &str = "struct View { of: [Word], n: Word }\n";

#[test]
fn moving_a_borrow_through_a_pointer_is_refused() {
    for (call, name) in [
        ("let v = builtin::take(p as *const View);", "take"),
        ("let a = [1]; builtin::put(p, View { of: a[..], n: 1 });", "put"),
        ("builtin::copy(p, p as *const View, 1);", "copy"),
    ] {
        let e =
            refused(&format!("{VIEW}fn f(p: *mut View) {{ unsafe {{ {call} }} }}\nfn main() {{}}"));
        assert!(e.contains(&format!("`builtin::{name}` cannot move a `View`")), "{e}");
        assert!(e.contains("holds a borrow"), "{e}");
    }
}

#[test]
fn a_generic_function_that_moves_a_borrow_is_refused_at_the_call() {
    let src = format!(
        "{VIEW}fn give[T](inout at: T, sink x: T) -> T {{
            unsafe {{
                let p = builtin::addr_mut(at);
                let old = builtin::take(p as *const T);
                builtin::put(p, x);
                old
            }}
        }}
        fn between[T](inout at: T, sink x: T) -> T {{ give(inout at, x) }}
        fn main() -> Word {{
            let a = [1];
            let b = [2];
            let mut v = View {{ of: a[..], n: 1 }};
            assert_eq(between(inout v.n, 3), 1);
            let old = between(inout v, View {{ of: b[..], n: 2 }});
            old.n
        }}"
    );
    // The call that made it, as for every refused instance: a generic
    // function of the program's own is the program's to look into.
    let (line, message) = refused_at(&src);
    assert_eq!(line, 10, "{message}");
    assert!(message.contains("`View`") && message.contains("holds a borrow"), "{message}");
}

#[test]
fn a_value_larger_than_memory_is_refused() {
    let src = "
        fn size_of[T](p: *const T) -> Word { unsafe { builtin::size(p) } }
        fn main() -> Word { size_of(0 as *const [[Word; 3000000]; 3000000]) }";
    let (line, message) = refused_at(src);
    assert_eq!(line, 3, "{message}");
    assert!(message.contains("larger than memory"), "{message}");
}
