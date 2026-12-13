//! Loading modules from files and resolving names (docs/tryst.md
//! sections 2 and 6). Each test writes a small project to a temp dir.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use detrytus_tryst::resolve::{Def, ItemId, LocalId, Prim, Program};
use detrytus_tryst::syntax::*;
use detrytus_tryst::{Error, load};

static COUNT: AtomicUsize = AtomicUsize::new(0);

/// Writes `files` (name, text) into a fresh directory and returns the
/// path of the first, the root module.
fn project(files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "detrytus-tryst-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    for (name, text) in files {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir.join(files[0].0)
}

fn loaded(files: &[(&str, &str)]) -> Program {
    load(&project(files)).unwrap_or_else(|e| panic!("refused: {e}"))
}

fn refused(files: &[(&str, &str)]) -> Error {
    load(&project(files)).expect_err("should be refused")
}

fn one(src: &str) -> Program {
    loaded(&[("main.tst", src)])
}

fn one_refused(src: &str) -> Error {
    refused(&[("main.tst", src)])
}

/// The item whose path is `path` (joined by `.`).
fn item<'a>(p: &'a Program, path: &str) -> (ItemId, &'a Item) {
    let at = p
        .items
        .iter()
        .position(|(q, _)| q.join(".") == path)
        .unwrap_or_else(|| panic!("no item {path}"));
    (ItemId(at), &p.items[at].1)
}

fn func<'a>(p: &'a Program, path: &str) -> &'a FnDef {
    match item(p, path).1 {
        Item::Fn(f) => f,
        other => panic!("{path} is not a fn: {other:?}"),
    }
}

fn tail(f: &FnDef) -> &Expr {
    f.body.tail.as_ref().expect("a tail expression")
}

#[test]
fn mod_loads_sibling_file() {
    let p = loaded(&[
        ("main.tst", "mod num; fn main() -> Word { num::add(1, 2) }"),
        ("num.tst", "pub fn add(a: Word, b: Word) -> Word { a + b }"),
    ]);
    let (add, _) = item(&p, "num.add");
    let call = tail(func(&p, "main"));
    let ExprKind::Call { callee, .. } = &call.kind else { panic!() };
    assert_eq!(p.uses[&callee.id], Def::Fn(add));
    // The item remembers the file it came from.
    assert!(p.meta[add.0].file.ends_with("num.tst"), "{}", p.meta[add.0].file);
    assert_eq!(p.meta[add.0].module, vec!["num".to_string()]);
}

#[test]
fn a_nested_module_file_sits_next_to_the_file_that_names_it() {
    let p = loaded(&[
        ("main.tst", "mod a; fn main() -> Word { a::go() }"),
        ("a.tst", "mod b; pub fn go() -> Word { b::leaf() }"),
        ("b.tst", "pub fn leaf() -> Word { 7 }"),
    ]);
    item(&p, "a.b.leaf");
}

#[test]
fn missing_mod_file() {
    let e = refused(&[("main.tst", "fn main() {}\nmod num;")]);
    assert_eq!(e.line, 2);
    assert!(e.file.ends_with("main.tst"), "{e}");
    assert!(e.message.contains("num.tst"), "{e}");
}

#[test]
fn a_file_is_loaded_once() {
    let e = refused(&[
        ("main.tst", "mod a; mod b;"),
        ("a.tst", "mod shared;"),
        ("b.tst", "mod shared;"),
        ("shared.tst", "pub fn f() {}"),
    ]);
    assert!(e.message.contains("shared.tst") && e.message.contains("already"), "{e}");
}

#[test]
fn private_item_refused() {
    let e = refused(&[
        ("main.tst", "mod num; fn main() { num::hidden(); }"),
        ("num.tst", "fn hidden() {}"),
    ]);
    assert!(e.file.ends_with("main.tst"), "{e}");
    assert_eq!(e.line, 1);
    assert!(e.message.contains("num::hidden") && e.message.contains("private"), "{e}");
}

#[test]
fn private_module_refused_but_its_parent_may_look_inward() {
    // `inner` is private to `outer`: the root may not name it.
    let files = [
        ("main.tst", "mod outer; fn main() { outer::inner::f(); }"),
        ("outer.tst", "mod inner; pub fn g() { inner::f(); }"),
        ("inner.tst", "pub fn f() {}"),
    ];
    let e = refused(&files);
    assert!(e.message.contains("inner") && e.message.contains("private"), "{e}");
}

#[test]
fn a_parent_may_not_use_its_childs_private_items() {
    let e = refused(&[
        ("main.tst", "mod kid; fn main() -> Word { kid::inner() }"),
        ("kid.tst", "fn inner() -> Word { 2 }"),
    ]);
    assert!(e.message.contains("kid::inner"), "{e}");
}

#[test]
fn a_child_sees_what_its_ancestors_keep_private() {
    // The rule is "private to its module and the modules inside it".
    let p = loaded(&[
        ("main.tst", "mod kid; fn secret() -> Word { 1 } fn main() -> Word { kid::up() }"),
        ("kid.tst", "use secret; pub fn up() -> Word { secret() }"),
    ]);
    item(&p, "kid.up");
}

#[test]
fn unknown_name() {
    let e = one_refused("fn main() -> Word {\n    let a = 1;\n    a + nope\n}");
    assert_eq!(e.line, 3);
    assert!(e.message.contains("nope"), "{e}");
    let e = one_refused("fn main() { let x: Missing = 1; }");
    assert!(e.message.contains("Missing"), "{e}");
}

#[test]
fn shadowing_in_blocks() {
    let p = one("fn f() -> Word {
        let x = 1;
        { let x = 2; x };
        x
    }");
    let f = func(&p, "f");
    let Stmt::Let { id: outer, .. } = &f.body.stmts[0] else { panic!() };
    let Stmt::Expr { expr: inner_block, .. } = &f.body.stmts[1] else { panic!() };
    let ExprKind::Block(b) = &inner_block.kind else { panic!() };
    let Stmt::Let { id: inner, .. } = &b.stmts[0] else { panic!() };
    let inner_use = b.tail.as_ref().unwrap();
    let outer_use = tail(f);
    let (outer, inner) = (p.bindings[outer], p.bindings[inner]);
    assert_ne!(outer, inner);
    assert_eq!(p.uses[&inner_use.id], Def::Local(inner));
    assert_eq!(p.uses[&outer_use.id], Def::Local(outer));
}

#[test]
fn a_let_does_not_see_itself() {
    // `let x = x + 1;` reads the earlier x.
    let p = one("fn f(x: Word) -> Word { let x = x + 1; x }");
    let f = func(&p, "f");
    let Stmt::Let { id, init: Some(init), .. } = &f.body.stmts[0] else { panic!() };
    let ExprKind::Binary { lhs, .. } = &init.kind else { panic!() };
    assert_eq!(p.uses[&lhs.id], Def::Local(p.bindings[&f.params[0].id]));
    assert_eq!(p.uses[&tail(f).id], Def::Local(p.bindings[id]));
}

#[test]
fn cyclic_use_resolves() {
    let p = loaded(&[
        ("main.tst", "mod a; mod b; fn main() -> Word { a::ping(3) }"),
        ("a.tst", "use b::pong; pub fn ping(n: Word) -> Word { pong(n) }"),
        (
            "b.tst",
            "use a::ping; pub fn pong(n: Word) -> Word { if n == 0 { 0 } else { ping(n - 1) } }",
        ),
    ]);
    let (pong, _) = item(&p, "b.pong");
    let ExprKind::Call { callee, .. } = &tail(func(&p, "a.ping")).kind else { panic!() };
    assert_eq!(p.uses[&callee.id], Def::Fn(pong));
}

#[test]
fn a_use_names_its_path_from_the_root() {
    // `b` is `a`'s module, but a `use` path starts at the root, where
    // there is no `b`: it is `use a::b::leaf`.
    let files = [
        ("main.tst", "mod a; fn main() -> Word { a::go() }"),
        ("a.tst", "mod b; use b::leaf; pub fn go() -> Word { leaf() }"),
        ("b.tst", "pub fn leaf() -> Word { 1 }"),
    ];
    let e = refused(&files);
    assert!(e.file.ends_with("a.tst"), "{e}");
    assert_eq!(e.line, 1);
    assert!(e.message.contains("`b`: there is no `b` in the root module"), "{e}");
    let p = loaded(&[
        ("main.tst", "mod a; fn main() -> Word { a::go() }"),
        ("a.tst", "pub mod b; use a::b::leaf; pub fn go() -> Word { leaf() }"),
        ("b.tst", "pub fn leaf() -> Word { 1 }"),
    ]);
    item(&p, "a.b.leaf");
}

#[test]
fn use_of_nothing_or_of_a_private_item_is_refused() {
    let e = refused(&[("main.tst", "mod a; use a::gone;"), ("a.tst", "pub fn f() {}")]);
    assert!(e.message.contains("gone"), "{e}");
    let e = refused(&[("main.tst", "mod a;\nuse a::f;"), ("a.tst", "fn f() {}")]);
    assert_eq!(e.line, 2);
    assert!(e.message.contains("private"), "{e}");
    // A name is one thing in a module: a `use` may not repeat or hide one.
    let e = refused(&[("main.tst", "mod a;\nuse a::f;\nuse a::f;"), ("a.tst", "pub fn f() {}")]);
    assert_eq!(e.line, 3);
    assert!(e.message.contains("already"), "{e}");
    let e = refused(&[("main.tst", "mod a; use a::f; fn f() {}"), ("a.tst", "pub fn f() {}")]);
    assert!(e.message.contains("already"), "{e}");
}

#[test]
fn types_enums_methods_and_variants() {
    let p = one("
        pub struct Point { pub x: Word, pub y: Word }
        enum Shape { Dot, Circle(Point, Word), Rect { w: Word, h: Word } }
        impl Point {
            pub fn origin() -> Point { Point { x: 0, y: 0 } }
            pub fn norm(self) -> Word { builtin::abs(self.x) + builtin::abs(self.y) }
        }
        fn g(s: Shape) -> Word {
            let p = Point::origin();
            match s {
                Shape::Dot => 0,
                Shape::Circle(c, r) => c.norm() + r,
                Shape::Rect { w, h: tall } => w * tall,
            }
        }
        fn mk() -> Shape { Shape::Rect { w: 1, h: 2 } }
    ");
    let (point, _) = item(&p, "Point");
    let (shape, _) = item(&p, "Shape");
    let g = func(&p, "g");
    // The parameter's type resolves to the enum.
    let TypeKind::Path(_) = &g.params[0].ty.kind else { panic!() };
    assert_eq!(p.uses[&g.params[0].ty.id], Def::Enum(shape));
    // `Point::origin` is the impl's first method.
    let Stmt::Let { init: Some(init), .. } = &g.body.stmts[0] else { panic!() };
    let ExprKind::Call { callee, .. } = &init.kind else { panic!() };
    let Def::Method(_, 0) = p.uses[&callee.id] else { panic!("{:?}", p.uses[&callee.id]) };
    assert_eq!(p.method(point, "norm").map(|d| matches!(d, Def::Method(_, 1))), Some(true));
    // Patterns: the variant, and each binding a local.
    let ExprKind::Match { arms, .. } = &tail(g).kind else { panic!() };
    assert_eq!(p.uses[&arms[0].pat.id], Def::Variant(shape, 0));
    assert_eq!(p.uses[&arms[1].pat.id], Def::Variant(shape, 1));
    assert_eq!(p.uses[&arms[2].pat.id], Def::Variant(shape, 2));
    let PatKind::Struct { fields, .. } = &arms[2].pat.kind else { panic!() };
    let w = p.bindings[&fields[0].pat.id];
    let tall = p.bindings[&fields[1].pat.id];
    assert_ne!(w, tall);
    let ExprKind::Binary { lhs, rhs, .. } = &arms[2].body.kind else { panic!() };
    assert_eq!(p.uses[&lhs.id], Def::Local(w));
    assert_eq!(p.uses[&rhs.id], Def::Local(tall));
    // A struct literal names its struct, or its variant.
    let ExprKind::StructLit { .. } = &tail(func(&p, "mk")).kind else { panic!() };
    assert_eq!(p.uses[&tail(func(&p, "mk")).id], Def::Variant(shape, 2));
}

#[test]
fn builtins_and_primitives() {
    let p = one("fn f(t: Trit, n: Tryte) -> Word {
        let a = Trit::Neg;
        assert(true);
        builtin::abs(1)
    }");
    let f = func(&p, "f");
    assert_eq!(p.uses[&f.params[0].ty.id], Def::Prim(Prim::Trit));
    assert_eq!(p.uses[&f.params[1].ty.id], Def::Prim(Prim::Tryte));
    let Stmt::Let { init: Some(init), .. } = &f.body.stmts[0] else { panic!() };
    assert_eq!(p.uses[&init.id], Def::Builtin("Trit::Neg"));
    let Stmt::Expr { expr, .. } = &f.body.stmts[1] else { panic!() };
    let ExprKind::Call { callee, .. } = &expr.kind else { panic!() };
    assert_eq!(p.uses[&callee.id], Def::Builtin("assert"));
    let ExprKind::Call { callee, .. } = &tail(f).kind else { panic!() };
    assert_eq!(p.uses[&callee.id], Def::Builtin("abs"));
    let e = one_refused("fn f() -> Word { builtin::nope(1) }");
    assert!(e.message.contains("builtin::nope"), "{e}");
    let e = one_refused("fn f() { let a = Trit::Maybe; }");
    assert!(e.message.contains("Maybe"), "{e}");
}

#[test]
fn extern_fn_resolves_like_a_function() {
    let p = one("extern fn putc(c: Word);\nfn main() { unsafe { putc(65); } }");
    let (putc, _) = item(&p, "putc");
    let f = func(&p, "main");
    let ExprKind::Unsafe(b) = &tail(f).kind else { panic!() };
    let Stmt::Expr { expr, .. } = &b.stmts[0] else { panic!() };
    let ExprKind::Call { callee, .. } = &expr.kind else { panic!() };
    assert_eq!(p.uses[&callee.id], Def::Fn(putc));
}

#[test]
fn or_patterns_bind_one_local() {
    let p = one("enum E { A(Word), B(Word), C }
        fn f(e: E) -> Word { match e { E::A(n) | E::B(n) => n, E::C => 0 } }");
    let f = func(&p, "f");
    let ExprKind::Match { arms, .. } = &tail(f).kind else { panic!() };
    let PatKind::Or(alts) = &arms[0].pat.kind else { panic!() };
    let id_of = |alt: &Pattern| {
        let PatKind::Tuple { pats, .. } = &alt.kind else { panic!() };
        p.bindings[&pats[0].id]
    };
    assert_eq!(id_of(&alts[0]), id_of(&alts[1]));
    assert_eq!(p.uses[&arms[0].body.id], Def::Local(id_of(&alts[0])));
    let e = one_refused(
        "enum E { A(Word), B(Word) }
        fn f(e: E) -> Word { match e { E::A(n) | E::B(m) => 0 } }",
    );
    assert_eq!(e.line, 2);
    assert!(e.message.contains("`m` is not bound in the first alternative of this pattern"), "{e}");
}

#[test]
fn for_variable_and_params_are_locals() {
    let p = one("fn f(inout a: Word) -> Word { for i in 0..3 { a += i; } a }");
    let f = func(&p, "f");
    let ExprKind::For { var_id, body, .. } = &f.body.stmts[0].expr_kind() else { panic!() };
    let i = p.bindings[var_id];
    let Stmt::Expr { expr, .. } = &body.stmts[0] else { panic!() };
    let ExprKind::Assign { value, .. } = &expr.kind else { panic!() };
    assert_eq!(p.uses[&value.id], Def::Local(i));
    // A for variable does not outlive its loop.
    let e = one_refused("fn f() -> Word { for i in 0..3 {} i }");
    assert_eq!(e.message, "unknown name `i`");
}

trait StmtExt {
    fn expr_kind(&self) -> &ExprKind;
}
impl StmtExt for Stmt {
    fn expr_kind(&self) -> &ExprKind {
        match self {
            Stmt::Expr { expr, .. } => &expr.kind,
            other => panic!("not an expression statement: {other:?}"),
        }
    }
}

#[test]
fn self_is_the_receiver_and_only_in_methods() {
    let p = one("struct S { v: Word } impl S { fn get(self) -> Word { self.v } }");
    let imp = p.items.iter().find_map(|(_, i)| if let Item::Impl(i) = i { Some(i) } else { None });
    let m = &imp.unwrap().methods[0];
    let ExprKind::Field { expr, .. } = &tail(m).kind else { panic!() };
    assert_eq!(p.uses[&expr.id], Def::Local(p.bindings[&m.receiver.as_ref().unwrap().id]));
    let e = one_refused("fn f() -> Word { self.v }");
    assert!(e.message.contains("self"), "{e}");
}

#[test]
fn register_names_are_not_identifiers() {
    for (src, name) in [
        ("fn a0() {}", "a0"),
        ("fn f(sp: Word) {}", "sp"),
        ("fn f() { let t3 = 1; }", "t3"),
        ("struct S { zero: Word }", "zero"),
        ("enum E { ra }", "ra"),
        ("fn f() { for s8 in 0..1 {} }", "s8"),
        ("const r13: Word = 1;", "r13"),
        ("enum E { A(Word) } fn f(e: E) { match e { E::A(fp) => {} } }", "fp"),
        ("struct S {} impl S { fn gp(self) {} }", "gp"),
        ("fn f() { let a5 = 1; }", "a5"),
    ] {
        let e = one_refused(src);
        assert!(e.message.contains(name) && e.message.contains("register"), "{src}: {e}");
    }
    // Names that only look like registers are fine.
    one("fn a6() {} fn r14() {} fn t7() {} fn spx() {}");
}

#[test]
fn reserved_and_duplicate_names() {
    for (src, hint) in [
        ("fn builtin() {}", "builtin"),
        ("struct Word {}", "Word"),
        ("fn f() {} fn f() {}", "already"),
        ("struct S {} enum S {}", "already"),
        ("fn putc() {}", "putc"),
        ("fn tryst_panic() {}", "tryst_panic"),
        ("fn _start() {}", "_start"),
        ("struct S { a: Word, a: Word }", "twice"),
        ("enum E { A, A }", "twice"),
        ("fn f(a: Word, a: Word) {}", "twice"),
        ("struct S {} impl S { fn m(self) {} fn m(self) {} }", "already"),
    ] {
        let e = one_refused(src);
        assert!(e.message.contains(hint), "{src}: {e}");
    }
    let e = refused(&[("main.tst", "mod builtin;"), ("builtin.tst", "")]);
    assert!(e.message.contains("builtin"), "{e}");
    // The start code's own symbols may be declared, as `extern fn`.
    one("extern fn putc(c: Word); extern fn tryst_panic(msg: [Tryte]);");
}

#[test]
fn an_extern_fn_in_a_module_may_not_hide_a_root_symbol() {
    let e = refused(&[("main.tst", "mod a; fn thing() {}"), ("a.tst", "pub extern fn thing();")]);
    assert!(e.message.contains("thing"), "{e}");
}

#[test]
fn a_long_if_chain_resolves_without_recursion() {
    let mut src = String::from("fn f(x: Word) -> Word { if x == 0 { 0 }");
    for i in 1..50_000 {
        src.push_str(&format!(" else if x == {i} {{ {i} }}"));
    }
    src.push_str(" else { x } }");
    let p = one(&src);
    let ExprKind::If { links, .. } = &tail(func(&p, "f")).kind else { panic!() };
    assert_eq!(links.len(), 50_000);
}

#[test]
fn expression_ids_are_unique_across_files() {
    let p = loaded(&[
        ("main.tst", "mod a; fn main() -> Word { a::f() + 1 }"),
        ("a.tst", "pub fn f() -> Word { 2 }"),
    ]);
    let m = func(&p, "main");
    let a = func(&p, "a.f");
    assert_ne!(tail(m).id, tail(a).id);
    let ExprKind::Binary { lhs, .. } = &tail(m).kind else { panic!() };
    let ExprKind::Call { callee, .. } = &lhs.kind else { panic!() };
    assert_ne!(callee.id, tail(a).id);
    assert!(p.uses.contains_key(&callee.id));
}

#[test]
fn locals_are_listed_with_their_names() {
    let p = one("fn f(a: Word) -> Word { let b = a; b }");
    let f = func(&p, "f");
    let a: LocalId = p.bindings[&f.params[0].id];
    assert_eq!(p.locals[a.0 as usize].name, "a");
    assert_eq!(p.locals[a.0 as usize].line, 1);
}

// --- fix round 1 (Granny's review and rulings R30, R31) ----------------------

#[test]
fn capitalised_names_are_not_register_names() {
    one("enum Sign { Neg, Zero, Pos }\nstruct S1 { v: Word }\nfn T0() {}\nfn main() {}");
}

#[test]
fn two_modules_may_declare_the_same_extern_fn() {
    loaded(&[
        ("main.tst", "mod io;\nextern fn putc(c: Word);\nfn main() {}"),
        ("io.tst", "extern fn putc(c: Word);\npub fn nl() { unsafe { putc(10); } }"),
    ]);
    // Declared in two submodules, too.
    loaded(&[
        ("main.tst", "mod a; mod b; fn main() {}"),
        ("a.tst", "extern fn putc(c: Word);"),
        ("b.tst", "extern fn putc(c: Word);"),
    ]);
}

#[test]
fn extern_declarations_of_one_symbol_must_agree() {
    let e = refused(&[
        ("main.tst", "mod io;\nextern fn putc(c: Word);"),
        ("io.tst", "\nextern fn putc(c: Tryte);"),
    ]);
    assert_eq!(e.line, 2);
    assert!(e.file.ends_with("io.tst"), "{e}");
    assert!(
        e.message.contains("`extern fn putc` is declared at")
            && e.message.contains("different signature"),
        "{e}"
    );
}

#[test]
fn a_definition_may_not_share_a_symbol() {
    let e = refused(&[("main.tst", "mod a; fn thing() {}"), ("a.tst", "pub extern fn thing();")]);
    assert!(e.message.contains("`thing` is the assembly symbol `thing`"), "{e}");
    assert!(e.message.contains("main.tst:1"), "{e}");
}

#[test]
fn an_extern_fn_may_share_a_name_with_a_root_struct() {
    loaded(&[
        ("main.tst", "mod a;\nstruct Thing {}\nconst K: Word = 1;\nfn main() {}"),
        ("a.tst", "pub extern fn Thing(); pub extern fn K();"),
    ]);
}

#[test]
fn names_that_have_no_symbol_may_be_the_start_codes() {
    one("struct putc {}\nenum tryst_panic { A }\nfn main() {}");
    loaded(&[("main.tst", "mod putc;\nfn main() {}"), ("putc.tst", "")]);
    // A function may be called Word (the type namespace is the type's),
    // but a type may not, and `panic` is taken as a function.
    one("fn Word() {}");
    let e = one_refused("fn panic() {}");
    assert_eq!(e.message, "`panic` is a built-in name and may not be redeclared");
    let e = one_refused("struct Word {}");
    assert_eq!(e.message, "`Word` is a built-in name and may not be redeclared");
}

#[test]
fn reloading_the_root_names_the_root() {
    let e = refused(&[("main.tst", "mod main;\nfn main() {}")]);
    assert!(e.message.contains("already loaded as the root module"), "{e}");
}

#[test]
fn a_repeated_mod_is_a_repeated_declaration() {
    let e = refused(&[("main.tst", "mod a;\nmod a;"), ("a.tst", "")]);
    assert_eq!(e.line, 2);
    assert_eq!(e.message, "`a` is already declared in this module, on line 1");
}

#[test]
fn a_primitive_has_no_members() {
    let e = one_refused("fn f() -> Word { Word::max }");
    assert_eq!(e.message, "`Word` has no associated items, so `Word::max` is not a path");
}

#[test]
fn use_of_a_variant() {
    let p = loaded(&[
        (
            "main.tst",
            "mod shapes; use shapes::Shape; use shapes::Shape::Dot;
            fn f() -> Shape { Dot }
            fn g(s: Shape) -> Word { match s { Dot => 1, _ => 0 } }",
        ),
        ("shapes.tst", "pub enum Shape { Dot, Big }"),
    ]);
    let (shape, _) = item(&p, "shapes.Shape");
    assert_eq!(p.uses[&tail(func(&p, "f")).id], Def::Variant(shape, 0));
    // A lone name in a pattern that is a unit variant in scope matches it
    // and binds nothing.
    let ExprKind::Match { arms, .. } = &tail(func(&p, "g")).kind else { panic!() };
    assert_eq!(p.uses[&arms[0].pat.id], Def::Variant(shape, 0));
    assert!(!p.bindings.contains_key(&arms[0].pat.id));
    // A method cannot be imported.
    let e = refused(&[
        ("main.tst", "mod a;\nuse a::T::make;"),
        ("a.tst", "pub struct T {} impl T { pub fn make() {} }"),
    ]);
    assert_eq!(e.line, 2);
    assert!(e.message.contains("cannot import `a::T::make`"), "{e}");
}

#[test]
fn names_in_patterns_match_constants_and_bind_otherwise() {
    let p = one("const K: Word = 1;
        fn f(n: Word) -> Word { match n { K => 10, other => other } }");
    let ExprKind::Match { arms, .. } = &tail(func(&p, "f")).kind else { panic!() };
    let (k, _) = item(&p, "K");
    assert_eq!(p.uses[&arms[0].pat.id], Def::Const(k));
    let other = p.bindings[&arms[1].pat.id];
    assert_eq!(p.uses[&arms[1].body.id], Def::Local(other));
    // A field shorthand binds even where a constant has the field's name.
    let p = one("const w: Word = 1; enum S { R { w: Word } }
        fn f(s: S) -> Word { match s { S::R { w } => w } }");
    let ExprKind::Match { arms, .. } = &tail(func(&p, "f")).kind else { panic!() };
    let PatKind::Struct { fields, .. } = &arms[0].pat.kind else { panic!() };
    assert!(p.bindings.contains_key(&fields[0].pat.id));
    let e = one_refused("enum E { A(Word) } use E::A;\nfn f(e: E) { match e { A => {} } }");
    assert_eq!(e.line, 2);
    assert_eq!(e.message, "`A` is a variant with data: write its fields, as `A(..)`");
}

#[test]
fn a_function_and_a_type_may_share_a_name() {
    let p = one("struct S {} fn S() -> Word { 1 } impl S { fn m(self) {} }
        fn g(x: S) -> Word { S() }");
    let (s_struct, _) = item(&p, "S");
    // `item` finds the first: the struct, written first.
    assert!(matches!(p.items[s_struct.0].1, Item::Struct(_)));
    let g = func(&p, "g");
    assert_eq!(p.uses[&g.params[0].ty.id], Def::Struct(s_struct));
    let ExprKind::Call { callee, .. } = &tail(g).kind else { panic!() };
    let Def::Fn(f) = p.uses[&callee.id] else { panic!("{:?}", p.uses[&callee.id]) };
    assert!(matches!(p.items[f.0].1, Item::Fn(_)));
    // The impl records its type, though a fn has the same path.
    let imp = p.items.iter().position(|(_, i)| matches!(i, Item::Impl(_))).unwrap();
    assert_eq!(p.impl_type[&ItemId(imp)], s_struct);
    let e = one_refused("struct S {} enum S {}");
    assert!(e.message.contains("already"), "{e}");
}

#[test]
fn an_array_length_is_a_constant() {
    let e = one_refused("fn f(n: Word) { let a: [Word; n] = [0; 3]; }");
    assert_eq!(e.message, "an array length must be a constant");
    let e = one_refused("fn f(n: Word) { let a = [0; n]; }");
    assert_eq!(e.message, "an array length must be a constant");
    one("const N: Word = 3; fn f(n: Word) { let a: [Word; N] = [0; N]; }");
}

#[test]
fn private_associated_functions_and_impls_in_other_modules() {
    let files = [
        ("main.tst", "mod a; fn main() { a::T::hidden(); }"),
        ("a.tst", "pub struct T {} impl T { fn hidden() {} pub fn open() {} }"),
    ];
    let e = refused(&files);
    assert_eq!(e.message, "`a::T::hidden` is private to module `a`");
    // An impl may sit in a module other than its type's.
    let p = loaded(&[
        ("main.tst", "mod a; mod b; fn main() { a::T::go(); }"),
        ("a.tst", "pub struct T {}"),
        ("b.tst", "use a::T; impl T { pub fn go() {} }"),
    ]);
    let (t, _) = item(&p, "a.T");
    assert!(p.method(t, "go").is_some());
    let imp = p.items.iter().position(|(_, i)| matches!(i, Item::Impl(_))).unwrap();
    assert_eq!(p.impl_type[&ItemId(imp)], t);
    assert_eq!(p.items[imp].0, vec!["a".to_string(), "T".to_string()]);
}

#[test]
fn a_module_can_be_imported() {
    let p = loaded(&[
        ("main.tst", "mod a; mod b;"),
        ("a.tst", "pub fn g() {}"),
        ("b.tst", "use a; pub fn f() { a::g(); }"),
    ]);
    item(&p, "a.g");
    // But not twice.
    let e = refused(&[("main.tst", "mod a; mod b;"), ("a.tst", ""), ("b.tst", "use a; use a;")]);
    assert!(e.message.contains("already declared"), "{e}");
}

#[test]
fn an_error_in_a_child_file_names_that_file_and_line() {
    let e = refused(&[
        ("main.tst", "mod a; fn main() {}"),
        ("a.tst", "pub fn f() -> Word {\n    1\n    + missing\n}"),
    ]);
    assert!(e.file.ends_with("a.tst"), "{e}");
    assert_eq!(e.line, 3);
    assert_eq!(e.message, "unknown name `missing`");
}

#[test]
fn use_imports_the_visible_namespace_only() {
    // `a::x` is a private struct and a public fn: `use a::x` brings the fn.
    let p = loaded(&[
        ("main.tst", "mod a; use a::x; fn main() { x() }"),
        ("a.tst", "struct x {} pub fn x() {}"),
    ]);
    let ExprKind::Call { callee, .. } = &func(&p, "main").body.tail.as_ref().unwrap().kind else {
        panic!()
    };
    assert!(matches!(p.uses[&callee.id], Def::Fn(_)));
    let e = refused(&[("main.tst", "mod a;\nuse a::x;"), ("a.tst", "struct x {} fn x() {}")]);
    assert_eq!(e.message, "`a::x` is private to module `a`");
}
