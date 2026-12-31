//! `?`, `if let`, `while let` and `let .. else` in the checker
//! (docs/tryst.md section 18): what `?` takes and gives, and the pattern
//! forms of `if`, `while` and `let`, which are a `match` with one pattern
//! and the same rules.

use super::*;

/// What `?` asks of a value: the prelude's `Option` or `Result`, and the
/// type of the value it gives.
enum Asked {
    Option(Ty),
    Result(Ty, Ty),
}

impl Checker<'_> {
    /// `ty` as an `Option[T]` or a `Result[T, E]` of the prelude's.
    fn asked(&self, ty: &Ty) -> Option<Asked> {
        match ty {
            Ty::Adt(id, args) if Some(*id) == self.option => Some(Asked::Option(args[0].clone())),
            Ty::Adt(id, args) if Some(*id) == self.result => {
                Some(Asked::Result(args[0].clone(), args[1].clone()))
            }
            _ => None,
        }
    }

    /// `x?`: the `Some` or `Ok` value of `x`, whose `None` or `Err`
    /// returns from the function at once, so the function must return the
    /// same kind, and a `Result` of the same error type (no conversion).
    pub(super) fn try_expr(&mut self, x: &Expr, want: Option<&Ty>, line: usize) -> R<Ty> {
        let Some(ret) = self.body.ret.clone() else {
            return self.err(line, "`?` outside a function");
        };
        // The value expected of `x?` says what `x` gives, as a hint.
        let hint = match (self.asked(&ret), want) {
            (Some(Asked::Option(_)), Some(w)) => {
                Some(self.prelude_ty(self.option, vec![w.clone()]))
            }
            (Some(Asked::Result(_, e)), Some(w)) => {
                Some(self.prelude_ty(self.result, vec![w.clone(), e]))
            }
            _ => None,
        };
        let got = self.expr(x, hint.as_ref())?;
        if got == Ty::Never {
            return Ok(Ty::Never);
        }
        let shown = self.show(&got);
        let (article, kind) = match (self.asked(&got), self.asked(&ret)) {
            (Some(Asked::Option(t)), Some(Asked::Option(_))) => return self.taken(x, t),
            (Some(Asked::Result(t, e)), Some(Asked::Result(_, f))) if e == f => {
                return self.taken(x, t);
            }
            (Some(Asked::Result(..)), Some(Asked::Result(..))) => {
                return self.err(
                    line,
                    format!(
                        "`?` needs the same error type: this is a `{shown}`, and the function returns `{}` (there is no conversion)",
                        self.show(&ret)
                    ),
                );
            }
            (None, _) => {
                return self
                    .err(line, format!("`?` takes an `Option` or a `Result`, not `{shown}`"));
            }
            (Some(Asked::Option(_)), _) => ("an", "an `Option`"),
            (Some(Asked::Result(..)), _) => ("a", "a `Result`"),
        };
        if self.in_test() {
            return self.err(
                line,
                "`?` cannot be used in a test, which has no result to return: match on the value, or `unwrap` it",
            );
        }
        self.err(
            line,
            format!(
                "`?` on {article} `{shown}` needs a function that returns {kind}, and this one returns `{}`",
                self.show(&ret)
            ),
        )
    }

    /// The value `x?` gives, `t`: `?` takes `x`'s value, so it moves, and
    /// not out of an element (R33).
    fn taken(&self, x: &Expr, t: Ty) -> R<Ty> {
        self.no_move_by_index(x)?;
        Ok(t)
    }

    /// An instance of the prelude's `Option` or `Result`.
    fn prelude_ty(&self, item: Option<ItemId>, args: Vec<Ty>) -> Ty {
        Ty::Adt(item.expect("the prelude declares Option and Result"), args)
    }

    /// Whether the item being checked is a test function (section 11).
    fn in_test(&self) -> bool {
        self.body.item.is_some_and(|id| matches!(&self.p.items[id.0].1, Item::Fn(f) if f.test))
    }

    /// `if let P = e { .. } else { .. }`: a `match` on `e` with `P` and a
    /// wildcard. Without an `else` its block gives `()`.
    pub(super) fn if_let(
        &mut self,
        pat: &Pattern,
        scrutinee: &Expr,
        then: &Block,
        otherwise: Option<&Block>,
        want: Option<&Ty>,
    ) -> R<Ty> {
        let st = self.expr(scrutinee, None)?;
        let hold = self.hold(scrutinee);
        self.pattern(pat, &st, hold)?;
        let Some(b) = otherwise else {
            let t = self.block(then, Some(&Ty::Unit))?;
            self.coerce(&t, &Ty::Unit, then.line)?;
            return Ok(Ty::Unit);
        };
        let mut acc = None;
        let t = self.block(then, want)?;
        self.join(&mut acc, t, then.line)?;
        let t = self.block(b, acc.as_ref().or(want))?;
        self.join(&mut acc, t, b.line)?;
        Ok(acc.unwrap_or(Ty::Never))
    }

    /// `while let P = e { .. }`: its block runs while `e` matches `P`. The
    /// scrutinee is a `while`'s condition, so a `break` with no loop of its
    /// own inside it is refused.
    pub(super) fn while_let(&mut self, pat: &Pattern, scrutinee: &Expr, body: &Block) -> R<Ty> {
        self.body.while_conds.push(self.body.loops.len());
        let st = self.expr(scrutinee, None);
        self.body.while_conds.pop();
        let st = st?;
        let hold = self.hold(scrutinee);
        self.pattern(pat, &st, hold)?;
        self.loop_body(body)?;
        Ok(Ty::Unit)
    }

    /// The `else` block of `let P = e else { .. };`. What follows the `let`
    /// uses the names of `P`, so the block may not get there.
    pub(super) fn let_else(&mut self, otherwise: &Expr) -> R<()> {
        if self.expr(otherwise, None)? == Ty::Never {
            return Ok(());
        }
        self.err(
            otherwise.line,
            "the `else` block of a `let` may not reach its end: leave it by `return`, `break` or `continue`, or call `panic`",
        )
    }
}
