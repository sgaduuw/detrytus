//! Which calls the compiler makes as tail calls, a jump to the callee
//! that then returns to the caller's caller: a call the return follows
//! with nothing between, in a function that holds nothing in memory.
//! Not a call followed by work, by a conversion of its result, with
//! arguments on the stack, or in a function with frame slots.

mod common;
use common::*;

/// The code of the function `sym` in `assembly`: its label to the blank
/// line that ends it.
fn code_of<'a>(assembly: &'a str, sym: &str) -> Vec<&'a str> {
    let label = format!("{sym}:");
    let mut lines = assembly.lines().skip_while(|l| *l != label);
    assert!(lines.next().is_some(), "no {label} in\n{assembly}");
    lines.take_while(|l| !l.is_empty()).collect()
}

/// `code` as its instructions, each one's words.
fn words<'a>(code: &[&'a str]) -> Vec<Vec<&'a str>> {
    code.iter()
        .map(|l| l.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()))
        .map(Iterator::collect)
        .collect()
}

/// Whether `code` has the instruction `op` with `arg` as its first operand.
fn has(code: &[&str], op: &str, arg: &str) -> bool {
    words(code).iter().any(|w| w.len() > 1 && w[0] == op && w[1] == arg)
}

/// Hand-written callees: `kptake` stores its argument where `KEPT` is,
/// `kpget` gives its argument plus 5.
const CALLEES: &str = "
kptake:
        la    t0, KEPT
        sw    a0, 0(t0)
        ret
kpget:
        addi  a0, a0, 5
        ret
        .align 3
KEPT:   .word 0
";

const DECLS: &str = "
    extern fn kptake(at: Word);
    extern fn kpget(at: Word) -> Word;
    extern fn seven(a: Word, b: Word, c: Word, d: Word, e: Word, f: Word, g: Word) -> Word;
    extern static KEPT: Word;
    struct Lock { at: Word }
";

/// A method whose whole body is a call, as trylobite's kernel wraps its
/// lock routines: its argument moved into place, then a jump, with no
/// frame, no `call` and no `ret`. With a result or without.
#[test]
fn a_body_that_is_one_call_is_a_jump() {
    let src = format!(
        "{DECLS}
        impl Lock {{
            fn lock(self) {{ unsafe {{ kptake(self.at) }} }}
            fn get(self) -> Word {{ unsafe {{ kpget(self.at) }} }}
        }}
        fn main() -> Word {{ 0 }}"
    );
    let assembly = compiled(&src).assembly;
    for (sym, callee) in [("Lock.lock", "kptake"), ("Lock.get", "kpget")] {
        let code = code_of(&assembly, sym);
        assert_eq!(
            words(&code),
            [vec!["lw", "a0", "0(a0)"], vec!["j", callee]],
            "{sym}:\n{}",
            code.join("\n")
        );
    }
}

/// A call that is not the last thing on its path stays a call: one
/// followed by more work, one whose result is converted, one with
/// arguments on the stack (freed after it returns), one in a function
/// with a frame slot, which the callee may be reading through a pointer.
#[test]
fn a_call_with_anything_after_it_stays_a_call() {
    let src = format!(
        "{DECLS}
        fn more(x: Word) -> Word {{ let r = unsafe {{ kpget(x) }}; r + 1 }}
        fn took(x: Word) -> bool {{ unsafe {{ kpget(x) != 0 }} }}
        fn stacked(x: Word) -> Word {{ unsafe {{ seven(x, x, x, x, x, x, x) }} }}
        fn framed(x: Word) -> Word {{
            let mut a = [x, x, x];
            unsafe {{ weigh(inout a) }}
        }}
        extern fn weigh(inout a: [Word; 3]) -> Word;
        fn main() -> Word {{ 0 }}"
    );
    let assembly = compiled(&src).assembly;
    for (sym, callee) in
        [("more", "kpget"), ("took", "kpget"), ("stacked", "seven"), ("framed", "weigh")]
    {
        let code = code_of(&assembly, sym);
        let listing = code.join("\n");
        assert!(has(&code, "call", callee), "{sym}:\n{listing}");
        assert!(!has(&code, "j", callee), "{sym}:\n{listing}");
        assert!(code.iter().any(|l| l.trim() == "ret"), "{sym}:\n{listing}");
    }
    // The preconditions: the stack arguments are freed after the call,
    // and the frame slot is reached through the frame pointer.
    let stacked = code_of(&assembly, "stacked");
    let call = stacked.iter().position(|l| l.contains("call  seven")).unwrap();
    assert!(has(&stacked[call..], "addi", "sp"), "{}", stacked.join("\n"));
    assert!(has(&code_of(&assembly, "framed"), "addi", "s0"), "{assembly}");
}

/// A call in tail position on one path of several is a jump there, the
/// other path's frame left alone; and a function that also makes a call
/// that returns gives its `ra` back before the jump, with nothing left
/// after the jump that went to the return.
#[test]
fn a_tail_call_among_other_paths_and_calls() {
    let src = format!(
        "{DECLS}
        fn pick(c: Word, x: Word) -> Word {{
            if c > 0 {{ unsafe {{ kpget(x) }} }} else {{ unsafe {{ kpget(c) }} }}
        }}
        fn chain(x: Word) -> Word {{ let a = unsafe {{ kpget(x) }}; unsafe {{ kpget(a * 2) }} }}
        fn sel(c: Word, x: Word) -> Word {{
            let a = unsafe {{ kpget(x) }};
            if c > 0 {{ unsafe {{ kpget(a) }} }} else {{ a + c }}
        }}
        fn main() -> Word {{ 0 }}"
    );
    let assembly = compiled(&src).assembly;
    let sel = code_of(&assembly, "sel");
    let w = words(&sel);
    let jump = w.iter().position(|l| l[..] == ["j", "kpget"]).expect("a tail call");
    assert!(w.get(jump + 1).is_none_or(|l| l[0].ends_with(':')), "{}", sel.join("\n"));
    let pick = code_of(&assembly, "pick");
    let jumps = words(&pick).iter().filter(|w| w[..] == ["j", "kpget"]).count();
    assert_eq!(jumps, 2, "{}", pick.join("\n"));
    assert!(!has(&pick, "call", "kpget") && !has(&pick, "sw", "ra"), "{}", pick.join("\n"));
    let chain = code_of(&assembly, "chain");
    let w = words(&chain);
    let at = |i: &[&str]| w.iter().position(|l| l[..] == *i);
    let (call, back, jump) =
        (at(&["call", "kpget"]), at(&["lw", "ra", "0(sp)"]), at(&["j", "kpget"]));
    assert!(call < back && back < jump && call.is_some(), "{}", chain.join("\n"));
    assert!(!chain.iter().any(|l| l.trim() == "ret"), "{}", chain.join("\n"));
}

/// With no frame left, the arm that is a value returns where it is,
/// rather than jumping to a `ret` at the end: the tail calls are the
/// only calls, so nothing else needed one.
#[test]
fn a_frameless_arm_returns_in_place() {
    let src = format!(
        "{DECLS}
        fn even(n: Word) -> bool {{ if n == 0 {{ true }} else {{ odd(n - 1) }} }}
        fn odd(n: Word) -> bool {{ if n == 0 {{ false }} else {{ even(n - 1) }} }}
        fn down(n: Word) -> Word {{ if n == 0 {{ 7 }} else {{ down(n - 1) }} }}
        fn maybe(c: Word) -> Word {{ if c > 0 {{ return 3; }} unsafe {{ kpget(c) }} }}
        fn main() -> Word {{ 0 }}"
    );
    let assembly = compiled(&src).assembly;
    for (sym, callee) in [("even", "odd"), ("odd", "even"), ("down", "down"), ("maybe", "kpget")] {
        let code = code_of(&assembly, sym);
        let w = words(&code);
        let listing = code.join("\n");
        // One return, in the arm, and the body ends in the tail call.
        assert_eq!(w.iter().filter(|l| l[..] == ["ret"]).count(), 1, "{sym}:\n{listing}");
        assert_eq!(w.last().map(|l| &l[..]), Some(&["j", callee][..]), "{sym}:\n{listing}");
        let jumps = w.iter().filter(|l| l[0] == "j" && l[1] != callee).count();
        assert_eq!(jumps, 0, "{sym}:\n{listing}");
    }
}

/// Run, each gives what its callee gives, to the right caller: a
/// method's jump, a jump after a call that returned (whose `ra` the
/// jump must have given back), both paths of a choice, and a function
/// that calls itself in tail position deeper than its stack would hold
/// frames for: 2,000,000 frames of `ra` alone are 6,000,000 trytes, and
/// the bare machine's stack is 243 pages, 4,782,969 trytes
/// (docs/tryst.md section 9).
#[test]
fn tail_calls_return_to_the_callers_caller() {
    let src = format!(
        "{DECLS}
        impl Lock {{
            fn lock(self) {{ unsafe {{ kptake(self.at) }} }}
            fn get(self) -> Word {{ unsafe {{ kpget(self.at) }} }}
        }}
        fn pick(c: Word, x: Word) -> Word {{
            if c > 0 {{ unsafe {{ kpget(x) }} }} else {{ unsafe {{ kpget(c) }} }}
        }}
        fn chain(x: Word) -> Word {{ let a = unsafe {{ kpget(x) }}; unsafe {{ kpget(a * 2) }} }}
        fn down(n: Word) -> Word {{ if n == 0 {{ 7 }} else {{ down(n - 1) }} }}
        fn main() -> Word {{
            let l = Lock {{ at: 37 }};
            l.lock();
            let kept = unsafe {{ KEPT }};
            let mut sum = 0;
            sum = sum * 100 + l.get();
            sum = sum * 100 + pick(1, 3);
            sum = sum * 100 + pick(-4, 3);
            sum = sum * 100 + chain(2);
            assert_eq(sum, 42080119);
            assert_eq(kept, 37);
            down(2000000)
        }}"
    );
    let assembly = compiled(&src).assembly;
    // The precondition: `down` jumps to itself rather than calling.
    let down = code_of(&assembly, "down");
    assert!(has(&down, "j", "down") && !has(&down, "call", "down"), "{}", down.join("\n"));
    let (mut machine, _) = load_with(&src, CALLEES);
    match machine.run(10_000_000) {
        detrytus_core::Outcome::Exit { code, .. } => assert_eq!(code, 7),
        other => panic!("{other:?}"),
    }
}

/// Run, a function with a frame whose other arm is a value still gives
/// its `ra` back on that arm: only a function with no frame returns in
/// place, where a jump to the return was.
#[test]
fn a_framed_value_arm_restores_before_it_returns() {
    let src = format!(
        "{DECLS}
        fn sel(c: Word, x: Word) -> Word {{
            let a = unsafe {{ kpget(x) }};
            if c <= 0 {{ a + c }} else {{ unsafe {{ kpget(a) }} }}
        }}
        fn main() -> Word {{ sel(1, 3) * 100 + sel(-1, 3) }}"
    );
    let assembly = compiled(&src).assembly;
    // The preconditions: `sel` keeps a frame, has a tail call, and its
    // value arm reaches the return by a jump, the line an in-place
    // `ret` would replace.
    let sel = code_of(&assembly, "sel");
    let to_ret = words(&sel).iter().any(|w| w.len() > 1 && w[0] == "j" && w[1].starts_with("sel$"));
    assert!(has(&sel, "sw", "ra") && has(&sel, "j", "kpget") && to_ret, "{}", sel.join("\n"));
    let (mut machine, _) = load_with(&src, CALLEES);
    match machine.run(1_000_000) {
        detrytus_core::Outcome::Exit { code, .. } => assert_eq!(code, 1307),
        other => panic!("{other:?}"),
    }
}
