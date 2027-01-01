// A node's parts, and a walk over an expression or a block (walk.rs).

use syntax::Kind;
use syntax::NO;
use syntax::Stmt;
use syntax::Tree;

fn push(inout out: Vec[Word], n: Word) { if n != NO { out.push(n); } }

// Adds to `out` the expressions, blocks, types and `let`s that node `n`
// holds itself, in source order. A closure's parameters and a pattern
// hold none that count.
pub fn parts(tree: Tree, n: Word, inout out: Vec[Word]) {
    match tree.nodes[n].kind {
        Kind::Unit | Kind::Int(_) | Kind::Float(_) | Kind::Str(_) | Kind::Char(_)
        | Kind::Bool(_) | Kind::Path(_) | Kind::Break | Kind::Continue => {}
        Kind::GenericPath(_, args) => {
            for s in tree.segments.row(args) { out.append(tree.lists.row(s.args)); }
        }
        Kind::Tuple(list) | Kind::Array(list) | Kind::TyTuple(list) | Kind::TyGeneric(_, list) => {
            out.append(tree.lists.row(list));
        }
        Kind::Try(a) | Kind::TupleField(a, _) | Kind::Unary(_, a) | Kind::Field(a, _)
        | Kind::Loop(a) | Kind::Closure(_, a) | Kind::Block(a) | Kind::Unsafe(a)
        | Kind::Return(a) | Kind::TySlice(a) | Kind::TyPtr(_, a) => push(inout out, a),
        Kind::WhileLet(_, a, b) | Kind::Binary(_, a, b) | Kind::Assign(a, b)
        | Kind::AssignOp(_, a, b) | Kind::Cast(a, b) | Kind::Index(a, b) | Kind::Range(a, b)
        | Kind::Repeat(a, b) | Kind::While(a, b) | Kind::For(_, a, b) | Kind::Let(_, a, b)
        | Kind::LetMut(_, a, b) | Kind::TyArray(a, b) => {
            push(inout out, a);
            push(inout out, b);
        }
        Kind::IfLet(_, scrutinee, blocks) => {
            out.push(scrutinee);
            out.append(tree.lists.row(blocks));
        }
        Kind::Call(f, args) | Kind::MethodCall(f, _, args) => {
            out.push(f);
            for a in tree.args.row(args) { out.push(a.expr); }
        }
        Kind::StructLit(_, fields) => {
            for f in tree.inits.row(fields) { out.push(f.value); }
        }
        Kind::If(links, otherwise) => {
            for l in tree.links.row(links) {
                out.push(l.cond);
                out.push(l.then);
            }
            push(inout out, otherwise);
        }
        Kind::Match(scrutinee, arms) => {
            out.push(scrutinee);
            for a in tree.arms.row(arms) {
                push(inout out, a.guard);
                out.push(a.body);
            }
        }
        Kind::Body(stmts, last) => {
            for s in tree.stmts.row(stmts) {
                match s {
                    Stmt::Let(n) | Stmt::Expr(n) | Stmt::Semi(n) => out.push(n),
                    Stmt::LetPat(n) => {
                        let l = tree.let_pats[n];
                        push(inout out, l.ty);
                        out.push(l.init);
                        push(inout out, l.otherwise);
                    }
                }
            }
            push(inout out, last);
        }
        Kind::Param(..) | Kind::Receiver(_) | Kind::TyUnit | Kind::TyPath(_) | Kind::Wild
        | Kind::Bind(_) | Kind::PatBool(_) | Kind::PatInt(_) | Kind::PatRange(_)
        | Kind::PatPath(_) | Kind::PatTuple(..) | Kind::PatStruct(..) | Kind::PatElems(..)
        | Kind::Or(_) => {}
    }
}

// Every expression and `let` in a node, each before what it holds, in
// source order. It keeps its own stack: how deep an expression goes is
// limited, but not how long a block is.
pub struct Walk { work: Vec[Word], last: Word }

impl Walk {
    pub fn new(n: Word) -> Walk {
        let mut work: Vec[Word] = Vec::new();
        work.push(n);
        Walk { work: work, last: NO }
    }

    // The parts of the last one are looked up only now, so that who walks
    // may put another in its place.
    pub fn next(inout self, tree: Tree) -> Option[Word] {
        loop {
            if self.last != NO {
                let start = self.work.len();
                parts(tree, self.last, inout self.work);
                self.work[start..].reverse();
            }
            self.last = NO;
            let n = self.work.pop()?;
            match tree.nodes[n].kind {
                // Types hold only an array's length, which is not run.
                Kind::TyUnit | Kind::TyPath(_) | Kind::TyGeneric(..) | Kind::TyTuple(_)
                | Kind::TyArray(..) | Kind::TySlice(_) | Kind::TyPtr(..) => {}
                Kind::Body(..) => self.last = n,
                _ => { self.last = n; return Some(n); }
            }
        }
    }
}
