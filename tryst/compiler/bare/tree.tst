// Writes a tree as the Rust's `{:?}` writes its own (see `tokens`).

use disk::Out;
use front::parse::Parser;
use front::paths::NO_PATH;
use front::syntax::Arg;
use front::syntax::Arm;
use front::syntax::BinOp;
use front::syntax::FieldDef;
use front::syntax::FieldPat;
use front::syntax::FnBound;
use front::syntax::FnDef;
use front::syntax::GenericParam;
use front::syntax::Generics;
use front::syntax::ImplDef;
use front::syntax::Item;
use front::syntax::Kind;
use front::syntax::LetPat;
use front::syntax::Mode;
use front::syntax::NO;
use front::syntax::Node;
use front::syntax::Parts;
use front::syntax::Stmt;
use front::syntax::TraitDef;
use front::syntax::TraitItem;
use front::syntax::TypeDef;
use front::syntax::UnOp;
use front::syntax::Variant;
use tokens::all;

// `n`, by `f`, or `None`.
fn some[F: Fn(inout Out, Word)](inout w: Out, n: Word, f: F) {
    if n == NO { w.write("None"); return; }
    w.write("Some(");
    f(inout w, n);
    w.write(")");
}

// A path as the list of its names.
fn path(p: Parser, n: Word, inout w: Out) {
    w.write("[");
    names(p, n, inout w);
    w.write("]");
}

fn names(p: Parser, n: Word, inout w: Out) {
    let before = p.tree.paths.before(n);
    if before != NO_PATH {
        names(p, before, inout w);
        w.write(", ");
    }
    write(inout w, "\"{}\"", p.names.text(p.tree.paths.name(n)));
}

fn paths(p: Parser, list: Word, inout w: Out) {
    let l = p.tree.lists.row(list);
    all(inout w, l.len(), fn(inout w, i) path(p, l[i], inout w));
}

fn nodes(p: Parser, list: Word, inout w: Out) {
    let l = p.tree.lists.row(list);
    all(inout w, l.len(), fn(inout w, i) node(p, l[i], inout w));
}

fn maybe(p: Parser, n: Word, inout w: Out) { some(inout w, n, fn(inout w, n) node(p, n, inout w)); }

// The items from `first` on, as a module.
pub fn module(p: Parser, first: Word, inout w: Out) {
    w.write("Module { items: ");
    let items = p.tree.items[first..];
    all(inout w, items.len(), fn(inout w, i) item(p, items[i], inout w));
    write(inout w, ", next_expr_id: {} }}", p.tree.nodes.len());
}

fn item(p: Parser, it: Item, inout w: Out) {
    match it {
        Item::Trait(t) => {
            write(inout w, "Trait(TraitDef {{ name: \"{}\", public: {}, items: ", p.names.text(t.name), t.public);
            let items = p.tree.trait_items.row(t.items);
            all(inout w, items.len(), fn(inout w, i) match items[i] {
                TraitItem::Fn(f) => {
                    w.write("Fn(TraitFn { ");
                    signature(p, p.tree.fns[f], inout w);
                    write(inout w, ", body: ");
                    maybe(p, p.tree.fns[f].body, inout w);
                    write(inout w, ", line: {} }})", p.tree.fns[f].line);
                }
                TraitItem::Type(a) => {
                    write(inout w, "Type {{ name: \"{}\", line: {} }}", p.names.text(a.name), a.line);
                }
            });
            write(inout w, ", line: {} }})", t.line);
        }
        Item::Fn(f) => {
            w.write("Fn(");
            function(p, p.tree.fns[f], inout w);
            w.write(")");
        }
        Item::Extern(f) => {
            let f = p.tree.fns[f];
            write(inout w, "Extern(ExternFnDef {{ name: \"{}\", public: {}, params: ", p.names.text(f.name), f.public);
            nodes(p, f.params, inout w);
            w.write(", ret: ");
            maybe(p, f.ret, inout w);
            write(inout w, ", line: {} }})", f.line);
        }
        Item::Struct(t) => {
            w.write("Struct(StructDef { ");
            type_def(p, t, inout w);
            w.write(", fields: ");
            fields(p, t.parts, inout w);
            write(inout w, ", line: {} }})", t.line);
        }
        Item::Enum(t) => {
            w.write("Enum(EnumDef { ");
            type_def(p, t, inout w);
            w.write(", variants: ");
            let l = p.tree.variants.row(t.parts);
            all(inout w, l.len(), fn(inout w, i) {
                write(inout w, "Variant {{ name: \"{}\", kind: ", p.names.text(l[i].name));
                match l[i].parts {
                    Parts::Unit => w.write("Unit"),
                    Parts::Tuple(types) => { w.write("Tuple("); nodes(p, types, inout w); w.write(")"); }
                    Parts::Struct(f) => { w.write("Struct("); fields(p, f, inout w); w.write(")"); }
                }
                write(inout w, ", line: {} }}", l[i].line);
            });
            write(inout w, ", line: {} }})", t.line);
        }
        Item::Const(v) => {
            write(inout w, "Const(ConstDef {{ name: \"{}\", public: {}, ty: ", p.names.text(v.name), v.public);
            node(p, v.ty, inout w);
            w.write(", value: ");
            node(p, v.value, inout w);
            write(inout w, ", line: {} }})", v.line);
        }
        Item::Static(v) => {
            write(inout w, "Static(StaticDef {{ name: \"{}\", public: {}, mutable: {}, ty: ", p.names.text(v.name), v.public, v.mutable);
            node(p, v.ty, inout w);
            w.write(", init: ");
            maybe(p, v.value, inout w);
            write(inout w, ", line: {} }})", v.line);
        }
        Item::Impl(d) => {
            w.write("Impl(ImplDef { generics: ");
            generics(p, d.generics, inout w);
            w.write(", trait_: ");
            some(inout w, d.trait_, fn(inout w, n) path(p, n, inout w));
            w.write(", self_ty: ");
            node(p, d.self_ty, inout w);
            write(inout w, ", unsafe_: {}, assoc_types: ", d.unsafe_);
            let types = p.tree.assoc_types.row(d.assoc_types);
            all(inout w, types.len(), fn(inout w, i) {
                write(inout w, "AssocTypeDef {{ name: \"{}\", ty: ", p.names.text(types[i].name));
                node(p, types[i].ty, inout w);
                write(inout w, ", line: {} }}", types[i].line);
            });
            w.write(", methods: ");
            let methods = p.tree.lists.row(d.methods);
            all(inout w, methods.len(), fn(inout w, i) function(p, p.tree.fns[methods[i]], inout w));
            write(inout w, ", line: {} }})", d.line);
        }
        Item::Mod(name, public, line) => {
            write(inout w, "Mod {{ name: \"{}\", public: {}, line: {} }}", p.names.text(name), public, line);
        }
        Item::Use(n, line) => {
            w.write("Use { path: ");
            path(p, n, inout w);
            write(inout w, ", line: {} }}", line);
        }
    }
}

fn type_def(p: Parser, t: TypeDef, inout w: Out) {
    write(inout w, "name: \"{}\", public: {}, attrs: ", p.names.text(t.name), t.public);
    let derives = p.tree.lists.row(t.derives);
    all(inout w, derives.len(), fn(inout w, i) {
        let names = p.tree.lists.row(derives[i]);
        w.write("Derive(");
        all(inout w, names.len(), fn(inout w, i) write(inout w, "\"{}\"", p.names.text(names[i])));
        w.write(")");
    });
    w.write(", generics: ");
    generics(p, t.generics, inout w);
}

fn fields(p: Parser, list: Word, inout w: Out) {
    let l = p.tree.fields.row(list);
    all(inout w, l.len(), fn(inout w, i) {
        write(inout w, "FieldDef {{ name: \"{}\", public: {}, ty: ", p.names.text(l[i].name), l[i].public);
        node(p, l[i].ty, inout w);
        write(inout w, ", line: {} }}", l[i].line);
    });
}

fn function(p: Parser, f: FnDef, inout w: Out) {
    write(inout w, "FnDef {{ name: \"{}\", public: {}, test: {}, const_: {}, ", p.names.text(f.name), f.public, f.test, f.const_);
    rest(p, f, inout w);
    w.write(", body: ");
    node(p, f.body, inout w);
    write(inout w, ", line: {} }}", f.line);
}

// What a function and one of a trait have alike, with the name here.
fn signature(p: Parser, f: FnDef, inout w: Out) {
    write(inout w, "name: \"{}\", ", p.names.text(f.name));
    rest(p, f, inout w);
}

fn rest(p: Parser, f: FnDef, inout w: Out) {
    w.write("generics: ");
    generics(p, f.generics, inout w);
    w.write(", receiver: ");
    maybe(p, f.receiver, inout w);
    w.write(", params: ");
    nodes(p, f.params, inout w);
    w.write(", ret: ");
    maybe(p, f.ret, inout w);
    w.write(", returns_from: ");
    some(inout w, f.returns_from, fn(inout w, n) write(inout w, "\"{}\"", p.names.text(n)));
}

fn generics(p: Parser, g: Generics, inout w: Out) {
    w.write("Generics { params: ");
    let l = p.tree.generics.row(g.params);
    all(inout w, l.len(), fn(inout w, i) {
        write(inout w, "GenericParam {{ name: \"{}\", bounds: ", p.names.text(l[i].name));
        paths(p, l[i].bounds, inout w);
        w.write(", fn_bounds: ");
        let fns = p.tree.fn_bounds.row(l[i].fn_bounds);
        all(inout w, fns.len(), fn(inout w, i) fn_bound(p, fns[i], inout w));
        write(inout w, ", line: {} }}", l[i].line);
    });
    w.write(", wheres: ");
    let l = p.tree.wheres.row(g.wheres);
    all(inout w, l.len(), fn(inout w, i) {
        w.write("(");
        node(p, l[i].ty, inout w);
        w.write(", ");
        paths(p, l[i].bounds, inout w);
        w.write(")");
    });
    w.write(", fn_wheres: ");
    let l = p.tree.fn_wheres.row(g.fn_wheres);
    all(inout w, l.len(), fn(inout w, i) {
        w.write("(");
        node(p, l[i].ty, inout w);
        w.write(", ");
        fn_bound(p, l[i].bound, inout w);
        w.write(")");
    });
    w.write(" }");
}

fn fn_bound(p: Parser, f: FnBound, inout w: Out) {
    write(inout w, "FnBound {{ kind: {}, params: ", p.names.text(f.kind));
    let l = p.tree.bound_params.row(f.params);
    all(inout w, l.len(), fn(inout w, i) {
        write(inout w, "({}, ", mode(l[i].mode));
        node(p, l[i].ty, inout w);
        w.write(")");
    });
    w.write(", ret: ");
    maybe(p, f.ret, inout w);
    write(inout w, ", line: {} }}", f.line);
}

fn mode(m: Mode) -> String {
    String::of(match m {
        Mode::Let => "Let",
        Mode::Inout => "Inout",
        _ => "Sink",
    })
}

fn op(o: BinOp) -> String {
    String::of(match o {
        BinOp::Add => "Add",
        BinOp::Sub => "Sub",
        BinOp::Mul => "Mul",
        BinOp::Div => "Div",
        BinOp::Rem => "Rem",
        BinOp::Shl => "Shl",
        BinOp::Shr => "Shr",
        BinOp::Tmin => "Tmin",
        BinOp::Tmax => "Tmax",
        BinOp::Cmp => "Cmp",
        BinOp::Eq => "Eq",
        BinOp::Ne => "Ne",
        BinOp::Lt => "Lt",
        BinOp::Le => "Le",
        BinOp::Gt => "Gt",
        BinOp::Ge => "Ge",
        BinOp::LogAnd => "LogAnd",
        BinOp::LogOr => "LogOr",
    })
}

// A field whose value is a node, a path or a name.
fn at(p: Parser, name: [Tryte], n: Word, inout w: Out) {
    write(inout w, "{}: ", name);
    node(p, n, inout w);
}

fn node(p: Parser, n: Word, inout w: Out) {
    let Node { kind, line } = p.tree.nodes[n];
    // A binding's fields are not in a `kind`.
    match kind {
        Kind::Body(stmts, last) => {
            write(inout w, "Block {{ id: ExprId({}), stmts: ", n);
            let l = p.tree.stmts.row(stmts);
            all(inout w, l.len(), fn(inout w, i) stmt(p, l[i], inout w));
            w.write(", tail: ");
            maybe(p, last, inout w);
            write(inout w, ", line: {} }}", line);
            return;
        }
        Kind::Let(name, ty, init) | Kind::LetMut(name, ty, init) => {
            let mutable = match kind { Kind::LetMut(..) => true, _ => false };
            write(inout w, "Let {{ id: ExprId({}), name: \"{}\", mutable: {}, ty: ", n, p.names.text(name), mutable);
            maybe(p, ty, inout w);
            w.write(", init: ");
            maybe(p, init, inout w);
            write(inout w, ", line: {} }}", line);
            return;
        }
        Kind::Receiver(m) => {
            write(inout w, "Receiver {{ id: ExprId({}), mode: {}, mutable: {}, line: {} }}", n, mode(m), m == Mode::SinkMut, line);
            return;
        }
        Kind::Param(m, name, ty) => {
            write(inout w, "Param {{ id: ExprId({}), name: \"{}\", mode: {}, mutable: {}, ty: ", n, p.names.text(name), mode(m), m == Mode::SinkMut);
            node(p, ty, inout w);
            write(inout w, ", line: {} }}", line);
            return;
        }
        _ => {}
    }
    w.write(match kind {
        Kind::TyUnit | Kind::TyPath(_) | Kind::TyGeneric(..) | Kind::TyTuple(_)
        | Kind::TyArray(..) | Kind::TySlice(_) | Kind::TyPtr(..) => "TypeExpr",
        Kind::Wild | Kind::Bind(_) | Kind::PatBool(_) | Kind::PatInt(_) | Kind::PatRange(_)
        | Kind::PatPath(_) | Kind::PatTuple(..) | Kind::PatStruct(..) | Kind::PatElems(..)
        | Kind::Or(_) => "Pattern",
        _ => "Expr",
    });
    write(inout w, " {{ id: ExprId({}), kind: ", n);
    match kind {
        Kind::Unit | Kind::TyUnit => w.write("Unit"),
        Kind::Int(v) | Kind::PatInt(v) => write(inout w, "Int({})", v),
        Kind::Float(s) => write(inout w, "Float(\"{}\")", p.names.text(s)),
        Kind::Str(s) => write(inout w, "Str({})", Vec::of(p.names.text(s))),
        Kind::Char(c) => write(inout w, "Char({})", c),
        Kind::Bool(b) | Kind::PatBool(b) => write(inout w, "Bool({})", b),
        Kind::Path(n) | Kind::TyPath(n) | Kind::PatPath(n) => {
            w.write("Path(");
            path(p, n, inout w);
            w.write(")");
        }
        Kind::GenericPath(n, list) => {
            w.write("GenericPath { path: ");
            path(p, n, inout w);
            w.write(", args: ");
            let l = p.tree.segments.row(list);
            all(inout w, l.len(), fn(inout w, i) {
                write(inout w, "SegmentArgs {{ segment: {}, args: ", l[i].at);
                nodes(p, l[i].args, inout w);
                w.write(" }");
            });
            w.write(" }");
        }
        Kind::Tuple(l) | Kind::TyTuple(l) => { w.write("Tuple("); nodes(p, l, inout w); w.write(")"); }
        Kind::Array(l) => { w.write("Array("); nodes(p, l, inout w); w.write(")"); }
        Kind::Or(l) => { w.write("Or("); nodes(p, l, inout w); w.write(")"); }
        Kind::TupleField(e, i) => {
            at(p, "TupleField { expr", e, inout w);
            write(inout w, ", index: {} }}", i);
        }
        Kind::Try(e) => { w.write("Try("); node(p, e, inout w); w.write(")"); }
        Kind::IfLet(pat, e, blocks) => {
            at(p, "IfLet { pat", pat, inout w);
            at(p, ", scrutinee", e, inout w);
            let l = p.tree.lists.row(blocks);
            at(p, ", then", l[0], inout w);
            w.write(", otherwise: ");
            maybe(p, if l.len() > 1 { l[1] } else { NO }, inout w);
            w.write(" }");
        }
        Kind::WhileLet(pat, e, body) => {
            at(p, "WhileLet { pat", pat, inout w);
            at(p, ", scrutinee", e, inout w);
            at(p, ", body", body, inout w);
            w.write(" }");
        }
        Kind::Unary(o, e) => {
            write(inout w, "Unary {{ op: {}", match o {
                UnOp::Neg => "Neg",
                UnOp::Not => "Not",
                UnOp::Deref => "Deref",
            });
            at(p, ", expr", e, inout w);
            w.write(" }");
        }
        Kind::Binary(o, a, b) => {
            write(inout w, "Binary {{ op: {}", op(o));
            at(p, ", lhs", a, inout w);
            at(p, ", rhs", b, inout w);
            w.write(" }");
        }
        Kind::Assign(a, b) => {
            at(p, "Assign { op: None, target", a, inout w);
            at(p, ", value", b, inout w);
            w.write(" }");
        }
        Kind::AssignOp(o, a, b) => {
            write(inout w, "Assign {{ op: Some({})", op(o));
            at(p, ", target", a, inout w);
            at(p, ", value", b, inout w);
            w.write(" }");
        }
        Kind::Cast(e, ty) => {
            at(p, "Cast { expr", e, inout w);
            at(p, ", ty", ty, inout w);
            w.write(" }");
        }
        Kind::Call(f, list) => {
            at(p, "Call { callee", f, inout w);
            w.write(", args: ");
            args(p, list, inout w);
            w.write(" }");
        }
        Kind::MethodCall(e, name, list) => {
            at(p, "MethodCall { recv", e, inout w);
            write(inout w, ", name: \"{}\", args: ", p.names.text(name));
            args(p, list, inout w);
            w.write(" }");
        }
        Kind::Field(e, name) => {
            at(p, "Field { expr", e, inout w);
            write(inout w, ", name: \"{}\" }}", p.names.text(name));
        }
        Kind::Index(a, b) => {
            at(p, "Index { expr", a, inout w);
            at(p, ", index", b, inout w);
            w.write(" }");
        }
        Kind::Range(a, b) => {
            w.write("Range { lo: ");
            maybe(p, a, inout w);
            w.write(", hi: ");
            maybe(p, b, inout w);
            w.write(" }");
        }
        Kind::StructLit(n, list) => {
            w.write("StructLit { path: ");
            path(p, n, inout w);
            w.write(", fields: ");
            let l = p.tree.inits.row(list);
            all(inout w, l.len(), fn(inout w, i) {
                write(inout w, "FieldInit {{ name: \"{}\", value: ", p.names.text(l[i].name));
                node(p, l[i].value, inout w);
                write(inout w, ", line: {} }}", l[i].line);
            });
            w.write(" }");
        }
        Kind::Repeat(a, b) => {
            at(p, "Repeat { elem", a, inout w);
            at(p, ", count", b, inout w);
            w.write(" }");
        }
        Kind::If(links, otherwise) => {
            w.write("If { links: ");
            let l = p.tree.links.row(links);
            all(inout w, l.len(), fn(inout w, i) {
                at(p, "IfLink { cond", l[i].cond, inout w);
                at(p, ", then", l[i].then, inout w);
                write(inout w, ", line: {} }}", l[i].line);
            });
            w.write(", otherwise: ");
            maybe(p, otherwise, inout w);
            w.write(" }");
        }
        Kind::While(a, b) => {
            at(p, "While { cond", a, inout w);
            at(p, ", body", b, inout w);
            w.write(" }");
        }
        Kind::Loop(b) => { at(p, "Loop { body", b, inout w); w.write(" }"); }
        Kind::Closure(list, body) => {
            w.write("Closure { params: ");
            let l = p.tree.lists.row(list);
            all(inout w, l.len(), fn(inout w, i) closure_param(p, l[i], inout w));
            at(p, ", body", body, inout w);
            w.write(" }");
        }
        Kind::For(var, iter, body) => {
            // Its type is not written, and its line is the `for`'s.
            let Node { kind: of, line: its } = p.tree.nodes[var];
            if let Kind::Param(m, name, NO) = of {
                if its != line { w.write("another line: "); }
                write(inout w, "For {{ mode: {}, var: \"{}\", var_id: ExprId({})", mode(m), p.names.text(name), var);
            }
            at(p, ", iter", iter, inout w);
            at(p, ", body", body, inout w);
            w.write(" }");
        }
        Kind::Match(e, arms) => {
            at(p, "Match { scrutinee", e, inout w);
            w.write(", arms: ");
            let l = p.tree.arms.row(arms);
            all(inout w, l.len(), fn(inout w, i) {
                at(p, "Arm { pat", l[i].pat, inout w);
                w.write(", guard: ");
                maybe(p, l[i].guard, inout w);
                at(p, ", body", l[i].body, inout w);
                write(inout w, ", line: {} }}", l[i].line);
            });
            w.write(" }");
        }
        Kind::Block(b) => { w.write("Block("); node(p, b, inout w); w.write(")"); }
        Kind::Unsafe(b) => { w.write("Unsafe("); node(p, b, inout w); w.write(")"); }
        Kind::Return(e) => { w.write("Return("); maybe(p, e, inout w); w.write(")"); }
        Kind::Break => w.write("Break"),
        Kind::Continue => w.write("Continue"),
        Kind::TyGeneric(n, l) => {
            w.write("Generic(");
            path(p, n, inout w);
            w.write(", ");
            nodes(p, l, inout w);
            w.write(")");
        }
        Kind::TyArray(a, b) => {
            w.write("Array(");
            node(p, a, inout w);
            w.write(", ");
            node(p, b, inout w);
            w.write(")");
        }
        Kind::TySlice(t) => { w.write("Slice("); node(p, t, inout w); w.write(")"); }
        Kind::TyPtr(mutable, t) => {
            write(inout w, "Ptr {{ mutable: {}", mutable);
            at(p, ", to", t, inout w);
            w.write(" }");
        }
        Kind::Wild => w.write("Wild"),
        Kind::Bind(name) => write(inout w, "Bind(\"{}\")", p.names.text(name)),
        Kind::PatRange(i) => {
            write(inout w, "Range {{ lo: {}, hi: {} }}", p.tree.wide[i], p.tree.wide[i + 1]);
        }
        Kind::PatTuple(n, l, more) => {
            w.write("Tuple { path: ");
            path(p, n, inout w);
            w.write(", pats: ");
            nodes(p, l, inout w);
            write(inout w, ", rest: {} }}", more);
        }
        Kind::PatStruct(n, list, more) => {
            w.write("Struct { path: ");
            path(p, n, inout w);
            w.write(", fields: ");
            let l = p.tree.field_pats.row(list);
            all(inout w, l.len(), fn(inout w, i) {
                write(inout w, "FieldPat {{ name: \"{}\", pat: ", p.names.text(l[i].name));
                node(p, l[i].pat, inout w);
                write(inout w, ", line: {} }}", l[i].line);
            });
            write(inout w, ", rest: {} }}", more);
        }
        Kind::PatElems(l, more) => {
            w.write("Elems { pats: ");
            nodes(p, l, inout w);
            write(inout w, ", rest: {} }}", more);
        }
        Kind::Body(..) | Kind::Let(..) | Kind::LetMut(..) | Kind::Param(..) | Kind::Receiver(_) => {}
    }
    write(inout w, ", line: {} }}", line);
}

fn closure_param(p: Parser, n: Word, inout w: Out) {
    if let Kind::Param(m, name, ty) = p.tree.nodes[n].kind {
        write(inout w, "ClosureParam {{ id: ExprId({}), name: \"{}\", mode: ", n, p.names.text(name));
        if m == Mode::Unwritten { w.write("None"); } else { write(inout w, "Some({})", mode(m)); }
        write(inout w, ", mutable: {}, ty: ", m == Mode::SinkMut);
        maybe(p, ty, inout w);
        write(inout w, ", line: {} }}", p.tree.nodes[n].line);
    }
}

fn args(p: Parser, list: Word, inout w: Out) {
    let l = p.tree.args.row(list);
    all(inout w, l.len(), fn(inout w, i) {
        write(inout w, "Arg {{ inout: {}, expr: ", l[i].exclusive);
        node(p, l[i].expr, inout w);
        w.write(" }");
    });
}

fn stmt(p: Parser, s: Stmt, inout w: Out) {
    match s {
        Stmt::Let(n) => node(p, n, inout w),
        Stmt::LetPat(n) => {
            let l = p.tree.let_pats[n];
            at(p, "LetPat { pat", l.pat, inout w);
            w.write(", ty: ");
            maybe(p, l.ty, inout w);
            at(p, ", init", l.init, inout w);
            w.write(", otherwise: ");
            maybe(p, l.otherwise, inout w);
            write(inout w, ", line: {} }}", l.line);
        }
        Stmt::Expr(e) => { at(p, "Expr { expr", e, inout w); w.write(", semi: false }"); }
        Stmt::Semi(e) => { at(p, "Expr { expr", e, inout w); w.write(", semi: true }"); }
    }
}
