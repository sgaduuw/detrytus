//! The atomic builtins and the ordered load and store (docs/tryst.md
//! section 22): each `Order` as an atomic's suffix (isa.md 7.9), and as
//! the fences around a plain load or store (detrytus#116's mapping).

use super::{Lower, R, Reg, mono};
use crate::check::atomic::ORDERS;
use crate::syntax::*;
use crate::types::Ty;

/// The suffix each `Order` gives an atomic, by its index in `ORDERS`:
/// Relaxed none, Acquire `.aq`, Release `.rl`, AcqRel and SeqCst `.aqrl`.
const SUFFIX: [&str; 5] = ["", ".aq", ".rl", ".aqrl", ".aqrl"];

impl Lower<'_, '_> {
    /// `builtin::b(args)`, `b` an atomic or the ordered load or store
    /// (check::atomic::signature): `p` first, the `Order` last.
    pub(super) fn atomic(&mut self, b: &str, args: &[Arg]) -> R<Vec<Reg>> {
        let (o, rest) = args.split_last().expect("an atomic takes its Order last");
        let inst = self.inst.as_ref().expect("only the program's functions use atomics");
        let v = mono::order_of(self.t, inst, &o.expr)?;
        let (order, sfx) = (ORDERS[v], SUFFIX[v]);
        let mut vals = Vec::new();
        let mut table = None;
        for (i, a) in rest.iter().enumerate() {
            if b == "amotlut" && i == 2 {
                table = Some(self.const_arg(&a.expr)?);
            } else {
                // `p` and every operand are one word.
                vals.push(self.value_as(&a.expr, &Ty::Word)?[0]);
            }
        }
        let p = vals[0];
        let r = self.vreg();
        match b {
            "load" => {
                if order == "SeqCst" {
                    self.emit("fence rw, rw");
                }
                self.emit(format!("lw    {r}, 0({p})"));
                if order == "Acquire" || order == "SeqCst" {
                    self.emit("fence r, rw");
                }
            }
            "store" => {
                if order == "Release" || order == "SeqCst" {
                    self.emit("fence rw, w");
                }
                self.emit(format!("sw    {}, 0({p})", vals[1]));
                if order == "SeqCst" {
                    self.emit("fence rw, rw");
                }
                return Ok(Vec::new());
            }
            "lr" => self.emit(format!("lr{sfx} {r}, ({p})")),
            "cas" => {
                // `cas` reads the word it expects from rd (isa.md 7.9).
                self.emit(format!("mv    {r}, {}", vals[1]));
                self.emit(format!("cas{sfx} {r}, {}, ({p})", vals[2]));
            }
            "amotlut" => {
                let table = table.expect("amotlut's table");
                self.emit(format!("amotlut{sfx} {r}, {}, ({p}), {table}", vals[1]));
            }
            _ => self.emit(format!("{b}{sfx} {r}, {}, ({p})", vals[1])),
        }
        Ok(vec![r])
    }
}
