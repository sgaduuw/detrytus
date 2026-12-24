//! The builtins that move values through raw pointers (docs/tryst.md
//! section 30; check::memory::parameters).

use super::{Loc, Lower, R, Reg, width};
use crate::check::memory::called;
use crate::syntax::*;
use crate::types::Ty;

impl Lower<'_, '_> {
    /// `callee(args)`, a memory builtin; `dest` is where an aggregate it
    /// takes goes.
    pub(super) fn memory_builtin(
        &mut self,
        callee: &Expr,
        args: &[Arg],
        dest: Option<&Loc>,
    ) -> R<Vec<Reg>> {
        let (b, of) = called(self.t, callee, args).expect("a memory builtin");
        let ty = self.mono(of);
        let p = self.value_as(&args[0].expr, &Ty::Word)?[0];
        if ty == Ty::Never {
            // The pointer is never reached, and so neither is the rest.
            return Ok(Vec::new());
        }
        let at = Loc::Mem(p, 0);
        match b {
            "take" => match dest {
                Some(d) => {
                    self.copy(d, &at, &ty);
                    Ok(vec![self.address_of(d)])
                }
                None => Ok(self.read(&at, &ty)),
            },
            "put" => {
                // Worked out before the store: it may read what is there.
                let v = self.value_as(&args[1].expr, &ty)?;
                match width(self.t, &ty) {
                    Some(_) => self.write(&at, &ty, &v),
                    None => self.copy(&at, &Loc::Mem(v[0], 0), &ty),
                }
                Ok(Vec::new())
            }
            "copy" => {
                let from = self.value_as(&args[1].expr, &Ty::Word)?[0];
                let n = self.value_as(&args[2].expr, &Ty::Word)?[0];
                self.move_values(p, from, n, &ty);
                Ok(Vec::new())
            }
            "size" => Ok(vec![self.int(i128::from(self.t.layout(&ty).size))]),
            _ => {
                let n = self.value_as(&args[1].expr, &Ty::Word)?[0];
                Ok(vec![p, n])
            }
        }
    }

    /// Moves `n` values of `ty` from `from` to `to`, which may overlap.
    fn move_values(&mut self, to: Reg, from: Reg, n: Reg, ty: &Ty) {
        let layout = self.t.layout(ty);
        if layout.size == 0 {
            return;
        }
        // As `copy`: `tmove` counts from a value's first tryte.
        let first = if layout.word_aligned { -1 } else { 0 };
        let (d, s, trytes) = (self.vreg(), self.vreg(), self.vreg());
        let size = self.int(i128::from(layout.size));
        self.emit(format!("addi  {d}, {to}, {first}"));
        self.emit(format!("addi  {s}, {from}, {first}"));
        self.emit(format!("mul   {trytes}, {n}, {size}"));
        self.emit(format!("tmove {d}, {s}, {trytes}"));
    }
}
