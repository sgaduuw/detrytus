// Constants and array lengths (check/item.rs, `eval_const` in consts.rs;
// docs/tryst.md section 6): which expressions may be one, and their
// values, all found before anything else is checked.

use checker::Checker;
use consts;
use consts::Const;
use consts::FALSE;
use consts::TRUE;
use front::defs::Def;
use front::fault::Fault;
use front::fault::refuse;
use front::known;
use front::load::Program;
use front::syntax::BinOp;
use front::syntax::Item;
use front::syntax::Kind;
use front::syntax::NO;
use front::syntax::UnOp;
use front::syntax::Value;
use front::walk::parts;
use table::FLOAT;
use table::WORD;

impl Checker {
    // Nothing in a type that is no constant's is read: it may have an array
    // whose length is that very constant.
    pub fn const_ty(inout self, p: Program, item: Word) -> Result[Word, Fault] {
        let c = value_of(p, item);
        if let Def::Prim(_) = self.defs.nodes[c.ty] { return self.ty(p, c.ty); }
        self.here = self.defs.item_mod[item];
        refuse(c.line, String::of(
            "a constant is a bool, a Trit, an integer or a Float: use a `static` for data"
        ))
    }

    // Computes a constant's value, of any but a `Float`, unless it has one.
    // The constants it names come before it, by a list: a chain of them may
    // be as long as the program.
    pub fn const_value(inout self, p: Program, item: Word) -> Result[(), Fault] {
        let mut work: Vec[Word] = Vec::new();
        work.push(item);
        while let Some(item) = work.last() {
            if let Const::Is(_) = self.consts[item] { work.pop(); continue; }
            let c = value_of(p, item);
            let ty = self.const_ty(p, item)?;
            self.here = self.defs.item_mod[item];
            if let Const::Unknown = self.consts[item] {
                self.consts[item] = Const::Waits;
                self.const_shape(p, c.value)?;
                let start = work.len();
                self.constants_in(p, c.value, inout work);
                for at in start..work.len() {
                    let again = work[at];
                    if let Const::Waits = self.consts[again] {
                        self.here = self.defs.item_mod[again];
                        let c = value_of(p, again);
                        return refuse(c.line, format("constant `{}` depends on itself", p.names.text(c.name)));
                    }
                }
                work[start..].reverse();
                continue;
            }
            self.expect(p, c.value, ty)?;
            self.consts[item] = Const::Is(self.eval(p, c.value)?);
        }
        Ok(())
    }

    // A `Float` constant is a float literal or its negation; its value is
    // that literal's.
    pub fn float_const(inout self, p: Program, item: Word) -> Result[(), Fault] {
        let c = value_of(p, item);
        self.here = self.defs.item_mod[item];
        self.const_shape(p, c.value)?;
        self.expect(p, c.value, FLOAT)?;
        let literal = match p.tree.nodes[c.value].kind {
            Kind::Float(_) => true,
            Kind::Unary(UnOp::Neg, x) => if let Kind::Float(_) = p.tree.nodes[x].kind { true } else { false },
            _ => false,
        };
        if literal { Ok(()) } else { refuse(p.tree.nodes[c.value].line, float_computed()) }
    }

    // Refuses an expression that cannot be constant, before its type is
    // looked for: an array's length is asked for while fields are still
    // being read, so a call, a struct literal or a static there must never
    // reach them.
    fn const_shape(self, p: Program, n: Word) -> Result[(), Fault] {
        match p.tree.nodes[n].kind {
            Kind::Int(_) | Kind::Char(_) | Kind::Bool(_) | Kind::Float(_) => Ok(()),
            Kind::Path(path) => match self.defs.nodes[n] {
                Def::Const(_) | Def::Trit(_) => Ok(()),
                _ => refuse(p.tree.nodes[n].line, format("`{}` is not a constant", p.tree.paths.text(p.names, path))),
            },
            Kind::Unary(UnOp::Neg | UnOp::Not, x) | Kind::Cast(x, _) => self.const_shape(p, x),
            Kind::Binary(_, a, b) => { self.const_shape(p, a)?; self.const_shape(p, b) }
            _ => refuse(p.tree.nodes[n].line, String::of("this is not a constant expression")),
        }
    }

    // The constants a constant expression or a type in it names. Not a
    // `Float`: it has no value here, and `eval` refuses the use.
    fn constants_in(self, p: Program, n: Word, inout out: Vec[Word]) {
        match p.tree.nodes[n].kind {
            Kind::Path(_) => if let Def::Const(c) = self.defs.nodes[n] {
                if self.defs.nodes[value_of(p, c).ty] != Def::Prim(known::FLOAT) { out.push(c); }
            },
            Kind::Unary(..) | Kind::Binary(..) | Kind::Cast(..) | Kind::TyGeneric(..) | Kind::TyTuple(_)
            | Kind::TyArray(..) | Kind::TySlice(_) | Kind::TyPtr(..) => {
                let mut inside: Vec[Word] = Vec::new();
                parts(p.tree, n, inout inside);
                for x in inside[..] { self.constants_in(p, x, inout out); }
            }
            _ => {}
        }
    }

    // The value of a constant expression whose types are known. What it names
    // has one.
    fn eval(self, p: Program, n: Word) -> Result[DWord, Fault] {
        let line = p.tree.nodes[n].line;
        if self.of[n] == FLOAT { return refuse(line, float_computed()); }
        Ok(match p.tree.nodes[n].kind {
            Kind::Int(v) => v,
            Kind::Char(c) => c as DWord,
            Kind::Bool(b) => if b { TRUE } else { FALSE },
            Kind::Path(_) => match self.defs.nodes[n] {
                Def::Const(c) => if let Const::Is(v) = self.consts[c] { v } else { panic("no value yet") },
                Def::Trit(t) => t as DWord,
                _ => panic("not a constant"),
            },
            // A bool is 1 or -1, so not is negation.
            Kind::Unary(_, x) => -self.eval(p, x)?,
            // A raw pointer is its address: `0 as *mut Word`.
            Kind::Cast(x, _) => consts::wrap(self.eval(p, x)?, self.types.of(self.of[n])),
            Kind::Binary(op, a, b) => {
                let of = self.types.of(self.of[a]);
                let a = self.eval(p, a)?;
                // A skipped side is not looked at, as at run time.
                if op == BinOp::LogAnd && a == FALSE || op == BinOp::LogOr && a == TRUE { return Ok(a); }
                let b = self.eval(p, b)?;
                let Some(v) = consts::binary(op, a, b, of) else {
                    return refuse(line, String::of("division by zero in a constant"));
                };
                v
            }
            _ => panic("not in a constant"),
        })
    }

    // An array's length or a repeat's count: a `Word`, not negative.
    pub fn length(inout self, p: Program, n: Word) -> Result[Word, Fault] {
        self.const_shape(p, n)?;
        self.expect(p, n, WORD)?;
        let v = self.eval(p, n)?;
        if v >= 0 { return Ok(v as Word); }
        refuse(p.tree.nodes[n].line, format("an array length cannot be negative, and this is {}", v))
    }
}

fn value_of(p: Program, item: Word) -> Value {
    let Item::Const(v) = p.tree.items[item] else { panic("not a const") };
    v
}

fn float_computed() -> String {
    String::of("computing a `Float` in a constant is not supported in stage 1: write a float literal")
}
