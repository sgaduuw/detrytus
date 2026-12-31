//! `match` (docs/tryst.md section 5), and its one-pattern forms: a `let`
//! pattern, `if let`, `while let` and `?` (sections 16 and 18). A `Trit`
//! goes to its arm with one `br3` and a `bool` with one branch, each
//! value's arm known at compile time, and so does a `Word` or a `Tryte`
//! with many arms on numbers close together, through a table; other
//! scalars, and any `match` with a guard, try the arms in order.
//! An enum, a struct or a tuple is matched where it lies in memory, arm by
//! arm, an enum by its tag first, then each part a pattern names.

use super::{Loc, Lower, R, Reg, width, words};
use crate::check::{Hold, LocalKind};
use crate::consts::{FALSE, TRUE};
use crate::flow::When;
use crate::resolve::{Def, LocalId};
use crate::syntax::*;
use crate::types::{Field, Ty};

/// A `match` goes through a table where trying its arms in order would
/// make at least this many tests, the fewest at which a table takes
/// fewer steps when every arm is as likely (CONTEXT.md), and the table
/// holds at most `SPREAD` words for each, so the source bounds its size.
const TABLE_TESTS: i128 = 10;
const SPREAD: i128 = 3;

impl Lower<'_, '_> {
    pub(super) fn match_expr(&mut self, e: &Expr, scrutinee: &Expr, arms: &[Arm]) -> R<Vec<Reg>> {
        let ty = self.ty(scrutinee);
        self.drops(scrutinee.id, When::Open);
        if width(self.t, &ty).is_none() {
            return self.match_memory(e, scrutinee, arms);
        }
        // Bindings from an `inout` place are projections that write
        // through (section 5, R22): they get the place itself. The others
        // get the value, which they cannot change.
        let exclusive = arms.iter().any(|a| self.binds_exclusive(&a.pat));
        let (v, bound) = if exclusive {
            let loc = self.place(scrutinee)?;
            (self.read(&loc, &ty), loc)
        } else {
            let v = self.value_as(scrutinee, &ty)?;
            (v.clone(), Loc::Regs(v))
        };
        let out = self.vregs(words(self.t, &self.ty(e)));
        if ty == Ty::Never {
            return Ok(out);
        }
        let end = self.new_label();
        // A guard is asked when its arm's pattern has matched, and then the
        // next arm is tried: no jump to an arm knows which is next.
        let plain = arms.iter().all(|a| a.guard.is_none());
        match ty {
            Ty::Trit | Ty::Bool if plain => {
                if ty == Ty::Trit {
                    // Where the match is, for the reach check put before
                    // its br3 once the targets are final (super::br3_reach).
                    self.emit(format!("{}{}:{}", super::MATCH_AT, self.file, e.line));
                }
                self.by_value(&ty, v[0], arms, &bound, &out, &end)?
            }
            Ty::Word | Ty::Tryte if plain && self.dense(arms).is_some() => {
                self.by_value(&ty, v[0], arms, &bound, &out, &end)?
            }
            _ => self.in_order(&ty, &v, arms, &bound, &out, &end)?,
        }
        self.label(&end);
        Ok(out)
    }

    /// The numbers a table for `arms` covers, first and last, if they are
    /// to go through one ([`TABLE_TESTS`]).
    fn dense(&self, arms: &[Arm]) -> Option<(i128, i128)> {
        let mut ends = Vec::new();
        arms.iter().for_each(|a| self.ends(&a.pat, &mut ends));
        let (lo, hi) = (*ends.iter().min()?, *ends.iter().max()?);
        let tests = ends.len() as i128;
        (tests >= TABLE_TESTS && hi - lo < SPREAD * tests).then_some((lo, hi))
    }

    /// The numbers `p` is tested against, added to `ends`: a constant,
    /// and both ends of a range.
    fn ends(&self, p: &Pattern, ends: &mut Vec<i128>) {
        match &p.kind {
            PatKind::Int(i) => ends.push(*i),
            PatKind::Range { lo, hi } => ends.extend([*lo, *hi]),
            PatKind::Or(alts) => alts.iter().for_each(|a| self.ends(a, ends)),
            PatKind::Bind(_) => {
                if let Some(Def::Const(c)) = self.t.program.uses.get(&p.id) {
                    ends.push(self.t.consts[c]);
                }
            }
            _ => {}
        }
    }

    /// A match where every value's arm is known, so one jump reaches it.
    fn by_value(
        &mut self,
        ty: &Ty,
        v: Reg,
        arms: &[Arm],
        bound: &Loc,
        out: &[Reg],
        end: &str,
    ) -> R<()> {
        let labels: Vec<String> = arms.iter().map(|_| self.new_label()).collect();
        let used = self.jump_to_arm(ty, v, arms, &labels);
        for (i, arm) in arms.iter().enumerate() {
            if used.contains(&i) {
                self.label(&labels[i]);
                self.bind(&arm.pat, bound);
                self.arm_value(arm, out, end)?;
            }
        }
        Ok(())
    }

    /// Jumps to the label of the arm that takes `v`, and gives the arms
    /// some value reaches: with a `br3` for a `Trit`, a branch for a
    /// `bool`, and a table for a `Word` or a `Tryte` ([`Self::dense`]).
    fn jump_to_arm(&mut self, ty: &Ty, v: Reg, arms: &[Arm], labels: &[String]) -> Vec<usize> {
        let find = |x: i128| arms.iter().position(|a| self.matches_value(&a.pat, x));
        let pick = |x| find(x).expect("the exhaustiveness check covers every value");
        match ty {
            Ty::Trit => {
                let (neg, zero, pos) = (pick(-1), pick(0), pick(1));
                self.emit(format!("br3   {v}, {}, {}", labels[neg], labels[pos]));
                self.emit(format!("j     {}", labels[zero]));
                vec![neg, zero, pos]
            }
            Ty::Bool => {
                let (t, f) = (pick(TRUE), pick(FALSE));
                self.emit(format!("bgtz  {v}, {}", labels[t]));
                self.emit(format!("j     {}", labels[f]));
                vec![t, f]
            }
            _ => {
                let (lo, hi) = self.dense(arms).expect("a match that takes a table");
                let mut used: Vec<usize> = (lo..=hi).map(pick).collect();
                // The numbers outside the table all have one arm. There
                // is none only if there are no such numbers, the arms'
                // ranges covering all of `Tryte`.
                let other = find(hi + 1);
                let entries: Vec<&str> = used.iter().map(|&i| labels[i].as_str()).collect();
                let (table, entries) = (self.new_label(), entries.join(", "));
                let first = self.int(lo);
                let at = self.op3("sub", v, first);
                if let Some(i) = other {
                    // One that wraps round is outside too, whichever way.
                    self.emit(format!("bltz  {at}, {}", labels[i]));
                    let count = self.int(hi - lo + 1);
                    self.emit(format!("bge   {at}, {count}, {}", labels[i]));
                    used.push(i);
                }
                let (base, by, to) = (self.vreg(), self.vreg(), self.vreg());
                self.emit(format!("la    {base}, {table}"));
                self.emit(format!("shi   {by}, {at}, 1"));
                let entry = self.op3("add", base, by);
                self.emit(format!("lw    {to}, 0({entry})"));
                self.emit(format!("jtab  {to}, {table}, {entries}"));
                used
            }
        }
    }

    /// Any other scalar: each arm's pattern is tested in turn.
    fn in_order(
        &mut self,
        ty: &Ty,
        v: &[Reg],
        arms: &[Arm],
        bound: &Loc,
        out: &[Reg],
        end: &str,
    ) -> R<()> {
        for (k, arm) in arms.iter().enumerate() {
            let next = self.new_label();
            let start = self.body.len();
            self.test(&arm.pat, ty, v, &next);
            self.bind(&arm.pat, bound);
            self.guard(arm, &next)?;
            let tested = start..self.body.len();
            self.arm_value(arm, out, end)?;
            self.after_arm(&next, k + 1 == arms.len(), tested);
        }
        Ok(())
    }

    /// The label a failed test of an arm's pattern jumps to, after the
    /// arm: the next arm's test, or, after the last arm, a panic. The
    /// exhaustiveness check leaves no value for a failed test of the last
    /// arm, but the back end cannot know that: on to the match's end,
    /// that path would reach it with no result, which would then be live
    /// from the function's start, and a chain of matches (each `unwrap`
    /// of `x.checked_add(1).unwrap()...`) would hold every link's result
    /// at once. The panic is a cold block, put after the return and kept
    /// once a function; it is made only if the test (the lines `tested`)
    /// jumps to `next`.
    fn after_arm(&mut self, next: &str, last: bool, tested: std::ops::Range<usize>) {
        self.label(next);
        let jumps =
            || self.body[tested.clone()].iter().any(|l| l.split([' ', ',']).any(|t| t == next));
        if last && jumps() {
            self.panic_with("no arm matched");
        }
    }

    /// The guard of `arm`, if it has one, whose pattern has matched: on to
    /// `next` where it is false. Its names are where the arm's are, but
    /// for an aggregate the arm takes over: until the guard holds that is
    /// looked at where it lies, and only then moved to the arm's own
    /// memory. A guard may change it through a `let` borrow, as an atomic
    /// is changed, and an arm after this one has to find that.
    fn guard(&mut self, arm: &Arm, next: &str) -> R<()> {
        let Some(g) = &arm.guard else { return Ok(()) };
        let looked_at = std::mem::take(&mut self.looked_at);
        for &(l, own) in &self.t.program.guard_names[&arm.pat.id] {
            if !looked_at.contains(&(l, own)) {
                self.locals.insert(own, self.locals[&l].clone());
            }
        }
        self.condition(g, next)?;
        for (l, own) in looked_at {
            let ty = self.local_ty(l);
            let home = self.allocate(&ty);
            self.copy(&home, &self.locals[&own].clone(), &ty);
            self.locals.insert(l, home);
        }
        Ok(())
    }

    /// The names of `arm` that its guard looks at in place: see `guard`.
    fn taken_after_guard(&self, arm: &Arm) -> Vec<(LocalId, LocalId)> {
        let Some(names) = self.t.program.guard_names.get(&arm.pat.id) else { return Vec::new() };
        let owned = |l: LocalId| {
            self.t.locals[l.0 as usize].kind == LocalKind::Pattern(Hold::Owned)
                && width(self.t, &self.local_ty(l)).is_none()
        };
        names.iter().copied().filter(|&(l, _)| owned(l)).collect()
    }

    /// An arm's value, once its names are bound, and on to the match's end.
    fn arm_value(&mut self, arm: &Arm, out: &[Reg], end: &str) -> R<()> {
        self.drops(arm.pat.id, When::Bound);
        self.drops(arm.body.id, When::Open);
        let v = self.value(&arm.body)?;
        self.copy_into(out, &v);
        self.drops(arm.body.id, When::Temps);
        self.drops(arm.pat.id, When::Scope);
        self.drops(arm.pat.id, When::Subject);
        self.emit(format!("j     {end}"));
        Ok(())
    }

    /// Whether pattern `p` matches the constant `x` (a `Trit` or `bool`).
    fn matches_value(&self, p: &Pattern, x: i128) -> bool {
        match &p.kind {
            PatKind::Elems { .. } => unreachable!("a tuple is matched in memory"),
            PatKind::Wild => true,
            PatKind::Bind(_) => match self.t.program.uses.get(&p.id) {
                Some(Def::Const(c)) => self.t.consts[c] == x,
                _ => true,
            },
            PatKind::Bool(b) => (if *b { TRUE } else { FALSE }) == x,
            PatKind::Int(i) => *i == x,
            PatKind::Range { lo, hi } => (*lo..=*hi).contains(&x),
            PatKind::Path(_) => trit_value(self.t.program.uses[&p.id]) == Some(x),
            PatKind::Or(alts) => alts.iter().any(|a| self.matches_value(a, x)),
            PatKind::Tuple { .. } | PatKind::Struct { .. } => false,
        }
    }

    /// Jumps to `fail` unless pattern `p` matches `v`, a value of `ty`.
    fn test(&mut self, p: &Pattern, ty: &Ty, v: &[Reg], fail: &str) {
        let equal = |s: &mut Self, x: i128| {
            let c = s.literal(x, ty);
            s.compare(BinOp::Ne, ty, v, &c, fail, true);
        };
        match &p.kind {
            PatKind::Elems { .. } => unreachable!("a tuple is matched in memory"),
            PatKind::Wild => {}
            PatKind::Bind(_) => {
                if let Some(Def::Const(c)) = self.t.program.uses.get(&p.id) {
                    equal(self, self.t.consts[c]);
                }
            }
            PatKind::Bool(b) => equal(self, if *b { TRUE } else { FALSE }),
            PatKind::Int(i) => equal(self, *i),
            PatKind::Range { lo, hi } => {
                let l = self.literal(*lo, ty);
                self.compare(BinOp::Lt, ty, v, &l, fail, true);
                let h = self.literal(*hi, ty);
                self.compare(BinOp::Gt, ty, v, &h, fail, true);
            }
            PatKind::Path(_) => {
                let x = trit_value(self.t.program.uses[&p.id]).expect("a Trit value");
                equal(self, x);
            }
            PatKind::Or(alts) => {
                let ok = self.new_label();
                let (last, rest) = alts.split_last().expect("an or-pattern has alternatives");
                for alt in rest {
                    let next = self.new_label();
                    self.test(alt, ty, v, &next);
                    self.emit(format!("j     {ok}"));
                    self.label(&next);
                }
                self.test(last, ty, v, fail);
                self.label(&ok);
            }
            PatKind::Struct { fields, .. } => {
                let field = self.struct_fields(ty).0.swap_remove(0);
                fields.iter().for_each(|f| self.test(&f.pat, &field.ty, v, fail));
            }
            PatKind::Tuple { .. } => unreachable!("a scalar has no variants"),
        }
    }

    /// Gives the names pattern `p` binds the matched value or place.
    fn bind(&mut self, p: &Pattern, bound: &Loc) {
        match &p.kind {
            PatKind::Bind(_) => {
                if let Some(&l) = self.t.program.bindings.get(&p.id) {
                    let home = self.bound_home(l, bound);
                    self.locals.insert(l, home);
                }
            }
            PatKind::Or(alts) => alts.iter().for_each(|a| self.bind(a, bound)),
            PatKind::Struct { fields, .. } => {
                fields.iter().for_each(|f| self.bind(&f.pat, bound));
            }
            _ => {}
        }
    }

    /// Where binding `l` of the value in `bound` lives: there, unless the
    /// value is in registers and the binding's address is taken (section
    /// 22). Then it is copied home to memory, as `bind_at` does. The
    /// alternatives of an or-pattern share one binding, so it has one
    /// home, made by the first and written by each.
    fn bound_home(&mut self, l: LocalId, bound: &Loc) -> Loc {
        let Loc::Regs(v) = bound else { return bound.clone() };
        if !self.addressed.contains(&l) {
            return bound.clone();
        }
        let ty = self.local_ty(l);
        let home = match self.locals.get(&l) {
            Some(home @ Loc::Mem(..)) => home.clone(),
            _ => self.allocate(&ty),
        };
        self.write(&home, &ty, v);
        home
    }

    fn binds_exclusive(&self, p: &Pattern) -> bool {
        match &p.kind {
            PatKind::Bind(_) => self.t.program.bindings.get(&p.id).is_some_and(|l| {
                self.t.locals[l.0 as usize].kind == LocalKind::Pattern(Hold::Exclusive)
            }),
            PatKind::Or(alts) => alts.iter().any(|a| self.binds_exclusive(a)),
            PatKind::Struct { fields, .. } => fields.iter().any(|f| self.binds_exclusive(&f.pat)),
            _ => false,
        }
    }
}

impl Lower<'_, '_> {
    /// A `match` on an enum or a struct, in its memory: the place
    /// matched, or a temporary holding the value.
    fn match_memory(&mut self, e: &Expr, scrutinee: &Expr, arms: &[Arm]) -> R<Vec<Reg>> {
        let ty = self.ty(scrutinee);
        let (b, o) = self.memory(scrutinee)?;
        let out = self.vregs(words(self.t, &self.ty(e)));
        let end = self.new_label();
        for (k, arm) in arms.iter().enumerate() {
            let next = self.new_label();
            let start = self.body.len();
            self.looked_at = self.taken_after_guard(arm);
            self.test_at(&arm.pat, &ty, b, o, &next);
            self.guard(arm, &next)?;
            let tested = start..self.body.len();
            self.arm_value(arm, &out, &end)?;
            self.after_arm(&next, k + 1 == arms.len(), tested);
        }
        self.label(&end);
        Ok(out)
    }

    /// Jumps to `fail` unless pattern `p` matches the value of `ty` at
    /// `b + o`, binding its names on the way. A name bound before a later
    /// part fails is never read: its arm is not taken.
    fn test_at(&mut self, p: &Pattern, ty: &Ty, b: Reg, o: i128, fail: &str) {
        match &p.kind {
            PatKind::Elems { pats, .. } => {
                // A trailing `..` leaves out the elements after `pats`.
                let Ty::Tuple(ts) = ty else { unreachable!("a tuple pattern on a tuple") };
                let offsets = self.t.tuple_layout(ts).0;
                for ((q, et), at) in pats.iter().zip(ts).zip(offsets) {
                    self.test_at(q, et, b, o + i128::from(at), fail);
                }
            }
            PatKind::Wild => {}
            PatKind::Bind(_) if self.t.program.bindings.contains_key(&p.id) => {
                self.bind_at(p, ty, b, o);
            }
            PatKind::Or(alts) => {
                // Each alternative binds the same names, wherever its
                // parts lie.
                let ok = self.new_label();
                let (last, rest) = alts.split_last().expect("an or-pattern has alternatives");
                for alt in rest {
                    let next = self.new_label();
                    self.test_at(alt, ty, b, o, &next);
                    self.emit(format!("j     {ok}"));
                    self.label(&next);
                }
                self.test_at(last, ty, b, o, fail);
                self.label(&ok);
            }
            _ if width(self.t, ty).is_some() && !matches!(p.kind, PatKind::Struct { .. }) => {
                let v = self.read(&Loc::Mem(b, o), ty);
                self.test(p, ty, &v, fail);
            }
            PatKind::Bind(_) | PatKind::Path(_) => {
                let Def::Variant(_, i) = self.t.program.uses[&p.id] else {
                    unreachable!("an enum's unit variant")
                };
                self.tag_is(b, o, ty, i, fail);
            }
            PatKind::Tuple { pats, .. } => {
                let Def::Variant(_, i) = self.t.program.uses[&p.id] else {
                    unreachable!("a variant")
                };
                self.tag_is(b, o, ty, i, fail);
                let (fields, offsets) = self.variant_fields(ty, i);
                for ((q, f), at) in pats.iter().zip(&fields).zip(offsets) {
                    self.test_at(q, &f.ty, b, o + i128::from(at), fail);
                }
            }
            PatKind::Struct { fields, .. } => {
                let (defs, offsets): (Vec<Field>, Vec<i64>) = match self.t.program.uses[&p.id] {
                    Def::Struct(_) => self.struct_fields(ty),
                    Def::Variant(_, i) => {
                        self.tag_is(b, o, ty, i, fail);
                        self.variant_fields(ty, i)
                    }
                    other => unreachable!("a struct or variant, not {other:?}"),
                };
                for fp in fields {
                    let k = defs.iter().position(|f| f.name == fp.name).expect("a checked field");
                    self.test_at(&fp.pat, &defs[k].ty, b, o + i128::from(offsets[k]), fail);
                }
            }
            PatKind::Bool(_) | PatKind::Int(_) | PatKind::Range { .. } => {
                unreachable!("a scalar pattern on an aggregate")
            }
        }
    }

    /// Jumps to `fail` unless the enum `ty` at `b + o` holds variant `i`.
    pub(super) fn tag_is(&mut self, b: Reg, o: i128, ty: &Ty, i: usize, fail: &str) {
        let tag = self.tag(b, o, ty);
        let k = self.int(i as i128);
        self.emit(format!("bne   {tag}, {k}, {fail}"));
    }

    /// Binds the name `p` to the part of type `ty` at `b + o` (section 5,
    /// R13, R22): an exclusive binding, and a shared one of an aggregate,
    /// reach the part where it is; a `Copy` scalar is copied into
    /// registers; an owned aggregate is moved into memory of its own, so
    /// a later write to the matched place does not reach it.
    fn bind_at(&mut self, p: &Pattern, ty: &Ty, b: Reg, o: i128) {
        let l = self.t.program.bindings[&p.id];
        let own = self.looked_at.iter().find(|(arms, _)| *arms == l);
        let l = own.map_or(l, |&(_, own)| own);
        let LocalKind::Pattern(hold) = self.t.locals[l.0 as usize].kind else {
            unreachable!("a pattern's binding")
        };
        // Alternatives of `a | b` share the binding, so it is given its
        // home once and each alternative fills it.
        let home = match self.locals.get(&l) {
            Some(home) => home.clone(),
            None => {
                let home = match (hold, width(self.t, ty)) {
                    (Hold::Exclusive, _) | (Hold::Shared, None) => Loc::Mem(self.vreg(), 0),
                    // A copy whose address is taken lives in memory.
                    (_, Some(_)) if self.addressed.contains(&l) => self.allocate(ty),
                    (_, Some(n)) => Loc::Regs(self.vregs(n)),
                    (Hold::Owned, None) => self.allocate(ty),
                };
                self.locals.insert(l, home.clone());
                home
            }
        };
        let part = Loc::Mem(b, o);
        match (&home, hold, width(self.t, ty)) {
            (Loc::Mem(ptr, 0), Hold::Exclusive, _) | (Loc::Mem(ptr, 0), Hold::Shared, None) => {
                self.emit(format!("addi  {ptr}, {b}, {o}"));
            }
            (Loc::Regs(regs), _, Some(_)) => {
                let v = self.read(&part, ty);
                self.copy_into(regs, &v);
            }
            _ => self.copy(&home, &part, ty),
        }
    }
}

/// The value a `Trit` path names.
fn trit_value(d: Def) -> Option<i128> {
    match d {
        Def::Builtin("Trit::Neg") => Some(-1),
        Def::Builtin("Trit::Zero") => Some(0),
        Def::Builtin("Trit::Pos") => Some(1),
        _ => None,
    }
}

impl Lower<'_, '_> {
    /// Jumps to `fail` unless `scrutinee` matches `p`, binding its names
    /// when it does, as a `match` arm would (section 18).
    fn test_scrutinee(&mut self, p: &Pattern, scrutinee: &Expr, fail: &str) -> R<()> {
        let ty = self.ty(scrutinee);
        if ty == Ty::Never {
            self.value(scrutinee)?;
            return self.never_there(p, fail);
        }
        if width(self.t, &ty).is_none() {
            let (b, o) = self.memory(scrutinee)?;
            self.test_at(p, &ty, b, o, fail);
            return Ok(());
        }
        // As `match_expr` does: an exclusive binding gets the place.
        let (v, bound) = if self.binds_exclusive(p) {
            let loc = self.place(scrutinee)?;
            (self.read(&loc, &ty), loc)
        } else {
            let v = self.value_as(scrutinee, &ty)?;
            (v.clone(), Loc::Regs(v))
        };
        self.test(p, &ty, &v, fail);
        self.bind(p, &bound);
        Ok(())
    }

    /// Matches `p` with room for a value that never comes: the `e` of
    /// `let P: T = e else { .. };` leaves. What follows cannot run, but its
    /// code is made and needs the names to be somewhere.
    fn never_there(&mut self, p: &Pattern, fail: &str) -> R<()> {
        let ty = self.mono(&self.t.types[&p.id]);
        let room = self.allocate(&ty);
        if width(self.t, &ty).is_some() {
            let v = self.read(&room, &ty);
            self.test(p, &ty, &v, fail);
            self.bind(p, &Loc::Regs(v));
        } else if let Loc::Mem(b, o) = room {
            self.test_at(p, &ty, b, o, fail);
        }
        Ok(())
    }

    /// `let P = e;` with a pattern, which matches every value (the
    /// exhaustiveness check holds it to that), or `let P = e else { .. };`,
    /// whose block leaves (the checker holds it to that).
    pub(super) fn let_pattern(
        &mut self,
        p: &Pattern,
        init: &Expr,
        otherwise: Option<&Expr>,
    ) -> R<()> {
        let done = self.new_label();
        let Some(otherwise) = otherwise else {
            self.test_scrutinee(p, init, &done)?;
            self.label(&done);
            return Ok(());
        };
        let fail = self.new_label();
        self.test_scrutinee(p, init, &fail)?;
        self.emit(format!("j     {done}"));
        self.label(&fail);
        self.drops(init.id, When::Fail);
        self.value(otherwise)?;
        self.label(&done);
        Ok(())
    }

    /// `if let P = e { .. } else { .. }`: a `match` with `P` and a
    /// wildcard.
    pub(super) fn if_let(
        &mut self,
        e: &Expr,
        p: &Pattern,
        scrutinee: &Expr,
        then: &Block,
        otherwise: Option<&Block>,
    ) -> R<Vec<Reg>> {
        let out = self.vregs(words(self.t, &self.ty(e)));
        let (next, end) = (self.new_label(), self.new_label());
        self.drops(scrutinee.id, When::Open);
        self.test_scrutinee(p, scrutinee, &next)?;
        self.drops(p.id, When::Bound);
        let v = self.block(then)?;
        self.copy_into(&out, &v);
        self.drops(p.id, When::Scope);
        self.drops(p.id, When::Subject);
        self.emit(format!("j     {end}"));
        self.label(&next);
        if let Some(b) = otherwise {
            let v = self.block(b)?;
            self.copy_into(&out, &v);
        }
        self.drops(scrutinee.id, When::Fail);
        self.label(&end);
        Ok(out)
    }

    /// `while let P = e { .. }`: the scrutinee is evaluated and matched
    /// before each round.
    pub(super) fn while_let(&mut self, p: &Pattern, scrutinee: &Expr, body: &Block) -> R<()> {
        let (head, exit) = (self.new_label(), self.new_label());
        // A `break` has dropped the subject's temporaries, and a subject
        // that does not match has them still.
        let drops = self.will_drop(scrutinee.id, When::Fail);
        let fail = if drops { self.new_label() } else { exit.clone() };
        self.label(&head);
        self.drops(scrutinee.id, When::Open);
        self.test_scrutinee(p, scrutinee, &fail)?;
        self.drops(p.id, When::Bound);
        self.loops.push((head.clone(), exit.clone()));
        self.block(body)?;
        self.loops.pop();
        self.drops(p.id, When::Scope);
        self.drops(p.id, When::Subject);
        self.emit(format!("j     {head}"));
        if drops {
            self.label(&fail);
            self.drops(scrutinee.id, When::Fail);
        }
        self.label(&exit);
        Ok(())
    }

    /// `x?`, the expression `e` (section 18): where the `Some` or `Ok` value of `x` lies, once
    /// a `None` or an `Err` has returned from the function, the error
    /// moved into the function's own `Result`. `None` when `x` never
    /// finishes.
    pub(super) fn try_payload(&mut self, e: &Expr, x: &Expr) -> R<Option<Loc>> {
        let ty = self.ty(x);
        if ty == Ty::Never {
            self.value(x)?;
            return Ok(None);
        }
        let Ty::Adt(id, args) = &ty else { unreachable!("`?` takes an Option or a Result") };
        let result = Some(*id) == self.t.result;
        let (good_name, bad_name) = if result { ("Ok", "Err") } else { ("Some", "None") };
        let (good, bad) = (self.variant_index(&ty, good_name), self.variant_index(&ty, bad_name));
        let (b, o) = self.memory(x)?;
        self.drops(x.id, When::Moved);
        let tag = self.tag(b, o, &ty);
        let k = self.int(good as i128);
        let ok = self.new_label();
        self.emit(format!("beq   {tag}, {k}, {ok}"));
        // The function returns an Option or a Result: an aggregate, built
        // where its caller asked.
        let slot = self.ret_slot.expect("`?` is in a function that returns an aggregate");
        let ret = self.ret.clone();
        let ret_bad = self.variant_index(&ret, bad_name);
        self.tag_at(slot, 0, &ret, ret_bad);
        if result {
            let (from, to) =
                (self.variant_fields(&ty, bad).1[0], self.variant_fields(&ret, ret_bad).1[0]);
            let err = &args[1];
            self.copy(&Loc::Mem(slot, i128::from(to)), &Loc::Mem(b, o + i128::from(from)), err);
        }
        self.drops(e.id, When::Exit);
        self.set_results(&[]);
        self.emit(format!("j     {}$ret", self.sym));
        self.label(&ok);
        let at = self.variant_fields(&ty, good).1[0];
        Ok(Some(Loc::Mem(b, o + i128::from(at))))
    }

    /// The index of the variant named `name` of the enum `ty`.
    pub(super) fn variant_index(&self, ty: &Ty, name: &str) -> usize {
        let Ty::Adt(id, _) = ty else { unreachable!("an enum") };
        let Item::Enum(e) = &self.t.program.items[id.0].1 else { unreachable!("an enum") };
        e.variants.iter().position(|v| v.name == name).expect("the prelude's variant")
    }
}
