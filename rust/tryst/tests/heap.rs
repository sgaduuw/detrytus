//! The heap (docs/tryst.md section 30, src/library/heap.tst) on the bare
//! machine, and the start code it asks for memory. What the library does
//! not make `pub` no program names, so each program here holds the
//! library's own file, and looks into its lists.

mod common;

use common::*;

const HEAP: &str = include_str!("../src/library/heap.tst");

/// The free list, once settled, as `count * 1000 + size` of what is free
/// in all; and that it is in order, with no two blocks that touch.
const LOOK: &str = "
fn free_list() -> Word {
    heap_settle();
    let mut at = unsafe { HEAP_FREE };
    let mut t = 0;
    while at != 0 {
        t += 1000 + heap_block_size(at);
        let next = heap_next(at);
        assert(next == 0 || next > at + heap_block_size(at));
        at = next;
    }
    t
}
";

/// What a `main` with this body gives, the heap's file beside it.
fn heap(body: &str) -> i64 {
    let (code, out) = run_on(&format!("{HEAP}{LOOK}fn main() -> Word {{ {body} }}"), 3, STEPS);
    assert_eq!(out, "", "{body}");
    code
}

// --- the allocator ------------------------------------------------------------

#[test]
fn blocks_do_not_overlap() {
    // Up to 60 blocks live at once, each filled with its own number and
    // checked before it is freed or grown.
    let src = format!(
        "{HEAP}{LOOK}
        static mut SEED: Word = 20261223;
        fn random(n: Word) -> Word {{
            unsafe {{ SEED = (SEED * 1103 + 12345) % 1000003; SEED % n }}
        }}
        fn fill(at: Word, start: Word, size: Word, with: Tryte) {{
            for i in start..size {{ unsafe {{ *((at + i) as *mut Tryte) = with; }} }}
        }}
        fn check(at: Word, size: Word, with: Tryte) {{
            for i in 0..size {{ assert(unsafe {{ *((at + i) as *const Tryte) }} == with); }}
        }}
        fn main() -> Word {{
            let mut at = [0; 60];
            let mut size = [0; 60];
            let mut made = 0;
            for i in 0..10000 {{
                let k = random(60);
                let mark = (k + 1) as Tryte;
                let want = 1 + random(40);
                if at[k] == 0 {{
                    at[k] = heap_alloc(want);
                    size[k] = want;
                    fill(at[k], 0, want, mark);
                    made += 1;
                }} else {{
                    check(at[k], size[k], mark);
                    if random(4) == 0 {{
                        at[k] = heap_grow(at[k], size[k], want);
                        check(at[k], size[k].min(want), mark);
                        fill(at[k], size[k].min(want), want, mark);
                        size[k] = want;
                    }} else {{
                        heap_free(at[k], size[k]);
                        at[k] = 0;
                    }}
                }}
            }}
            assert(made > 4000);
            for k in 0..60 {{ if at[k] != 0 {{ heap_free(at[k], size[k]); }} }}
            // All of it free again, joined into one block.
            free_list() / 1000
        }}"
    );
    let (code, out) = run_on(&src, 3, 100_000_000);
    // One block, and less than 1,000 trytes over it.
    assert!((1..6).contains(&code), "{code}, {out}");
    assert_eq!(out, "");
}

#[test]
fn a_block_holds_values_of_words_and_of_trytes() {
    // The first word of a block is its address, a word's middle tryte;
    // the last tryte asked for is still inside it.
    let work = "
        let a = heap_alloc(6);
        let b = heap_alloc(6);
        assert_eq(a % 3, 0);
        assert_eq(b - a, 12);
        for i in 0..6 { unsafe { *((a + i) as *mut Tryte) = 5; } }
        unsafe { *(b as *mut Word) = 0; }
        assert_eq(unsafe { *((a + 5) as *const Tryte) }, 5);
        heap_free(a, 6); heap_free(b, 6);
        free_list()";
    assert_eq!(heap(work), 1024);
}

#[test]
fn the_heap_starts_past_what_is_in_memory() {
    // Wherever memory ends within a word, no block has its last tryte.
    for k in 0..3 {
        let work = format!(
            "let end = unsafe {{ tryst_brk(tryst_brk(0) / 3 * 3 + 3 + {k}) }};
             assert_eq(end % 3, {k});
             let first = heap_alloc(1) - 1;
             assert(first >= end && first < end + 3);
             1"
        );
        assert_eq!(heap(&work), 1, "{k}");
    }
}

#[test]
fn freed_neighbours_join() {
    let work = "
        let a = heap_alloc(10);
        let b = heap_alloc(10);
        let c = heap_alloc(10);
        heap_free(a, 10);
        assert_eq(free_list(), 1012);
        heap_free(c, 10);
        assert_eq(free_list(), 2024);
        heap_free(b, 10);
        assert_eq(free_list(), 1036);
        // All three are one block, which a larger one fits in.
        heap_alloc(30) - a";
    assert_eq!(heap(work), 0);
}

#[test]
fn scattered_frees_are_merged_in_order() {
    let work = "
        let mut at = [0; 12];
        for i in 0..12 { at[i] = heap_alloc(10); }
        // Every other one, in no order, and then the rest.
        let evens = [6, 0, 10, 4, 2, 8];
        for i in evens[..] { heap_free(at[i], 10); }
        assert_eq(free_list(), 6072);
        let odds = [5, 11, 1, 7, 3, 9];
        for i in odds[..] { heap_free(at[i], 10); }
        assert_eq(free_list(), 1144);
        heap_alloc(1) - at[0]";
    assert_eq!(heap(work), 0);
}

#[test]
fn the_first_block_that_fits_is_taken_and_its_tail_kept() {
    let work = "
        let a = heap_alloc(10);
        let k = heap_alloc(1);
        let b = heap_alloc(40);
        let l = heap_alloc(1);
        heap_free(b, 40); heap_free(a, 10);
        assert_eq(heap_alloc(20), b);
        assert_eq(heap_alloc(5), a);
        // 6 of a's 12 trytes are left, and 18 of b's 42.
        free_list()";
    assert_eq!(heap(work), 2024);
}

#[test]
fn growing_at_the_top_does_not_move() {
    let work = "
        let below = heap_alloc(10);
        let a = heap_alloc(10);
        unsafe { *(a as *mut Word) = 77; }
        let b = heap_grow(a, 10, 100);
        let c = heap_grow(b, 100, 1000);
        assert_eq(b, a);
        assert_eq(c, a);
        unsafe { *(a as *const Word) }";
    assert_eq!(heap(work), 77);
}

#[test]
fn growing_into_a_free_neighbour_does_not_move() {
    let work = "
        let a = heap_alloc(10);
        let b = heap_alloc(40);
        let c = heap_alloc(10);
        heap_free(b, 40);
        assert_eq(heap_grow(a, 10, 30), a);
        // a took 24 of b's 42 trytes.
        free_list()";
    assert_eq!(heap(work), 1018);
}

#[test]
fn growing_past_a_block_copies() {
    let work = "
        let a = heap_alloc(10);
        let wall = heap_alloc(10);
        for i in 0..10 { unsafe { *((a + i) as *mut Tryte) = (i + 1) as Tryte; } }
        unsafe { *(wall as *mut Word) = 9; }
        let b = heap_grow(a, 10, 50);
        assert(b > wall);
        for i in 0..10 { assert(unsafe { *((b + i) as *const Tryte) } as Word == i + 1); }
        assert_eq(unsafe { *(wall as *const Word) }, 9);
        // The old block is free.
        assert_eq(heap_alloc(10), a);
        1";
    assert_eq!(heap(work), 1);
}

#[test]
fn shrinking_gives_the_tail_back() {
    let work = "
        let a = heap_alloc(100);
        let wall = heap_alloc(1);
        assert_eq(heap_grow(a, 100, 10), a);
        assert_eq(free_list(), 1090);
        heap_alloc(80) - a";
    assert_eq!(heap(work), 12);
}

#[test]
fn out_of_memory_panics() {
    // Three pages, and what is left of the program's last one.
    for (body, panics) in [
        ("heap_alloc(50000);", false),
        ("heap_alloc(80000);", true),
        // What is free at the top is part of a larger block; what is free
        // below a block in use is not.
        ("let a = heap_alloc(40000); heap_free(a, 40000); heap_alloc(50000);", false),
        (
            "let a = heap_alloc(10000); heap_alloc(10); heap_free(a, 10000); heap_alloc(20000);",
            false,
        ),
        ("loop { heap_alloc(1000); }", true),
        // Past what an address reaches, and what a size worked out past
        // a Word may come to.
        ("heap_alloc(3812798742493);", true),
        ("heap_alloc(0 - 1);", true),
    ] {
        let src = format!("{HEAP}fn main() -> Word {{ {body} 0 }}");
        let (code, out) = run_on(&src, 3, STEPS);
        let want = if panics { (1, "panicked: out of memory\n") } else { (0, "") };
        assert_eq!((code, out.as_str()), want, "{body}");
    }
}

#[test]
fn what_cannot_be_had_is_0_when_tried() {
    // The block stays as it was, and the heap goes on.
    let work = "
        let a = heap_alloc(10);
        let wall = heap_alloc(10);
        unsafe { *(a as *mut Word) = 77; }
        assert_eq(heap_grow(a, 10, 80000), 0);
        assert_eq(heap_try_alloc(80000), 0);
        assert_eq(heap_alloc(10), wall + wall - a);
        unsafe { *(a as *const Word) }";
    assert_eq!(heap(work), 77);
}

#[test]
fn memory_is_taken_from_the_next_page_when_a_page_is_full() {
    // Every tryte of what there is can be had, and is there to store to.
    let src = format!(
        "{HEAP}fn main() -> Word {{
            let mut n = 0;
            for i in 0..580 {{
                let at = heap_alloc(90);
                for k in 0..90 {{ unsafe {{ *((at + k) as *mut Tryte) = 1; }} }}
                n += 1;
            }}
            n
        }}"
    );
    assert_eq!(run_on(&src, 3, STEPS), (580, String::new()));
}

// --- the library and the program ----------------------------------------------

#[test]
fn a_program_with_no_heap_has_no_heap_code() {
    let plain = compiled("fn main() -> Word { 7 }").assembly.to_lowercase();
    assert!(!plain.contains("heap") && !plain.contains("tryst_brk"), "{plain}");
    assert!(!plain.contains("tryst_write"), "{plain}");
}

#[test]
fn the_librarys_own_names_are_not_a_programs() {
    let e = refused("fn main() -> Word { heap_alloc(1) }");
    assert!(e.contains("`heap_alloc`"), "{e}");
    let mine = "fn heap_alloc(size: Word) -> Word { size + 1 }
                fn main() -> Word { heap_alloc(1) }";
    assert_eq!(exit(mine), 2);
}

// --- what the target supplies ---------------------------------------------------

#[test]
fn tryst_brk_gives_memory_to_the_end_of_ram() {
    let src = "
        extern fn tryst_brk(end: Word) -> Word;
        fn main() -> Word {
            unsafe {
                let start = tryst_brk(0);
                assert_eq(tryst_brk(0), start);
                assert_eq(tryst_brk(start + 10), start + 10);
                // Memory does not shrink.
                assert_eq(tryst_brk(start), start + 10);
                assert_eq(tryst_brk(0), start + 10);
                // RAM ends with the last tryte of its last page.
                let pages = *(-39363 as *const Word);
                let end = pages * 19683 + 9842;
                assert(tryst_brk(end + 1) < 0);
                assert_eq(tryst_brk(0), start + 10);
                assert_eq(tryst_brk(end), end);
                *((end - 1) as *mut Tryte) = 4;
                *((end - 1) as *const Tryte) as Word
            }
        }";
    assert_eq!(run_on(src, 2, STEPS), (4, String::new()));
}

#[test]
fn tryst_write_prints_text() {
    let src = "
        extern fn tryst_write(stream: Word, p: *const Tryte, n: Word);
        fn say(stream: Word, s: [Tryte]) {
            unsafe { tryst_write(stream, builtin::addr(s[0]), s.len()); }
        }
        fn main() -> Word { say(1, \"a é 語 \"); say(2, \"b\\n\"); 5 }";
    assert_eq!(run(src), (5, "a é 語 b\n".to_string()));
}

#[test]
fn a_target_symbol_is_only_declared() {
    for name in ["tryst_brk", "tryst_write"] {
        let e = refused(&format!("fn {name}() {{}}\nfn main() {{}}"));
        assert!(e.contains("is a symbol of the start code"), "{e}");
    }
    // The program's declaration is the one that is wrong.
    let src = "fn main() {}\nextern fn tryst_brk(end: Word);";
    let (line, message) = refused_at(src);
    assert_eq!(line, 2);
    assert!(message.contains("different signature"), "{message}");
}

#[test]
fn growing_over_free_memory_takes_all_there_is_and_no_more() {
    // The most `a` can grow to is the same however much of the memory
    // after it was given and freed before; and once that reaches the end
    // of RAM, growing into it asks for none past it.
    let most = |freed: i64| {
        let src = format!(
            "{HEAP}fn main() -> Word {{
                 let a = heap_alloc(20000);
                 let b = heap_alloc({freed});
                 heap_free(b, {freed});
                 let mut n = 90000;
                 while heap_grow(a, 20000, n) == 0 {{ n -= 6; }}
                 n
             }}"
        );
        let (n, out) = run_on(&src, 3, 50_000_000);
        assert_eq!(out, "");
        n
    };
    let n = most(15000);
    assert!(n > 50000 && n < 90000, "{n}");
    assert_eq!(most(25000), n);
    let src = format!(
        "{HEAP}fn main() -> Word {{
             let a = heap_alloc(10);
             let mut n = 90000;
             let mut b = 0;
             while b == 0 {{ n -= 6; b = heap_try_alloc(n); }}
             heap_free(b, n);
             if heap_grow(a, 10, 100) == a {{ 1 }} else {{ 0 }}
         }}"
    );
    assert_eq!(run_on(&src, 3, 50_000_000), (1, String::new()));
}
