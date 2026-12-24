//! Closures (docs/tryst.md section 24, abi.md 2.6): a closure's value,
//! made where it is written, which keeps what it captures; and a call of
//! a value, which runs a closure's code, instanced per closure type, or a
//! function passed as one, called directly. Nothing is boxed and nothing
//! is called through a pointer: a value's type says what its call runs.

use super::{Loc, Lower, R, Reg, mono, width};
use crate::flow::When;
use crate::syntax::*;
use crate::types::{Capture, CaptureMode, ClosureId, Ty};

/// Whether a closure keeps capture `k`, as `field`, by its place's address
/// rather than as a value (abi.md 2.6): a borrow, unless of a slice,
/// which is kept as itself.
pub(super) fn held_by_address(k: &Capture, field: &Ty) -> bool {
    matches!(k.mode, CaptureMode::Let | CaptureMode::Inout) && !matches!(field, Ty::Slice(_))
}

impl Lower<'_, '_> {
    /// Makes the value of closure `c` at type arguments `args` at `base +
    /// off`: each capture's value copied or moved in, or its place's
    /// address. Where a capture lives here (a local, a parameter, or what
    /// an enclosing closure keeps) is in `locals`, and `addressed` gave a
    /// borrowed one an address.
    pub(super) fn closure_at(&mut self, base: Reg, off: i128, c: ClosureId, args: &[Ty]) {
        let (offsets, _) = self.t.closure_layout(c, args);
        let fields = self.t.closure_fields(c, args);
        let captures = &self.t.adts.closures[c.0 as usize].captures;
        for ((k, at), field) in captures.iter().zip(offsets).zip(fields) {
            let dst = Loc::Mem(base, off + i128::from(at));
            let src = self.locals[&k.place].clone();
            if held_by_address(k, &field) {
                let a = self.address_of(&src);
                self.write(&dst, &field, &[a]);
            } else if width(self.t, &field).is_some() {
                let v = self.read(&src, &field);
                self.write(&dst, &field, &v);
            } else {
                self.copy(&dst, &src, &field);
            }
        }
    }

    /// The call `e` of a value, `callee`, with `args` (section 24): a
    /// closure's code, given the address of the closure's value first, or
    /// a function passed as one, called as it is; `dest` is where an
    /// aggregate result goes (abi.md 2.3).
    pub(super) fn value_call(
        &mut self,
        e: &Expr,
        callee: &Expr,
        args: &[Arg],
        dest: Option<&Loc>,
    ) -> R<Vec<Reg>> {
        let ty = self.ty(callee);
        let Some(inst) = mono::value_callee(self.t, &ty) else {
            // A callee that never finishes: nothing is called.
            self.value(callee)?;
            return Ok(Vec::new());
        };
        let sym = mono::symbol(self.t, &inst);
        let sig = mono::sig(self.t, &inst);
        let mut words = Vec::with_capacity(args.len() + 2);
        if let Ty::Closure(..) = ty {
            // Its place, or a temporary: the code only reads its words.
            let (b, o) = self.memory(callee)?;
            words.push(vec![self.address_of(&Loc::Mem(b, o))]);
        } else {
            // A function keeps nothing, but what names it still runs.
            self.value(callee)?;
        }
        let recv = sig.receiver.zip(mono::receiver(self.t, &inst)).map(|((m, _), t)| (m, t));
        let params = recv.into_iter().chain(sig.params.iter().map(|p| (p.mode, p.ty.clone())));
        // A function's `let` parameter may stand for a bound's `sink` one of
        // a `Copy` type: the call copies the argument, as the bound says.
        let said: Vec<Mode> = self.t.value_calls[&e.id].params.iter().map(|(m, _)| *m).collect();
        for (((mode, ty), said), a) in params.collect::<Vec<_>>().iter().zip(said).zip(args) {
            let mode = if said == Mode::Sink { said } else { *mode };
            words.push(self.arg(mode, ty, &a.expr, false)?);
        }
        let dest = self.result_address(dest, &mut words);
        let v = self.finish_call(&sym, &sig.ret, &words, dest);
        // A call of an `FnOnce` value has used it up.
        self.drops(callee.id, When::Moved);
        Ok(v)
    }
}
