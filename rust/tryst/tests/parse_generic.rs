//! Stage 2 syntax (docs/tryst.md sections 13 to 23): what the parser
//! makes of generics, traits, `impl`s, `#[derive]`, tuples, `?`,
//! `if let` and `while let`, `from` and `unsafe impl`, and that a program
//! using any of it is refused by name while the later passes do not
//! know it yet.

mod common;

use common::with_file;
use detrytus_tryst::lex::tokens;
use detrytus_tryst::parse::parse;
use detrytus_tryst::syntax::*;
use detrytus_tryst::{Error, compile};

fn parsed(src: &str) -> Module {
    parse(&tokens(src, "t.tst").unwrap(), "t.tst").unwrap_or_else(|e| panic!("refused: {e}\n{src}"))
}

fn refused(src: &str) -> Error {
    match tokens(src, "t.tst").and_then(|t| parse(&t, "t.tst")) {
        Ok(_) => panic!("accepted, but should be refused:\n{src}"),
        Err(e) => e,
    }
}

fn first_fn(src: &str) -> FnDef {
    match parsed(src).items.into_iter().next() {
        Some(Item::Fn(f)) => f,
        other => panic!("not a fn: {other:?}"),
    }
}

// --- printers: a compact form of the tree, so a test reads as the syntax ---

fn ty(t: &TypeExpr) -> String {
    match &t.kind {
        TypeKind::Unit => "()".into(),
        TypeKind::Path(p) => p.join("::"),
        TypeKind::Generic(p, args) => format!("{}[{}]", p.join("::"), list(args, ty)),
        TypeKind::Tuple(v) => format!("({})", list(v, ty)),
        TypeKind::Array(t, n) => format!("[{}; {}]", ty(t), show(n)),
        TypeKind::Slice(t) => format!("[{}]", ty(t)),
        TypeKind::Ptr { mutable, to } => {
            format!("*{} {}", if *mutable { "mut" } else { "const" }, ty(to))
        }
    }
}

fn list<T>(v: &[T], f: impl Fn(&T) -> String) -> String {
    v.iter().map(f).collect::<Vec<_>>().join(", ")
}

fn pat(p: &Pattern) -> String {
    match &p.kind {
        PatKind::Wild => "_".into(),
        PatKind::Bind(n) => format!("${n}"),
        PatKind::Bool(b) => b.to_string(),
        PatKind::Int(n) => n.to_string(),
        PatKind::Path(p) => p.join("::"),
        PatKind::Tuple { path, pats, rest } => {
            format!("{}({})", path.join("::"), pats_rest(pats, *rest))
        }
        PatKind::Elems { pats, rest } => format!("({})", pats_rest(pats, *rest)),
        PatKind::Or(v) => v.iter().map(pat).collect::<Vec<_>>().join(" | "),
        other => format!("{other:?}"),
    }
}

fn pats_rest(pats: &[Pattern], rest: bool) -> String {
    let mut parts: Vec<String> = pats.iter().map(pat).collect();
    if rest {
        parts.push("..".into());
    }
    parts.join(", ")
}

fn block(b: &Block) -> String {
    let mut parts: Vec<String> = b
        .stmts
        .iter()
        .map(|s| match s {
            Stmt::Expr { expr, .. } => show(expr),
            Stmt::Let { name, init, .. } => {
                format!("let {name} {}", init.as_ref().map_or("_".into(), show))
            }
            Stmt::LetPat { pat: p, init, .. } => format!("let {} {}", pat(p), show(init)),
        })
        .collect();
    parts.extend(b.tail.iter().map(|t| show(t)));
    format!("{{{}}}", parts.join(" "))
}

fn show(e: &Expr) -> String {
    let args = |a: &[Arg]| a.iter().map(|a| format!(" {}", show(&a.expr))).collect::<String>();
    match &e.kind {
        ExprKind::Int(n) => n.to_string(),
        ExprKind::Path(p) => p.join("::"),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Unit => "()".into(),
        ExprKind::GenericPath { path, args } => {
            let mut out = String::new();
            for (i, seg) in path.iter().enumerate() {
                if i > 0 {
                    out.push_str("::");
                }
                out.push_str(seg);
                if let Some(a) = args.iter().find(|a| a.segment == i) {
                    out.push_str(&format!("[{}]", list(&a.args, ty)));
                }
            }
            out
        }
        ExprKind::Tuple(v) => format!("(tuple {})", list(v, show)),
        ExprKind::TupleField { expr, index } => format!("(.{index} {})", show(expr)),
        ExprKind::Try(e) => format!("(try {})", show(e)),
        ExprKind::Unary { op, expr } => {
            let name = match op {
                UnOp::Neg => "neg",
                UnOp::Not => "not",
                UnOp::Deref => "deref",
            };
            format!("({name} {})", show(expr))
        }
        ExprKind::Binary { op, lhs, rhs } => {
            let o = match op {
                BinOp::Lt => "<",
                BinOp::Gt => ">",
                BinOp::Add => "+",
                BinOp::LogAnd => "&&",
                BinOp::Eq => "==",
                BinOp::Cmp => "<=>",
                other => panic!("unprinted {other:?}"),
            };
            format!("({o} {} {})", show(lhs), show(rhs))
        }
        ExprKind::Cast { expr, ty: t } => format!("(as {} {})", show(expr), ty(t)),
        ExprKind::Call { callee, args: a } => format!("(call {}{})", show(callee), args(a)),
        ExprKind::MethodCall { recv, name, args: a } => {
            format!("(method {} {name}{})", show(recv), args(a))
        }
        ExprKind::Field { expr, name } => format!("(. {} {name})", show(expr)),
        ExprKind::Index { expr, index } => format!("(index {} {})", show(expr), show(index)),
        ExprKind::IfLet { pat: p, scrutinee, then, otherwise } => format!(
            "(iflet {} {} {}{})",
            pat(p),
            show(scrutinee),
            block(then),
            otherwise.as_ref().map_or(String::new(), |b| format!(" else {}", block(b)))
        ),
        ExprKind::WhileLet { pat: p, scrutinee, body } => {
            format!("(whilelet {} {} {})", pat(p), show(scrutinee), block(body))
        }
        ExprKind::If { links, otherwise } => {
            let mut out = String::from("(if");
            for l in links {
                out.push_str(&format!(" {} {}", show(&l.cond), block(&l.then)));
            }
            if let Some(b) = otherwise {
                out.push_str(&format!(" else {}", block(b)));
            }
            out + ")"
        }
        ExprKind::Block(b) => block(b),
        other => format!("{other:?}"),
    }
}

/// The value of `fn f() { SRC }`.
fn ex(src: &str) -> String {
    let f = first_fn(&format!("fn f() {{ {src} }}"));
    show(f.body.tail.as_ref().expect("a tail expression"))
}

fn ex_err(src: &str) -> Error {
    refused(&format!("fn f() {{ {src} }}"))
}

fn bounds(b: &[Path]) -> String {
    b.iter().map(|p| p.join("::")).collect::<Vec<_>>().join(" + ")
}

fn generics(g: &Generics) -> String {
    let mut parts: Vec<String> = g
        .params
        .iter()
        .map(|p| {
            if p.bounds.is_empty() {
                p.name.clone()
            } else {
                format!("{}: {}", p.name, bounds(&p.bounds))
            }
        })
        .collect();
    parts.extend(g.wheres.iter().map(|(t, b)| format!("where {}: {}", ty(t), bounds(b))));
    parts.join("; ")
}

// --- the spec's examples ---------------------------------------------------

/// Every `rust` example in sections 13 to 23 of docs/tryst.md parses.
#[test]
fn every_example_in_the_spec_parses() {
    let doc = include_str!("../../../docs/tryst.md");
    let start = doc.find("\n## 13. Generics").expect("section 13");
    let mut blocks = Vec::new();
    let mut rest = &doc[start..];
    while let Some(open) = rest.find("```rust\n") {
        let body = &rest[open + "```rust\n".len()..];
        let close = body.find("```").expect("a closed fence");
        blocks.push(&body[..close]);
        rest = &body[close + 3..];
    }
    // The precondition: one example in each of sections 13 to 23. A
    // count that moves means the doc changed: look at what was added
    // before changing this.
    assert_eq!(blocks.len(), 11, "the spec's examples");
    for (n, src) in blocks.iter().enumerate() {
        let toks = tokens(src, "tryst.md").unwrap_or_else(|e| panic!("example {n}: {e}\n{src}"));
        parse(&toks, "tryst.md").unwrap_or_else(|e| panic!("example {n}: {e}\n{src}"));
    }
}

// --- generics --------------------------------------------------------------

#[test]
fn function_generics_and_bounds() {
    let f = first_fn("fn max[T: Ord + Copy](a: T, b: T) -> T { a }");
    assert_eq!(generics(&f.generics), "T: Ord + Copy");
    assert_eq!(ty(&f.params[0].ty), "T");

    let f = first_fn("fn g[T, U: Eq](a: T) where T: Ord + Copy, S::Key: Eq { }");
    assert_eq!(generics(&f.generics), "T; U: Eq; where T: Ord + Copy; where S::Key: Eq");

    // A trailing comma in the parameter list and in the `where` clause.
    let f = first_fn("fn g[T,](a: T) where T: Ord, { }");
    assert_eq!(generics(&f.generics), "T; where T: Ord");

    let f = first_fn("fn plain(a: Word) {}");
    assert!(f.generics.is_empty());
}

#[test]
fn struct_enum_and_impl_generics() {
    let m = parsed(
        "struct Pair[A, B] { first: A, second: B }
         enum Option[T] { None, Some(T) }
         impl[T] Pair[T, T] {
             fn swapped(self) -> Pair[T, T] where T: Copy { self }
         }
         struct Wrapped[T] where T: Ord { x: T }",
    );
    let Item::Struct(s) = &m.items[0] else { panic!() };
    assert_eq!(generics(&s.generics), "A; B");
    assert_eq!(ty(&s.fields[0].ty), "A");
    let Item::Enum(e) = &m.items[1] else { panic!() };
    assert_eq!(generics(&e.generics), "T");
    let Item::Impl(i) = &m.items[2] else { panic!() };
    assert_eq!(generics(&i.generics), "T");
    assert_eq!(ty(&i.self_ty), "Pair[T, T]");
    assert_eq!(i.trait_, None);
    assert_eq!(ty(i.methods[0].ret.as_ref().unwrap()), "Pair[T, T]");
    assert_eq!(generics(&i.methods[0].generics), "where T: Copy");
    let Item::Struct(w) = &m.items[3] else { panic!() };
    assert_eq!(generics(&w.generics), "T; where T: Ord");
}

#[test]
fn generic_types_nest() {
    let f =
        first_fn("fn f(a: Option[Pair[Word, [Tryte; 3]]], b: Result[(Word, bool), *mut Word]) {}");
    assert_eq!(ty(&f.params[0].ty), "Option[Pair[Word, [Tryte; 3]]]");
    assert_eq!(ty(&f.params[1].ty), "Result[(Word, bool), *mut Word]");
    // An associated type, and a path to a generic type in another module.
    let f = first_fn("fn f[S: Store](a: S::Key, b: num::Big[Word]) -> S::Key {}");
    assert_eq!(ty(&f.params[0].ty), "S::Key");
    assert_eq!(ty(&f.params[1].ty), "num::Big[Word]");
}

/// A bracket after a name is type arguments when a call, a path or a
/// struct literal follows it, and an index otherwise.
#[test]
fn brackets_are_type_arguments_or_an_index_by_position() {
    assert_eq!(ex("max[Tryte](1, 2)"), "(call max[Tryte] 1 2)");
    assert_eq!(ex("num::max[Word, Tryte](1)"), "(call num::max[Word, Tryte] 1)");
    assert_eq!(ex("Option[Word]::None"), "Option[Word]::None");
    assert_eq!(ex("Pair[Word, bool]::new(1, true)"), "(call Pair[Word, bool]::new 1 true)");
    assert_eq!(ex("Pair[A, B]::new[C](1)"), "(call Pair[A, B]::new[C] 1)");
    assert_eq!(ex("Option[Option[Word]]::None"), "Option[Option[Word]]::None");
    assert_eq!(ex("Option[[Word; 3]]::None"), "Option[[Word; 3]]::None");

    // Indexing, in every place an expression goes.
    assert_eq!(ex("a[i]"), "(index a i)");
    assert_eq!(ex("a[i + 1]"), "(index a (+ i 1))");
    assert_eq!(ex("a[b[0]]"), "(index a (index b 0))");
    assert_eq!(ex("a[i].x"), "(. (index a i) x)");
    assert_eq!(ex("f(a[i], b[j])"), "(call f (index a i) (index b j))");
    assert_eq!(ex("a[i] == b[j]"), "(== (index a i) (index b j))");
    assert_eq!(ex("if a[i] { 1 } else { 2 }"), "(if (index a i) {1} else {2})");
    assert_eq!(ex("{ let x = a[i]; x }"), "{let x (index a i) x}");
}

/// `<` and `>` are comparisons, whatever surrounds them.
#[test]
fn comparisons_are_not_generics() {
    assert_eq!(ex("a < b"), "(< a b)");
    assert_eq!(ex("a < b && c > d"), "(&& (< a b) (> c d))");
    assert_eq!(ex("f(a < b, c > d)"), "(call f (< a b) (> c d))");
    assert_eq!(ex("max(a, b) < c"), "(< (call max a b) c)");
    assert_eq!(ex("x as Word < y"), "(< (as x Word) y)");
    assert!(ex_err("a < b > c").message.contains("do not chain"));
}

#[test]
fn explicit_arguments_on_a_struct_literal_are_refused() {
    let e = ex_err("Pair[Word, bool] { first: 1, second: true }");
    assert!(e.message.contains("inferred"), "{e}");
}

#[test]
fn angle_brackets_say_square_brackets() {
    for src in ["fn f<T>(a: T) {}", "fn f(a: Option<Word>) {}", "impl<T> S<T> {}"] {
        let e = refused(src);
        assert!(e.message.contains("square brackets"), "{src}: {e}");
    }
    assert!(ex_err("g::<Word>(1)").message.contains("square brackets"));
}

#[test]
fn empty_lists_are_refused() {
    assert!(refused("fn f[]() {}").message.contains("empty type parameter list"));
    assert!(refused("fn f(a: Option[]) {}").message.contains("empty list"));
    assert!(refused("fn f[T]() where {}").message.contains("a type"));
}

// --- traits, impls, derive ---------------------------------------------------

#[test]
fn a_trait_has_required_and_default_methods_and_associated_types() {
    let m = parsed(
        "pub trait Store {
            type Key;
            fn load(inout self, b: Word) -> Result[Word, Error];
            fn key_of(self, b: Word) -> Self::Key;
            fn grow(inout self) -> Result[(), Error] { Err(Error::Full) }
            fn make[T: Ord](x: T) -> T where T: Copy;
        }",
    );
    let Item::Trait(t) = &m.items[0] else { panic!("not a trait") };
    assert_eq!((t.name.as_str(), t.public, t.line), ("Store", true, 1));
    assert_eq!(t.items.len(), 5);
    assert!(matches!(&t.items[0], TraitItem::Type { name, line: 2 } if name == "Key"));
    let fns: Vec<&TraitFn> = t
        .items
        .iter()
        .filter_map(|i| if let TraitItem::Fn(f) = i { Some(&**f) } else { None })
        .collect();
    assert_eq!(
        fns.iter().map(|f| (f.name.as_str(), f.body.is_some())).collect::<Vec<_>>(),
        [("load", false), ("key_of", false), ("grow", true), ("make", false)]
    );
    assert_eq!(fns[0].receiver.as_ref().map(|r| r.mode), Some(Mode::Inout));
    assert_eq!(ty(fns[1].ret.as_ref().unwrap()), "Self::Key");
    assert_eq!(ty(fns[2].ret.as_ref().unwrap()), "Result[(), Error]");
    assert!(fns[3].receiver.is_none());
    assert_eq!(generics(&fns[3].generics), "T: Ord; where T: Copy");
}

#[test]
fn a_trait_takes_no_parameters_attributes_or_pub_items() {
    assert!(refused("trait T[U] {}").message.contains("no type parameters"));
    assert!(refused("trait T { pub fn f(); }").message.contains("leave out `pub`"));
    assert!(refused("trait T { #[test] fn f(); }").message.contains("attributes"));
    assert!(refused("trait T { const N: Word = 1; }").message.contains("`fn` or `type`"));
    assert!(refused("#[test] trait T {}").message.contains("function"));
}

#[test]
fn impls_for_a_type_and_for_a_trait() {
    let m = parsed(
        "impl Point { fn f(self) {} }
         impl Store for MemStore { type Key = Word; fn key_of(self, b: Word) -> Word { b } }
         impl[T: Eq] Store for Pair[T] { }
         impl[T] Pair[T, T] where T: Copy { }",
    );
    let imp = |n: usize| match &m.items[n] {
        Item::Impl(i) => i.clone(),
        _ => panic!("not an impl"),
    };
    let (a, b, c, d) = (imp(0), imp(1), imp(2), imp(3));
    assert_eq!((a.trait_.clone(), ty(&a.self_ty), a.unsafe_), (None, "Point".into(), false));
    assert_eq!(b.trait_, Some(vec!["Store".to_string()]));
    assert_eq!(ty(&b.self_ty), "MemStore");
    assert_eq!(b.assoc_types.len(), 1);
    assert_eq!((b.assoc_types[0].name.as_str(), ty(&b.assoc_types[0].ty)), ("Key", "Word".into()));
    assert_eq!(b.methods.len(), 1);
    assert_eq!(generics(&c.generics), "T: Eq");
    assert_eq!(ty(&c.self_ty), "Pair[T]");
    assert_eq!(generics(&d.generics), "T; where T: Copy");
}

#[test]
fn a_trait_is_named_by_its_path() {
    let m = parsed("impl num::Show for S {}");
    let Item::Impl(i) = &m.items[0] else { panic!() };
    assert_eq!(i.trait_, Some(vec!["num".to_string(), "Show".to_string()]));
    assert!(refused("impl Show[T] for S {}").message.contains("named by its path"));
    assert!(refused("impl (A, B) for S {}").message.contains("named by its path"));
}

#[test]
fn unsafe_impl_has_no_body() {
    let m = parsed("unsafe impl Sync for Shared {}");
    let Item::Impl(i) = &m.items[0] else { panic!() };
    assert!(i.unsafe_);
    assert_eq!(i.trait_, Some(vec!["Sync".to_string()]));
    assert!(i.methods.is_empty() && i.assoc_types.is_empty());
    assert!(refused("unsafe impl Sync for S { fn f() {} }").message.contains("no body"));
    assert!(refused("pub unsafe impl Sync for S {}").message.contains("not `pub`"));
    // Anything else after `unsafe` is as it was.
    assert!(refused("unsafe fn f() {}").message.contains("unsafe` block"));
}

#[test]
fn derive_names_the_traits_in_order() {
    let m = parsed(
        "#[derive(Copy, Clone, Eq, Ord)]
         struct Point { x: Word, y: Word }
         #[derive(Eq, Ord)]
         #[derive(Clone)]
         pub enum Level[T] { Low, Mid(T) }
         struct Plain { x: Word }",
    );
    let Item::Struct(s) = &m.items[0] else { panic!() };
    let names = |a: &[Attr]| a.iter().map(|Attr::Derive(n)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&s.attrs), [["Copy", "Clone", "Eq", "Ord"]]);
    let Item::Enum(e) = &m.items[1] else { panic!() };
    assert_eq!(names(&e.attrs), [vec!["Eq", "Ord"], vec!["Clone"]]);
    assert!(e.public);
    let Item::Struct(p) = &m.items[2] else { panic!() };
    assert!(p.attrs.is_empty());
}

#[test]
fn derive_is_for_the_four_traits_on_a_struct_or_enum() {
    assert!(refused("#[derive(Debug)] struct S {}").message.contains("cannot be derived"));
    assert!(refused("#[derive(Copy Clone)] struct S {}").message.contains("expected `)`"));
    assert!(refused("#[derive()] struct S {}").message.contains("at least one"));
    assert!(refused("#[derive(Copy)] fn f() {}").message.contains("struct or an enum"));
    assert!(refused("#[derive(Copy)] impl S {}").message.contains("struct or an enum"));
    assert!(refused("#[derive(Copy)] trait T {}").message.contains("struct or an enum"));
    assert!(refused("#[inline] struct S {}").message.contains("`#[derive]`"));
}

// --- tuples ----------------------------------------------------------------

#[test]
fn tuple_types_expressions_and_fields() {
    let f = first_fn("fn divmod(a: Word, b: Word) -> (Word, bool) { (a / b, true) }");
    assert_eq!(ty(f.ret.as_ref().unwrap()), "(Word, bool)");
    assert_eq!(ex("(a, b)"), "(tuple a, b)");
    assert_eq!(ex("(a, (b, c), d)"), "(tuple a, (tuple b, c), d)");
    assert_eq!(ex("(a, b,)"), "(tuple a, b)");
    assert_eq!(ex("t.0"), "(.0 t)");
    assert_eq!(ex("t.1.0"), "(.0 (.1 t))");
    assert_eq!(ex("t.0.1.2"), "(.2 (.1 (.0 t)))");
    assert_eq!(ex("f(x).0 + g().1"), "(+ (.0 (call f x)) (.1 (call g)))");
    assert_eq!(ex("self.pair.0"), "(.0 (. self pair))");
    let f = first_fn("fn f(a: ((Word, bool), [Word; 2])) {}");
    assert_eq!(ty(&f.params[0].ty), "((Word, bool), [Word; 2])");
}

/// A tuple has two or more elements (controller ruling D): `(a,)` is
/// refused, `(a)` is `a` in parentheses and `()` is the unit.
#[test]
fn a_tuple_has_two_or_more_elements() {
    assert_eq!(ex("((a))"), "a");
    assert_eq!(ex("(a)"), "a");
    assert_eq!(ex("(((a + b)))"), "(+ a b)");
    assert_eq!(ex("()"), "()");
    let e = ex_err("(a,)");
    assert!(e.message.contains("two or more"), "{e}");
    assert!(ex_err("(a,,)").message.contains("an expression"));
    assert!(refused("fn f(a: (Word,)) {}").message.contains("two or more"));
    assert!(refused("fn f(a: (Word)) {}").message.contains("two or more"));
    assert!(ex_err("let (a,) = t;").message.contains("two or more"));
    assert!(ex_err("let (a) = t;").message.contains("two or more"));
}

#[test]
fn tuple_patterns() {
    let f = first_fn(
        "fn f() { match t { (3, true) => 1, (first, ..) => 2, (a, (b, c)) => 3, (x, y) | (y, x) => 4, } }",
    );
    let ExprKind::Match { arms, .. } = &f.body.tail.as_ref().unwrap().kind else { panic!() };
    let shown: Vec<String> = arms.iter().map(|a| pat(&a.pat)).collect();
    assert_eq!(shown, ["(3, true)", "($first, ..)", "($a, ($b, $c))", "($x, $y) | ($y, $x)"]);
    // A variant's own tuple is the old form, and nests.
    let f = first_fn("fn f() { match t { Some((a, b)) => 1, _ => 0 } }");
    let ExprKind::Match { arms, .. } = &f.body.tail.as_ref().unwrap().kind else { panic!() };
    assert_eq!(pat(&arms[0].pat), "Some(($a, $b))");
    assert!(ex_err("match t { (a) => 1, _ => 0 }").message.contains("two or more"));
    assert!(ex_err("match t { (..) => 1, _ => 0 }").message.contains("two or more"));
}

#[test]
fn let_takes_a_tuple_pattern() {
    let f = first_fn(
        "fn f() { let (q, r) = divmod(17, 5); let (a, b): (Word, bool) = t; let c = 1; q }",
    );
    assert_eq!(block(&f.body), "{let ($q, $r) (call divmod 17 5) let ($a, $b) t let c 1 q}");
    let Stmt::LetPat { ty: t, .. } = &f.body.stmts[1] else { panic!() };
    assert_eq!(ty(t.as_ref().unwrap()), "(Word, bool)");
    assert!(ex_err("let (a, b);").message.contains("`=`"));
    assert!(ex_err("let (a, b) = ;").message.contains("an expression"));
}

// --- `?`, `if let`, `while let` ---------------------------------------------

#[test]
fn try_is_postfix_and_binds_tighter_than_unary() {
    assert_eq!(ex("e?"), "(try e)");
    assert_eq!(ex("-e?"), "(neg (try e))");
    assert_eq!(ex("!f()?"), "(not (try (call f)))");
    assert_eq!(ex("*p?"), "(deref (try p))");
    assert_eq!(ex("s.load(0)?"), "(try (method s load 0))");
    assert_eq!(ex("s.load(0)?.x"), "(. (try (method s load 0)) x)");
    assert_eq!(ex("a?.0"), "(.0 (try a))");
    assert_eq!(ex("a[i]?"), "(try (index a i))");
    assert_eq!(ex("f(a?, b?)"), "(call f (try a) (try b))");
    assert_eq!(ex("a?? + b?"), "(+ (try (try a)) (try b))");
    assert_eq!(ex("x? as Word"), "(as (try x) Word)");
    // An expression statement.
    let f = first_fn("fn f() { s.load(0)?; }");
    assert_eq!(block(&f.body), "{(try (method s load 0))}");
}

#[test]
fn if_let_and_while_let() {
    assert_eq!(
        ex("if let Some(v) = first_even(a) { v } else { -1 }"),
        "(iflet Some($v) (call first_even a) {v} else {(neg 1)})"
    );
    assert_eq!(ex("if let Some(v) = o { v }"), "(iflet Some($v) o {v})");
    assert_eq!(
        ex("while let Some(x) = q.pop() { total += x; }").split(' ').take(3).collect::<Vec<_>>(),
        ["(whilelet", "Some($x)", "(method"]
    );
    // An or-pattern, a tuple, a literal and a path as the pattern.
    assert!(ex("if let A::B | A::C = e { 1 } else { 2 }").starts_with("(iflet A::B | A::C e"));
    assert_eq!(ex("if let (a, b) = t { a } else { 0 }"), "(iflet ($a, $b) t {a} else {0})");
    assert_eq!(ex("if let 3 = n { 1 } else { 0 }"), "(iflet 3 n {1} else {0})");
    assert_eq!(ex("if let x = n { x }"), "(iflet $x n {x})");
}

#[test]
fn else_if_let_chains() {
    // `else if` and `else if let` after an `if let`, in either order.
    assert_eq!(
        ex("if let Some(a) = x { 1 } else if c { 2 } else { 3 }"),
        "(iflet Some($a) x {1} else {(if c {2} else {3})})"
    );
    assert_eq!(
        ex("if let Some(a) = x { 1 } else if let Some(b) = y { 2 } else { 3 }"),
        "(iflet Some($a) x {1} else {(iflet Some($b) y {2} else {3})})"
    );
    assert_eq!(
        ex("if c { 1 } else if let Some(b) = y { 2 } else { 3 }"),
        "(if c {1} else {(iflet Some($b) y {2} else {3})})"
    );
    // A plain chain stays flat, as it was.
    let f = first_fn("fn f() { if a { 1 } else if b { 2 } else if c { 3 } else { 4 } }");
    let ExprKind::If { links, otherwise } = &f.body.tail.as_ref().unwrap().kind else { panic!() };
    assert_eq!((links.len(), otherwise.is_some()), (3, true));
}

#[test]
fn if_let_is_a_statement_without_a_semicolon_and_a_condition_has_no_struct_literal() {
    let f =
        first_fn("fn f() { if let Some(v) = o { g(v); } while let Some(x) = q.pop() { h(x); } 1 }");
    assert_eq!(f.body.stmts.len(), 2);
    assert!(matches!(&f.body.stmts[0], Stmt::Expr { semi: false, .. }));
    assert!(matches!(&f.body.stmts[1], Stmt::Expr { semi: false, .. }));
    let e = ex_err("if let S { a } = S { a: 1 } { }");
    assert!(e.message.contains("parenthes"), "{e}");
    // A pattern with a struct, and the literal in parentheses.
    assert!(ex("if let S { a } = (S { a: 1 }) { a }").starts_with("(iflet"));
    assert!(ex_err("if let Some(v) o { }").message.contains("`=`"));
    assert!(ex_err("while let Some(v) { }").message.contains("`=`"));
}

// --- projections -----------------------------------------------------------

#[test]
fn a_projection_names_the_parameter_it_borrows_from() {
    let m = parsed(
        "impl Run {
            fn words(self) -> [Word] from self { self.data[0..self.len] }
            fn words_mut(inout self) -> [Word] from self { self.data[0..self.len] }
            fn pick(self, other: [Word]) -> [Word] from other { other }
        }
        fn first(a: [Word]) -> [Word] from a where T: X { a }
        fn plain(self_: Word) -> Word { self_ }",
    );
    let Item::Impl(i) = &m.items[0] else { panic!() };
    let from: Vec<_> = i.methods.iter().map(|f| f.returns_from.clone()).collect();
    assert_eq!(from, [Some("self".into()), Some("self".into()), Some("other".into())]);
    assert_eq!(ty(i.methods[0].ret.as_ref().unwrap()), "[Word]");
    let Item::Fn(f) = &m.items[1] else { panic!() };
    assert_eq!(f.returns_from.as_deref(), Some("a"));
    assert_eq!(generics(&f.generics), "where T: X");
    let Item::Fn(p) = &m.items[2] else { panic!() };
    assert_eq!(p.returns_from, None);
    // In a trait, on a signature with and without a body.
    let m = parsed(
        "trait T { fn w(self) -> [Word] from self; fn v(self) -> [Word] from self { self.x } }",
    );
    let Item::Trait(t) = &m.items[0] else { panic!() };
    assert!(
        t.items
            .iter()
            .all(|i| matches!(i, TraitItem::Fn(f) if f.returns_from.as_deref() == Some("self")))
    );
}

#[test]
fn from_needs_a_result_and_a_name() {
    assert!(refused("fn f(a: [Word]) from a { }").message.contains("`from`"));
    assert!(refused("fn f(a: [Word]) -> [Word] from { a }").message.contains("a name"));
    assert!(refused("fn f(a: [Word]) -> [Word] from 3 { a }").message.contains("a name"));
}

// --- limits ----------------------------------------------------------------

/// The depth caps hold for the new nodes: a refusal, never a stack
/// overflow in the parser, on the main thread's 8 MB that the caps are
/// sized for (a test thread has 2 MB).
#[test]
fn deep_nesting_of_the_new_forms_is_refused() {
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(deep_nesting_cases)
        .unwrap()
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

fn deep_nesting_cases() {
    let deep = |open: &str, mid: &str, close: &str, n: usize| {
        format!("fn f() {{ {}{mid}{} }}", open.repeat(n), close.repeat(n))
    };
    // A chain of `?` and of tuple fields is a left-nested tree.
    let src = format!("fn f() {{ a{} }}", "?".repeat(1_100));
    assert!(refused(&src).message.contains("too deeply"));
    let src = format!("fn f() {{ t{} }}", ".0".repeat(1_100));
    assert!(refused(&src).message.contains("too deeply"));
    // Right-nested: tuples, generic types, `if let` in `else`.
    let src = deep("(a, ", "b", ")", 1_100);
    assert!(refused(&src).message.contains("too deeply"));
    let src = format!("fn f(x: {}Word{}) {{}}", "Option[".repeat(1_100), "]".repeat(1_100));
    assert!(refused(&src).message.contains("too deeply"));
    let src = format!("fn f() {{ {} 1 {} }}", "if let A = x { 1 } else ".repeat(1_100), "");
    assert!(refused(&src).message.contains("too deeply"));
    // And a modest depth of each is fine.
    parsed(&deep("(a, ", "b", ")", 20));
    parsed(&format!("fn f(x: {}Word{}) {{}}", "Option[".repeat(20), "]".repeat(20)));
    parsed(&format!("fn f() {{ a{} }}", "?".repeat(200)));
}

// --- refusal by name until the later passes learn the syntax ---------------

/// Compiles `src` as a program and returns the error it is refused with.
fn compile_error(src: &str) -> String {
    with_file(src, |p| compile(p)).expect_err("accepted").to_string()
}

#[test]
fn a_program_with_stage_2_syntax_is_refused_naming_it_and_the_stage() {
    // Each program is otherwise valid, names resolved included. The first
    // construct, by position, names the refusal, and the line is the
    // construct's.
    let cases: &[(&[&str], &str, usize)] = &[
        (
            &["unsafe impl Sync for S {}", "struct S { a: Word }", "fn main() -> Word { 0 }"],
            "`unsafe impl`",
            1,
        ),
        (
            &[
                "struct R { d: [Word; 2] }",
                "impl R {",
                " fn w(self) -> [Word] from self { self.d[..] }",
                "}",
                "fn main() -> Word { 0 }",
            ],
            "`from`",
            3,
        ),
    ];
    for (lines, what, line) in cases {
        let src = lines.join("\n");
        let e = compile_error(&src);
        assert!(e.contains("stage 2") && e.contains(what), "{src:?}: {e}");
        assert!(e.contains("not supported yet"), "{src:?}: {e}");
        assert!(e.contains(&format!("main.tst:{line}:")), "{src:?}: wanted line {line}: {e}");
    }
}

#[test]
fn checked_stage_2_code_is_refused_before_lowering_naming_it() {
    // The checker takes generics, traits, derive and tuples (Task 4); the
    // passes after it do not yet, and the first such construct, by
    // position, is named.
    let cases: &[(&[&str], &str, usize)] = &[
        (&["fn max[T](a: T) -> T { a }", "fn main() -> Word { 0 }"], "generics", 1),
        (&["struct S[T] { a: T }", "fn main() -> Word { 0 }"], "generics", 1),
        (&["fn main() -> Word { 0 }", "fn f(a: Option[Word]) {}"], "generics", 2),
        (
            &[
                "fn main() -> Word { let a = max[Word](1, 2); 0 }",
                "fn max[T](a: T, b: T) -> T { a }",
            ],
            "generics",
            1,
        ),
        (&["trait T {}", "fn main() -> Word { 0 }"], "traits", 1),
        (
            &[
                "struct S { a: Word }",
                "impl Show for S {}",
                "trait Show {}",
                "fn main() -> Word { 0 }",
            ],
            "traits",
            2,
        ),
        (
            &["#[derive(Copy, Clone)]", "struct S { a: Word }", "fn main() -> Word { 0 }"],
            "`#[derive]`",
            2,
        ),
        (&["fn f() -> (Word, Word) { (0, 0) }", "fn main() -> Word { 0 }"], "tuples", 1),
        (&["fn main() -> Word { let t = (1, 2); 0 }"], "tuples", 1),
        (&["fn main() -> Word { let t = (0, 1); let (a, b) = t; 0 }"], "tuples", 1),
        (&["fn main() -> Word { let t = (0, 1); t.0 }"], "tuples", 1),
        (&["fn main() -> Word { let t = (0, 1); match t { (a, b) => 0 } }"], "tuples", 1),
        // `?`, `if let` and `while let` are checked (Task 5); a `?` needs
        // an `Option` or a `Result`, whose generics come first.
        (
            &[
                "enum E { A(Word), B }",
                "fn main() -> Word { let e = E::A(1);",
                " if let E::A(v) = e { v } else { 0 } }",
            ],
            "`if let`",
            3,
        ),
        (
            &[
                "enum E { A(Word), B }",
                "fn main() -> Word { let e = E::B;",
                " while let E::A(v) = e { }",
                " 0 }",
            ],
            "`while let`",
            3,
        ),
        (
            &[
                "fn f(o: Option[Word]) -> Option[Word] {",
                " let v = o?;",
                " Some(v) }",
                "fn main() -> Word { 0 }",
            ],
            "generics",
            1,
        ),
    ];
    for (lines, what, line) in cases {
        let src = lines.join("\n");
        let e = compile_error(&src);
        assert!(e.contains(what) && e.contains("not lowered yet"), "{src:?}: {e}");
        assert!(e.contains(&format!("main.tst:{line}:")), "{src:?}: wanted line {line}: {e}");
    }
}

#[test]
fn a_stage_1_program_records_nothing() {
    let m = parsed(
        "struct S { a: Word }
         impl S { fn get(self) -> Word { self.a } }
         fn main() -> Word { let a = [1, 2]; a[1] + if a[0] < 2 { 1 } else { 0 } }",
    );
    assert_eq!(m.unsupported, None);
    let m = parsed("fn main() -> Word { 0 } unsafe impl Sync for S {}");
    let u = m.unsupported.expect("recorded");
    assert!(u.message.contains("stage 2"), "{u:?}");
    assert_eq!(u.line, 1);
}

/// The first construct is kept: the one an author reads first.
#[test]
fn the_first_construct_is_the_one_named() {
    let m = parsed(
        "fn main() -> Word { 0 }
unsafe impl Sync for S {} const fn f() {}",
    );
    let u = m.unsupported.unwrap();
    assert!(u.message.contains("`unsafe impl`"), "{u:?}");
    assert_eq!(u.line, 2);
}
