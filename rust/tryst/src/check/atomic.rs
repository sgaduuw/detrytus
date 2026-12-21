//! The atomic builtins and the ordered load and store (docs/tryst.md
//! section 22): their signatures, the `Order`s each takes, and their
//! checks. Lowering reads the same tables (crate::lower::atomic).

use super::*;

/// `Order`'s variants, in the prelude's order: an `OrderArg::Variant`
/// and an instance's `orders` are indices into this.
pub(crate) const ORDERS: [&str; 5] = ["Relaxed", "Acquire", "Release", "AcqRel", "SeqCst"];

/// An atomic builtin's parameters, by name, and its result; `None` for
/// any other builtin. `p` is first and the `Order` `o` last.
pub(crate) fn signature(b: &str) -> Option<(&'static [&'static str], Ty)> {
    Some(match b {
        "lr" | "load" => (&["p", "o"], Ty::Word),
        "store" => (&["p", "w", "o"], Ty::Unit),
        "sc" => (&["p", "w", "o"], Ty::Trit),
        "amoswap" | "amoadd" | "amomin" | "amomax" => (&["p", "w", "o"], Ty::Word),
        "amotlut" => (&["p", "w", "table", "o"], Ty::Word),
        "cas" => (&["p", "expect", "new", "o"], Ty::Word),
        _ => return None,
    })
}

/// Why builtin `b` cannot take `Order` variant `v`, if it cannot: a
/// plain load releases nothing and a plain store acquires nothing, so
/// each takes only the orderings that have a meaning for it. The
/// read-modify-writes take every one (isa.md 7.9).
pub(crate) fn refused_order(b: &str, v: usize) -> Option<String> {
    let allowed = match b {
        "load" => "Relaxed, Acquire or SeqCst",
        "store" => "Relaxed, Release or SeqCst",
        _ => return None,
    };
    (!allowed.contains(ORDERS[v]))
        .then(|| format!("`builtin::{b}` cannot take `Order::{}`: a {b} is {allowed}", ORDERS[v]))
}

impl Checker<'_> {
    /// A call of the atomic builtin `b`, whose parameters and result are
    /// `params` and `ret` (`signature`).
    pub(super) fn atomic(
        &mut self,
        (b, shown): (&str, &str),
        (params, ret): (&[&str], Ty),
        args: &[Arg],
        line: usize,
    ) -> R<Ty> {
        self.need_unsafe(line, format!("`{shown}`"))?;
        if args.len() != params.len() {
            return self.err(
                line,
                format!("`{shown}` takes {} arguments, but {} are given", params.len(), args.len()),
            );
        }
        let word = Ty::Ptr(true, Box::new(Ty::Word));
        let p = &args[0].expr;
        let got = self.expr(p, Some(&word))?;
        if got != word && got != Ty::Never {
            return self.err(
                p.line,
                format!(
                    "`{shown}` takes `p` as a `*mut Word`, not `{}`: atomics act on words (section 22)",
                    self.show(&got)
                ),
            );
        }
        let last = params.len() - 1;
        for (name, a) in params[1..last].iter().zip(&args[1..last]) {
            self.expect(&a.expr, &Ty::Word)?;
            if *name == "table" {
                let v = self.const_eval(&a.expr)?;
                if v.abs() > TABLE_MAX {
                    return self.err(
                        a.expr.line,
                        format!(
                            "`{shown}` takes a nine-trit table, from {} to {TABLE_MAX} (isa.md 7.5), not {v}",
                            -TABLE_MAX
                        ),
                    );
                }
            }
        }
        let o = &args[last].expr;
        let order = self.order.expect("the prelude declares `Order`");
        self.expect(o, &Ty::Adt(order, Vec::new()))?;
        // A parameter's value is known only at each instance, where
        // lowering's instances hold it to the same rule.
        if let OrderArg::Variant(v) = self.constant_order(shown, params[last], o)?
            && let Some(why) = refused_order(b, v)
        {
            return self.err(o.line, why);
        }
        Ok(ret)
    }
}
