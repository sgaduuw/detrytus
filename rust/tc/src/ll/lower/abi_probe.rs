//! Probes for #123 Task 1 (from the review): address uses the unit tests in
//! abi.rs do not name. Each must keep `@g` on limbs.
use super::*;

fn table(src: &str, roots: &[&str]) -> WordAbi {
    let mut m = Module::default();
    crate::ll::ir::parse(src, "t.ll", 0, &mut m).unwrap();
    let low = Lower::new(&m);
    let (funcs, globals, _) = low.reachable(roots);
    low.word_abi(roots, &funcs, &globals)
}

const G: &str = "define internal void @g(i64 %p) {\nstart:\n  ret void\n}\n";

fn with_body(body: &str, extra: &str) -> WordAbi {
    let src = format!(
        "declare void @use(ptr)\ndeclare void @llvm.memcpy.p0.p0.i32(ptr, ptr, i32, i1)\n{extra}\
         define void @main(ptr %q, i1 %c) {{\nstart:\n  call void @g(i64 5)\n{body}  ret void\n}}\n{G}"
    );
    table(&src, &["main"])
}

#[test]
fn probes_keep_limbs() {
    let cases: &[(&str, &str, &str)] = &[
        ("phi", "  br label %n\nn:\n  %x = phi ptr [ @g, %start ]\n", ""),
        ("insertvalue", "  %a = insertvalue { ptr, i32 } undef, ptr @g, 0\n", ""),
        ("freeze", "  %f = freeze ptr @g\n", ""),
        ("icmp of two", "  %e = icmp eq ptr @g, %q\n", ""),
        ("store atomic", "  store atomic ptr @g, ptr %q seq_cst, align 4\n", ""),
        ("cmpxchg new", "  %x = cmpxchg ptr %q, ptr null, ptr @g seq_cst seq_cst, align 4\n", ""),
        ("atomicrmw xchg", "  %x = atomicrmw xchg ptr %q, ptr @g seq_cst, align 4\n", ""),
        (
            "intrinsic arg",
            "  call void @llvm.memcpy.p0.p0.i32(ptr %q, ptr @g, i32 4, i1 false)\n",
            "",
        ),
        ("switch", "  switch i32 ptrtoint (ptr @g to i32), label %n [ i32 0, label %n ]\nn:\n", ""),
        ("gep base", "  %x = getelementptr i8, ptr @g, i32 1\n", ""),
        (
            "nested initialiser",
            "  %x = load ptr, ptr @s, align 4\n",
            "@s = internal global { i32, ptr } { i32 1, ptr @g }\n",
        ),
        (
            "initialiser of a global another initialiser names",
            "  %x = load ptr, ptr @t2, align 4\n",
            "@t2 = internal constant ptr @s2\n@s2 = internal constant ptr @g\n",
        ),
        (
            "constexpr in initialiser",
            "  %x = load i32, ptr @s3, align 4\n",
            "@s3 = internal constant i32 ptrtoint (ptr getelementptr (i8, ptr @g, i32 2) to i32)\n",
        ),
    ];
    for (what, body, extra) in cases {
        let t = with_body(body, extra);
        assert_eq!(t.param("g", 0), State::Limbs, "{what}");
        assert!(t.kept("g").is_some(), "{what}");
    }
}

#[test]
fn ret_of_a_function_address_keeps_limbs() {
    let src = format!(
        "define void @main() {{\nstart:\n  call void @g(i64 5)\n  %p = call ptr @get()\n  ret void\n}}\n\
         define internal ptr @get() {{\nstart:\n  ret ptr @g\n}}\n{G}"
    );
    assert_eq!(table(&src, &["main"]).param("g", 0), State::Limbs);
}

#[test]
fn a_table_exported_through_a_root_alias_keeps_limbs() {
    let src = format!(
        "@tbl = internal constant [1 x ptr] [ptr @g]\n@exp = alias ptr, ptr @tbl\n\
         define void @main() {{\nstart:\n  call void @g(i64 5)\n  ret void\n}}\n{G}"
    );
    assert_eq!(table(&src, &["main", "exp"]).param("g", 0), State::Limbs);
}

#[test]
fn tail_and_fastcc_calls_still_count_as_direct() {
    let src = format!(
        "define void @main() {{\nstart:\n  tail call fastcc void @g(i64 5)\n  musttail call void @g(i64 6)\n  ret void\n}}\n{G}"
    );
    assert_eq!(table(&src, &["main"]).param("g", 0), State::Unsigned);
}
