//! A build without checks (docs/tryst.md section 9): its debug asserts,
//! once every check has passed on them, taken out of the program before
//! it is lowered, so that nothing of them reaches the output: no code,
//! no data, no callee made or kept for them, no local given a home in
//! memory by an `inout` in one.

use crate::check::Typed;
use crate::resolve::Def;
use crate::syntax::*;
use crate::walk::walk_body_mut;

/// Each call of `debug_assert` or `debug_assert_eq` in `t` becomes `()`,
/// the type the checker gave the call. A program's own function of that
/// name hides the built-in one, and its calls stay. Whether there was one.
pub(crate) fn debug_asserts(t: &mut Typed) -> bool {
    let mut any = false;
    let p = &mut t.program;
    let uses = &p.uses;
    let mut f = |e: &mut Expr| {
        if let ExprKind::Call { callee, .. } = &e.kind
            && let Some(Def::Builtin("debug_assert" | "debug_assert_eq")) = uses.get(&callee.id)
        {
            e.kind = ExprKind::Unit;
            any = true;
        }
    };
    for (_, item) in &mut p.items {
        match item {
            Item::Fn(def) => walk_body_mut(&mut def.body, &mut f),
            Item::Impl(imp) => {
                for m in &mut imp.methods {
                    walk_body_mut(&mut m.body, &mut f);
                }
            }
            Item::Trait(tr) => {
                for it in &mut tr.items {
                    if let TraitItem::Fn(m) = it
                        && let Some(b) = &mut m.body
                    {
                        walk_body_mut(b, &mut f);
                    }
                }
            }
            Item::Extern(_)
            | Item::Struct(_)
            | Item::Enum(_)
            | Item::Const(_)
            | Item::Static(_)
            | Item::Mod { .. }
            | Item::Use { .. } => {}
        }
    }
    any
}
