//! The builtins that move values through raw pointers (docs/tryst.md
//! section 30): their parameters, their checks, and what they may not
//! move. Lowering reads the same table (crate::lower::memory).

use super::*;

/// A memory builtin's parameters, by name; `None` for any other builtin.
/// The first is the pointer whose pointee is `T`.
pub(crate) fn parameters(b: &str) -> Option<&'static [&'static str]> {
    Some(match b {
        "take" | "size" => &["p"],
        "put" => &["p", "v"],
        "copy" => &["to", "from", "n"],
        "slice" => &["p", "n"],
        _ => return None,
    })
}

/// The builtin a call names and its `T`, as the checker saw it, if it is
/// one of these. `T` is `!` where the pointer is never reached.
pub(crate) fn called<'a>(
    t: &'a Typed,
    callee: &Expr,
    args: &[Arg],
) -> Option<(&'static str, &'a Ty)> {
    let Some(Def::Builtin(b)) = t.program.uses.get(&callee.id) else { return None };
    parameters(b)?;
    Some((
        b,
        match &t.types[&args[0].expr.id] {
            Ty::Ptr(_, of) => of,
            never => never,
        },
    ))
}

/// Why `who`, which moves a `ty` with builtin `b`, is refused, if it is:
/// what the exclusivity check knows of a borrow is where its holder is,
/// and it does not follow one through a pointer.
pub(crate) fn refused_move(t: &Typed, who: &str, b: &str, ty: &Ty) -> Option<String> {
    (matches!(b, "take" | "put" | "copy") && t.holds_borrow(ty)).then(|| {
        format!(
            "{who} cannot move a `{}`: it holds a borrow, which nothing checks once it goes through a pointer (section 30)",
            crate::types::name(ty, &t.program)
        )
    })
}

impl Checker<'_> {
    /// A call of the memory builtin `b`, whose parameters are `params`.
    pub(super) fn memory(
        &mut self,
        (b, shown): (&str, &str),
        params: &[&str],
        args: &[Arg],
        line: usize,
    ) -> R<Ty> {
        self.need_unsafe(line, format!("`{shown}`"))?;
        if args.len() != params.len() {
            let n = params.len();
            let s = if n == 1 { "" } else { "s" };
            return self.err(
                line,
                format!("`{shown}` takes {n} argument{s}, but {} are given", args.len()),
            );
        }
        let of = self.pointer(shown, params[0], matches!(b, "put" | "copy"), &args[0].expr)?;
        match b {
            "put" => {
                self.expect(&args[1].expr, &of)?;
                self.no_move_by_index(&args[1].expr)?;
            }
            "copy" => {
                let from = self.pointer(shown, params[1], false, &args[1].expr)?;
                let ptr = |t: &Ty| Ty::Ptr(false, Box::new(t.clone()));
                if from != Ty::Never && of != Ty::Never {
                    self.coerce(&ptr(&from), &ptr(&of), args[1].expr.line)?;
                }
                self.expect(&args[2].expr, &Ty::Word)?;
            }
            "slice" => {
                self.expect(&args[1].expr, &Ty::Word)?;
            }
            _ => {}
        }
        Ok(match b {
            _ if of == Ty::Never => Ty::Never,
            "take" => of,
            "size" => Ty::Word,
            "slice" => Ty::Slice(Box::new(of)),
            _ => Ty::Unit,
        })
    }

    /// What the argument `e`, for the pointer `name`, points at.
    fn pointer(&mut self, shown: &str, name: &str, mutable: bool, e: &Expr) -> R<Ty> {
        match self.expr(e, None)? {
            Ty::Never => Ok(Ty::Never),
            Ty::Ptr(m, of) if m == mutable => Ok(*of),
            other => {
                let kind = if mutable { "mut" } else { "const" };
                self.err(
                    e.line,
                    format!(
                        "`{shown}` takes `{name}` as a `*{kind} T`, not `{}`",
                        self.show(&other)
                    ),
                )
            }
        }
    }
}
