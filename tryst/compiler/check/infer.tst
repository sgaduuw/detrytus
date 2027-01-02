// Type arguments that one use of a generic item leaves to the checker
// (check/infer.rs, docs/tryst.md section 13): each is a `Var`, and making
// two types one says what it is. They last for one use.

use checker::Checker;
use front::load::Program;
use front::syntax::NO;
use table::NEVER;
use table::Type;

impl Checker {
    // A new variable for each of `item`'s own parameters. Those of its
    // methods stay themselves.
    pub fn open(inout self, item: Word) -> Vec[Word] {
        let mut args: Vec[Word] = Vec::new();
        for i in 0..self.count(item) {
            args.push(if self.defs.params[self.params[item].first + i].method == NO {
                self.vars.push(NO);
                self.types.id(Type::Var(self.vars.len() - 1))
            } else {
                self.types.id(Type::Param(item, i))
            });
        }
        args
    }

    // `ty` with what every variable is known to be put in, and projections
    // of known types too.
    pub fn resolved(inout self, p: Program, ty: Word) -> Word {
        let ty = self.filled(ty);
        self.normalize(p, ty)
    }

    fn filled(inout self, ty: Word) -> Word {
        if !self.types.facts(ty).vars { return ty; }
        if let Type::Var(v) = self.types.of(ty) {
            return if self.vars[v] == NO { ty } else { self.filled(self.vars[v]) };
        }
        let mut parts = self.types.parts(ty);
        for i in 0..parts.len() {
            let part = self.filled(parts[i]);
            parts[i] = part;
        }
        self.types.with(ty, parts[..])
    }

    // Makes `a` and `b` one type; false when they cannot be. `Never` fits
    // any type and says nothing of it.
    pub fn unify(inout self, p: Program, a: Word, b: Word) -> bool {
        let (a, b) = (self.resolved(p, a), self.resolved(p, b));
        if a == b || a == NEVER || b == NEVER { return true; }
        let alike = match (self.types.of(a), self.types.of(b)) {
            (Type::Var(v), _) => return self.bind(v, a, b),
            (_, Type::Var(v)) => return self.bind(v, b, a),
            (Type::Array(_, n), Type::Array(_, m)) => n == m,
            (Type::Slice(_), Type::Slice(_)) | (Type::Tuple(_), Type::Tuple(_)) => true,
            (Type::Ptr(m, _), Type::Ptr(n, _)) => m == n,
            (Type::Adt(i, _), Type::Adt(j, _)) => i == j,
            (Type::Assoc(_, t, i), Type::Assoc(_, u, j)) => t == u && i == j,
            _ => false,
        };
        let (x, y) = (self.types.parts(a), self.types.parts(b));
        if !alike || x.len() != y.len() { return false; }
        for i in 0..x.len() {
            if !self.unify(p, x[i], y[i]) { return false; }
        }
        true
    }

    // No type holds itself.
    fn bind(inout self, v: Word, var: Word, ty: Word) -> bool {
        if self.types.any(ty, fn(t) t == var) { return false; }
        self.vars[v] = ty;
        true
    }
}
