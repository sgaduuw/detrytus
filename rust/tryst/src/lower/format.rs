//! `format`, `write` and the print forms (docs/tryst.md section 31): the
//! values, then the calls the checker settled (crate::check::format).

use super::{Loc, Lower, R, Reg};
use crate::check::Callee;
use crate::check::format::Step;
use crate::consts::{FALSE, TRUE};
use crate::syntax::*;

impl Lower<'_, '_> {
    /// The use `e` of a form; `dest` is where `format`'s `String` goes.
    #[inline(never)]
    pub(super) fn format(&mut self, e: &Expr, args: &[Arg], dest: Option<&Loc>) -> R<Vec<Reg>> {
        let t = self.t;
        let form = &t.forms[&e.id];
        let mut values = Vec::with_capacity(args.len());
        // The format is first, or after the writer the form is given.
        let format = usize::from(form.start.is_none());
        for (i, a) in args.iter().enumerate() {
            let mode = if a.inout { Mode::Inout } else { Mode::Let };
            values.push(if i == format {
                Vec::new()
            } else {
                self.arg(mode, &self.ty(&a.expr), &a.expr, false)?
            });
        }
        let writer = match &form.start {
            Some(start) => {
                let (sym, sig) = self.instance(start)?;
                let to = match dest {
                    Some(d) => self.address_of(d),
                    None => {
                        let slot = self.allocate(&sig.ret);
                        self.address_of(&slot)
                    }
                };
                self.finish_call(&sym, &sig.ret, &[vec![to]], Some(to));
                vec![to]
            }
            None => values[0].clone(),
        };
        for (step, callee) in &form.steps {
            let words = match step {
                Step::Text(s) => {
                    let label = self.m.data.string(s);
                    let (addr, len) = (self.vreg(), self.int(s.len() as i128));
                    self.emit(format!("la    {addr}, {label}"));
                    vec![writer.clone(), vec![addr, len]]
                }
                Step::Slice(i) => vec![writer.clone(), values[*i].clone()],
                Step::Value(i) => vec![values[*i].clone(), writer.clone()],
                Step::Padded(i, w) => {
                    let width = self.int(i128::from(w.width));
                    let zeros = self.int(if w.zeros { TRUE } else { FALSE });
                    vec![values[*i].clone(), vec![width], vec![zeros], writer.clone()]
                }
            };
            self.call_library(callee, &words)?;
        }
        if let Some(end) = &form.end {
            self.call_library(end, std::slice::from_ref(&writer))?;
        }
        Ok(if dest.is_some() { writer } else { Vec::new() })
    }

    fn call_library(&mut self, callee: &Callee, words: &[Vec<Reg>]) -> R<()> {
        let (sym, sig) = self.instance(callee)?;
        self.finish_call(&sym, &sig.ret, words, None);
        Ok(())
    }
}
