//! The heap (docs/tryst.md section 30, src/library/heap.tst) on the bare
//! machine, and the start code it asks for memory. What the library does
//! not make `pub` no program names, so each program here holds the
//! library's own file, and looks into its lists.

mod common;

use common::*;

const HEAP: &str = include_str!("../src/library/heap.tst");

/// The free list, once every free block is in it, as `count * 1000 + size` of what is free
/// in all; and that it is in order, with no two blocks that touch.
const LOOK: &str = "
fn free_list() -> Word {
    heap_join();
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
            assert_eq(free_list(), 1000 + unsafe {{ HEAP_TOP - HEAP_FREE }});
            unsafe {{ HEAP_TOP - HEAP_FREE }}
        }}"
    );
    let (code, out) = run_on(&src, 3, 100_000_000);
    // Three pieces: no size has more blocks than were in use at once, but
    // for those that shrinking makes of larger ones.
    assert_eq!(code, 3 * 4374, "{out}");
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
        // They are one with the rest of the piece they were cut from.
        free_list()";
    assert_eq!(heap(work), 1000 + 4374);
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
        let a = heap_alloc(500);
        let b = heap_alloc(500);
        let c = heap_alloc(500);
        heap_free(a, 500);
        assert_eq(free_list(), 1504);
        heap_free(c, 500);
        assert_eq(free_list(), 3008);
        heap_free(b, 500);
        assert_eq(free_list(), 2512);
        // All three are one block, which a larger one fits in.
        heap_alloc(1500) - a";
    assert_eq!(heap(work), 0);
}

#[test]
fn scattered_frees_are_merged_in_order() {
    let work = "
        let mut at = [0; 12];
        for i in 0..12 { at[i] = heap_alloc(500); }
        // Every other one, in no order, and then the rest.
        let evens = [6, 0, 10, 4, 2, 8];
        for i in evens[..] { heap_free(at[i], 500); }
        assert_eq(free_list(), 9024);
        let odds = [5, 11, 1, 7, 3, 9];
        for i in odds[..] { heap_free(at[i], 500); }
        assert_eq(free_list(), 7048);
        heap_alloc(1) - at[0]";
    assert_eq!(heap(work), 0);
}

#[test]
fn the_first_block_that_fits_is_taken_and_its_tail_kept() {
    let work = "
        let a = heap_alloc(500);
        let k = heap_alloc(500);
        let b = heap_alloc(1500);
        let l = heap_alloc(500);
        heap_free(b, 1500); heap_free(a, 500);
        assert_eq(heap_alloc(1000), b);
        assert_eq(heap_alloc(490), a);
        // 12 of a's 504 trytes are left, and 504 of b's 1506.
        free_list()";
    assert_eq!(heap(work), 2516);
}

#[test]
fn growing_at_the_top_does_not_move() {
    let work = "
        let below = heap_alloc(500);
        let a = heap_alloc(500);
        unsafe { *(a as *mut Word) = 77; }
        let b = heap_grow(a, 500, 5000);
        let c = heap_grow(b, 5000, 20000);
        assert_eq(b, a);
        assert_eq(c, a);
        unsafe { *(a as *const Word) }";
    assert_eq!(heap(work), 77);
}

#[test]
fn growing_into_a_free_neighbour_does_not_move() {
    let work = "
        let a = heap_alloc(500);
        let b = heap_alloc(1500);
        let c = heap_alloc(500);
        heap_free(b, 1500);
        assert_eq(heap_grow(a, 500, 1000), a);
        // a took 498 of b's 1506 trytes.
        free_list()";
    assert_eq!(heap(work), 2008);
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
        let a = heap_alloc(2000);
        let wall = heap_alloc(500);
        assert_eq(heap_grow(a, 2000, 500), a);
        assert_eq(free_list(), 2500);
        heap_alloc(1400) - a";
    assert_eq!(heap(work), 504);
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

// --- the lists of small blocks --------------------------------------------------

/// `ram_left(at)`: the size a block at `at` has if it takes all of memory
/// from there on.
const RAM: &str = "
fn ram_left(at: Word) -> Word {
    let end = unsafe { *(-39363 as *const Word) } * 19683 + 9842;
    (end - (at - 1)) / 6 * 6
}
";

#[test]
fn a_small_block_is_found_at_once() {
    // The steps to cut a block from the piece, and to take one given
    // back, however many blocks of other sizes are free.
    let steps = |free: i64| {
        let src = format!(
            "{HEAP}
            const CYCLE: Word = -8748;
            static mut AT: [Word; {free}] = [0; {free}];
            fn timed() -> Word {{
                unsafe {{
                    let before = builtin::csrr(CYCLE);
                    heap_alloc(100);
                    builtin::csrr(CYCLE) - before
                }}
            }}
            fn main() -> Word {{
                // Each has one in use after it, so that no two are joined.
                for i in 0..{free} {{ unsafe {{ AT[i] = heap_alloc(1 + i % 3 * 6); }} heap_alloc(1); }}
                for i in 0..{free} {{ heap_free(unsafe {{ AT[i] }}, 1 + i % 3 * 6); }}
                let a = heap_alloc(100);
                assert(unsafe {{ HEAP_LEFT }} >= 102);
                let cut = timed();
                heap_free(a, 100);
                cut * 10000 + timed()
            }}"
        );
        let (code, out) = run_on(&src, 20, 50_000_000);
        assert_eq!(out, "");
        assert!(code > 10_000 && code % 10_000 > 0, "{code}");
        code
    };
    assert_eq!(steps(100), steps(10_000));
}

#[test]
fn a_freed_small_block_is_the_next_of_its_size() {
    let work = "
        let a = heap_alloc(10);
        let b = heap_alloc(10);
        heap_free(a, 10);
        heap_free(b, 10);
        // Neither a smaller block nor a larger one is taken from them.
        let c = heap_alloc(5);
        let d = heap_alloc(20);
        assert(c > b && d > b);
        assert_eq(heap_alloc(11), b);
        assert_eq(heap_alloc(6), a);
        assert(heap_alloc(10) > d);
        1";
    assert_eq!(heap(work), 1);
}

#[test]
fn the_rest_of_a_piece_is_kept() {
    // 4374 is 8 blocks of 486 and 486 more: with one of 12 first, 474 are
    // left when the next does not fit, and are the next of that size.
    let work = "
        let first = heap_alloc(10);
        for i in 0..8 { heap_alloc(485); }
        assert_eq(unsafe { HEAP_LEFT }, 474);
        assert_eq(heap_alloc(485), first + 4374);
        assert_eq(heap_alloc(473), first + 4374 - 474);
        1";
    assert_eq!(heap(work), 1);
}

#[test]
fn small_blocks_are_joined_when_memory_runs_out() {
    // All of memory in blocks of 162 trytes, 27 to a piece, each with the
    // address of the one before, and no room for another.
    let src = |free: &str| {
        format!(
            "{HEAP}{LOOK}{RAM}
            fn main() -> Word {{
                let first = heap_alloc(160);
                let all = ram_left(first);
                unsafe {{ *(first as *mut Word) = 0; }}
                let mut last = first;
                let mut n = 1;
                loop {{
                    let at = heap_try_alloc(160);
                    if at == 0 {{ break; }}
                    unsafe {{ *(at as *mut Word) = last; }}
                    last = at;
                    n += 1;
                }}
                assert(all > 50000 && all - n * 162 < 162);
                {free}
            }}"
        )
    };
    let all = src("while last != 0 {
            let before = unsafe { *(last as *const Word) };
            heap_free(last, 160);
            last = before;
        }
        assert_eq(heap_try_alloc(all), 0);
        assert_eq(heap_try_alloc(all - 1), first);
        1");
    assert_eq!(run_on(&all, 3, STEPS), (1, String::new()));
    // With every other one in use there is still nothing larger, asking
    // does no harm, and what is free is all found again.
    let half = src("let mut free = 0;
        while last != 0 {
            let before = unsafe { *(last as *const Word) };
            if (last - first) / 162 % 2 == 1 { heap_free(last, 160); free += 1; }
            last = before;
        }
        assert(free > 150);
        assert_eq(heap_try_alloc(330), 0);
        for i in 0..free { assert(heap_try_alloc(160) != 0); }
        assert_eq(heap_try_alloc(160), 0);
        1");
    assert_eq!(run_on(&half, 3, 50_000_000), (1, String::new()));
}

#[test]
fn a_small_block_fits_where_a_piece_does_not() {
    let src = format!(
        "{HEAP}{RAM}fn main() -> Word {{
            let top = unsafe {{ tryst_brk(0) + 3 }} / 3 * 3;
            let all = ram_left(top);
            // 600 trytes are left: five blocks of 102 fit, and 90 more.
            let big = heap_alloc(all - 601);
            assert_eq(big, top);
            for i in 0..5 {{ assert_eq(heap_try_alloc(100), big + all - 600 + i * 102); }}
            assert_eq(heap_try_alloc(100), 0);
            assert_eq(heap_try_alloc(89), big + all - 90);
            assert_eq(heap_try_alloc(1), 0);
            1
        }}"
    );
    assert_eq!(run_on(&src, 3, STEPS), (1, String::new()));
}

#[test]
fn a_block_grows_into_small_blocks_when_memory_runs_out() {
    // A block grown to all of memory, where it is, over small blocks that
    // were freed and the rest of their piece; asked once. The block is a
    // small one, and a large one.
    for size in [10, 20000] {
        let src = format!(
            "{HEAP}{RAM}fn main() -> Word {{
                let a = heap_alloc({size});
                for i in 0..{size} {{ unsafe {{ *((a + i) as *mut Tryte) = (i + 1) as Tryte; }} }}
                let mut at = [0; 40];
                for i in 0..40 {{ at[i] = heap_alloc(300); assert(at[i] > a); }}
                for i in 0..40 {{ heap_free(at[i], 300); }}
                let all = ram_left(a);
                assert_eq(heap_grow(a, {size}, all), 0);
                // The first try joined them.
                for i in 0..40 {{ at[i] = heap_alloc(300); assert(at[i] > a); }}
                for i in 0..40 {{ heap_free(at[i], 300); }}
                assert(unsafe {{ HEAP_LISTS[51] }} != 0);
                assert_eq(heap_grow(a, {size}, all - 1), a);
                for i in 0..{size} {{ assert(unsafe {{ *((a + i) as *const Tryte) }} == (i + 1) as Tryte); }}
                1
            }}"
        );
        assert_eq!(run_on(&src, 3, STEPS), (1, String::new()), "{size}");
    }
}

#[test]
fn a_block_grows_over_the_limit_and_back() {
    let src = format!(
        "{HEAP}{LOOK}
        fn grown(at: Word, old: Word, new: Word) -> Word {{
            let to = heap_grow(at, old, new);
            for i in 0..old.min(new) {{
                assert(unsafe {{ *((to + i) as *const Tryte) }} == (i + 1) as Tryte);
            }}
            for i in old..new {{ unsafe {{ *((to + i) as *mut Tryte) = (i + 1) as Tryte; }} }}
            to
        }}
        fn main() -> Word {{
            // 485 trytes are the most a small block holds.
            assert(heap_list(heap_size(485)) > 0 && heap_list(heap_size(486)) == 0);
            let first = grown(heap_alloc(1), 0, 1);
            let small = grown(first, 1, 485);
            let large = grown(small, 485, 486);
            assert(small != first && large != small);
            // Both that it left are the next of their sizes.
            assert_eq(heap_alloc(485), small);
            assert_eq(heap_alloc(1), first);
            heap_free(small, 485);
            heap_free(first, 1);
            let wall = heap_alloc(1000);
            let at = grown(large, 486, 2000);
            // Shrunk to a large block, to a small one and to a smaller
            // one, the tail each time large, of one unit, and small.
            assert_eq(grown(at, 2000, 486), at);
            assert_eq(heap_alloc(1507), at + 492);
            assert_eq(grown(at, 486, 485), at);
            assert_eq(heap_alloc(1), at + 486);
            assert_eq(grown(at, 485, 10), at);
            assert_eq(heap_alloc(473), at + 12);
            heap_free(at + 12, 473);
            heap_free(at + 486, 1);
            heap_free(at + 492, 1507);
            heap_free(at, 10);
            heap_free(wall, 1000);
            // All of it is one block again.
            assert_eq(free_list(), 1000 + unsafe {{ HEAP_TOP - HEAP_FREE }});
            1
        }}"
    );
    assert_eq!(run_on(&src, 3, STEPS), (1, String::new()));
}

#[test]
fn blocks_on_both_sides_of_the_limit_keep_their_contents() {
    // Up to 24 blocks, taken, grown, shrunk and freed at random in memory
    // that they fill now and then: a block that stays leaves them room for
    // two pieces. After every step each has its own contents, and the one
    // that changed is apart from all the others.
    let run = |seed: i64| {
        let src = format!(
            "{HEAP}{LOOK}{RAM}
            const BLOCKS: Word = 24;
            static mut SEED: Word = {seed};
            static mut AT: [Word; BLOCKS] = [0; BLOCKS];
            static mut SIZE: [Word; BLOCKS] = [0; BLOCKS];
            fn random(n: Word) -> Word {{
                unsafe {{ SEED = (SEED * 1103 + 12345) % 1000003; SEED / 7 % n }}
            }}
            // A third near the limit, a third well under it, a third over.
            fn some_size() -> Word {{
                match random(3) {{ 0 => 470 + random(30), 1 => 1 + random(100), _ => 1 + random(1500) }}
            }}
            // Its words from `start` on, and its last tryte.
            fn fill(k: Word, start: Word) {{
                unsafe {{
                    let size = SIZE[k];
                    for i in start / 3..size / 3 {{ *((AT[k] + i * 3) as *mut Word) = k * 10000 + i; }}
                    *((AT[k] + size - 1) as *mut Tryte) = (k + 1) as Tryte;
                }}
            }}
            fn check(k: Word, size: Word) {{
                let at = unsafe {{ AT[k] }};
                for i in 0..size / 3 {{
                    assert(unsafe {{ *((at + i * 3) as *const Word) }} == k * 10000 + i);
                }}
            }}
            fn check_all(changed: Word) {{
                unsafe {{
                    let at = AT[changed];
                    let end = at + heap_size(SIZE[changed]);
                    for k in 0..BLOCKS {{
                        if AT[k] == 0 {{ continue; }}
                        check(k, SIZE[k]);
                        assert(*((AT[k] + SIZE[k] - 1) as *const Tryte) == (k + 1) as Tryte);
                        assert(at == 0 || k == changed || end <= AT[k]
                            || AT[k] + heap_size(SIZE[k]) <= at);
                    }}
                }}
            }}
            fn joined() -> bool {{
                unsafe {{
                    for list in HEAP_LISTS[..] {{ if list != 0 {{ return false; }} }}
                    HEAP_LEFT == 0
                }}
            }}
            // Whether `size` trytes are free in one block, or at `at` if that
            // is not 0.
            fn is_free(size: Word, at: Word) -> bool {{
                heap_settle();
                let mut b = unsafe {{ HEAP_FREE }};
                while b != 0 {{
                    if heap_block_size(b) >= size && (at == 0 || at == b) {{ return true; }}
                    b = heap_next(b);
                }}
                false
            }}
            fn main() -> Word {{
                let rest = heap_alloc(1000);
                assert_eq(heap_grow(rest, 1000, ram_left(rest) - 2 * HEAP_PIECE - 1), rest);
                let mut refused = 0;
                let mut rescued = 0;
                let mut stayed = 0;
                let mut moved = 0;
                let mut shrunk = 0;
                for step in 0..300 {{
                    let k = random(BLOCKS);
                    let want = some_size();
                    let was_joined = joined();
                    let refusals = refused;
                    unsafe {{
                        let size = SIZE[k];
                        if AT[k] == 0 {{
                            AT[k] = heap_try_alloc(want);
                            if AT[k] == 0 {{
                                refused += 1;
                                assert(joined() && !is_free(heap_size(want), 0));
                            }} else {{
                                SIZE[k] = want;
                                fill(k, 0);
                            }}
                        }} else if random(5) < 3 {{
                            let to = heap_grow(AT[k], size, want);
                            if to == 0 {{
                                refused += 1;
                                let had = heap_size(size);
                                assert(joined() && !is_free(heap_size(want), 0));
                                assert(!is_free(heap_size(want) - had, AT[k] + had));
                            }} else {{
                                if want < size {{ shrunk += 1; assert(to == AT[k]); }}
                                else if to == AT[k] {{ stayed += 1; }}
                                else {{ moved += 1; }}
                                AT[k] = to;
                                SIZE[k] = want;
                                check(k, size.min(want));
                                fill(k, size.min(want));
                            }}
                        }} else {{
                            heap_free(AT[k], size);
                            AT[k] = 0;
                        }}
                    }}
                    if joined() && !was_joined && refused == refusals {{ rescued += 1; }}
                    check_all(k);
                }}
                for k in 0..BLOCKS {{
                    unsafe {{ if AT[k] != 0 {{ heap_free(AT[k], SIZE[k]); }} }}
                }}
                heap_free(rest, ram_left(rest) - 2 * HEAP_PIECE - 1);
                // Nothing is lost: all of it is one block again.
                assert_eq(free_list(), 1000 + unsafe {{ HEAP_TOP - HEAP_FREE }});
                println(\"{{}} {{}} {{}} {{}} {{}}\", refused, rescued, stayed, moved, shrunk);
                0
            }}"
        );
        let (code, out) = run_on(&src, 1, 50_000_000);
        assert_eq!(code, 0, "{seed}: {out}");
        // Each kind of step was taken, and memory ran out both where
        // joining the small blocks made room and where nothing could.
        let counts: Vec<i64> = out.split_whitespace().map(|n| n.parse().unwrap()).collect();
        assert!(counts.len() == 5 && counts.iter().all(|&n| n >= 3), "{seed}: {out}");
    };
    for seed in [1, 20261231, 777] {
        run(seed);
    }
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
             let a = heap_alloc(1000);
             let mut n = 90000;
             let mut b = 0;
             while b == 0 {{ n -= 6; b = heap_try_alloc(n); }}
             heap_free(b, n);
             if heap_grow(a, 1000, 2000) == a {{ 1 }} else {{ 0 }}
         }}"
    );
    assert_eq!(run_on(&src, 3, 50_000_000), (1, String::new()));
}
