//! The usefulness algorithm of Maranget, "Warnings for pattern matching"
//! (2007), over constructors: `bool` has 2, `Trit` 3, an enum its
//! variants, a struct and a tuple one. A generic enum's or struct's fields
//! are taken at the type arguments of the type matched, and a type
//! parameter has no constructors: only `_` or a binding covers it.
//! Integers are ranges, split at the ends of the ranges the patterns name,
//! so a set of ranges that covers the type is exhaustive and no value is
//! ever listed.
//!
//! A row, a pattern vector and a witness are stacks: the first column is
//! the last element, so taking it and putting a constructor's fields in
//! its place cost the number of fields, not the number of columns. A
//! struct with thousands of fields is then no quadratic cost.

use std::collections::BTreeSet;

use crate::check::Typed;
use crate::consts::pow3;
use crate::types::Ty;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ctor {
    /// The nth value of `bool` (false, true) or `Trit` (Neg, Zero, Pos),
    /// the nth variant of an enum, or the one form of a struct.
    Variant(usize),
    /// Integers `lo..=hi`.
    Range(i128, i128),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Pat {
    Wild,
    /// A constructor and its fields in order.
    Ctor(Ctor, Vec<Pat>),
    /// Alternatives; never nested, never fewer than two.
    Or(Vec<Pat>),
}

pub(super) type Row = Vec<Pat>;

pub(super) fn wilds(n: usize) -> Vec<Pat> {
    vec![Pat::Wild; n]
}

pub(super) struct Space<'a> {
    pub t: &'a Typed,
}

impl Space<'_> {
    /// How many constructors a type has, when it has a fixed few.
    pub fn variant_count(&self, ty: &Ty) -> Option<usize> {
        match ty {
            Ty::Bool => Some(2),
            Ty::Trit => Some(3),
            Ty::Adt(id, _) => Some(self.t.adts.enums.get(id).map_or(1, Vec::len)),
            Ty::Tuple(_) => Some(1),
            _ => None,
        }
    }

    /// The types of a constructor's fields, each projection made the
    /// type its `impl` gives, so a field typed `T::K` has `K`'s values;
    /// one of a parameter has no fixed few, and needs a wildcard.
    pub fn fields(&self, ty: &Ty, c: Ctor) -> Vec<Ty> {
        match (ty, c) {
            (Ty::Adt(id, args), Ctor::Variant(i)) if self.t.adts.enums.contains_key(id) => {
                self.t.field_types(&self.t.adts.enums[id][i], args)
            }
            (Ty::Adt(id, args), Ctor::Variant(_)) => {
                self.t.field_types(&self.t.adts.structs[id], args)
            }
            (Ty::Tuple(elems), Ctor::Variant(_)) => elems.clone(),
            _ => Vec::new(),
        }
    }

    /// The values of an integer type.
    fn domain(ty: &Ty) -> Option<(i128, i128)> {
        if !ty.is_int() {
            return None;
        }
        let max = (pow3(ty.trits()?) - 1) / 2;
        Some((-max, max))
    }

    /// Is there a value of types `tys` that `q` matches and no row does?
    /// Gives one such value (a witness) when there is.
    pub fn useful(&self, rows: Vec<Row>, mut q: Row, mut tys: Vec<Ty>) -> Option<Row> {
        let mut rows = expand(rows);
        // A column nobody looks at decides nothing. Dropping such columns
        // in a loop keeps a wide struct from deepening the recursion.
        let mut skipped = 0;
        while !rows.is_empty()
            && matches!(q.last(), Some(Pat::Wild))
            && rows.iter().all(|r| matches!(r.last(), Some(Pat::Wild)))
        {
            q.pop();
            tys.pop();
            for r in &mut rows {
                r.pop();
            }
            skipped += 1;
        }
        // Dropping columns can bring an alternative to the head.
        let mut w = self.step(expand(rows), q, tys)?;
        w.extend(wilds(skipped));
        Some(w)
    }

    fn step(&self, rows: Vec<Row>, mut q: Row, mut tys: Vec<Ty>) -> Option<Row> {
        let Some(head) = q.pop() else {
            // No columns left: useful exactly when no row matched.
            return rows.is_empty().then(Vec::new);
        };
        let ty = tys.pop().expect("a type for each column");
        // An empty enum has no value to miss, so it falls through to the
        // constructor loop, which finds none.
        if rows.is_empty() && self.variant_count(&ty) != Some(0) {
            return Some(Self::uncovered(head, q));
        }
        match head {
            Pat::Or(alts) => alts.into_iter().find_map(|alt| {
                let (mut q2, mut t2) = (q.clone(), tys.clone());
                q2.push(alt);
                t2.push(ty.clone());
                self.useful(rows.clone(), q2, t2)
            }),
            Pat::Ctor(Ctor::Range(lo, hi), _) => self.over_ranges(&rows, lo, hi, &q, &tys, &ty),
            Pat::Ctor(c, subs) => self.with_ctor(&rows, c, subs, &q, &tys, &ty),
            Pat::Wild => self.wild_head(rows, q, tys, &ty),
        }
    }

    fn wild_head(&self, rows: Vec<Row>, q: Row, tys: Vec<Ty>, ty: &Ty) -> Option<Row> {
        if let Some(n) = self.variant_count(ty) {
            let mut present = vec![false; n];
            for r in &rows {
                if let Some(Pat::Ctor(Ctor::Variant(i), _)) = r.last() {
                    present[*i] = true;
                }
            }
            return match present.iter().position(|p| !p) {
                None => (0..n).find_map(|i| {
                    let arity = self.fields(ty, Ctor::Variant(i)).len();
                    self.with_ctor(&rows, Ctor::Variant(i), wilds(arity), &q, &tys, ty)
                }),
                Some(m) => {
                    // Some variant is named by no row: the rows with a
                    // wildcard there decide, and that variant is the
                    // value that slips through.
                    let mut w = self.useful(default_rows(&rows), q, tys)?;
                    let arity = self.fields(ty, Ctor::Variant(m)).len();
                    w.push(Pat::Ctor(Ctor::Variant(m), wilds(arity)));
                    Some(w)
                }
            };
        }
        if let Some((lo, hi)) = Self::domain(ty) {
            return self.over_ranges(&rows, lo, hi, &q, &tys, ty);
        }
        let mut w = self.useful(default_rows(&rows), q, tys)?;
        w.push(Pat::Wild);
        Some(w)
    }

    /// Tries each piece of `lo..=hi` that the rows' ranges cut it into:
    /// within a piece every row either matches all of it or none.
    fn over_ranges(
        &self,
        rows: &[Row],
        lo: i128,
        hi: i128,
        q: &Row,
        tys: &[Ty],
        ty: &Ty,
    ) -> Option<Row> {
        let mut cuts = BTreeSet::from([lo, hi + 1]);
        for r in rows {
            if let Some(Pat::Ctor(Ctor::Range(a, b), _)) = r.last() {
                for cut in [*a, *b + 1] {
                    if cut > lo && cut <= hi {
                        cuts.insert(cut);
                    }
                }
            }
        }
        let cuts: Vec<i128> = cuts.into_iter().collect();
        cuts.windows(2)
            .find_map(|w| self.with_ctor(rows, Ctor::Range(w[0], w[1] - 1), Vec::new(), q, tys, ty))
    }

    /// Specialises the rows to constructor `c` and asks about `subs` and
    /// the other columns; the witness gets `c` back at its head.
    fn with_ctor(
        &self,
        rows: &[Row],
        c: Ctor,
        subs: Vec<Pat>,
        q: &Row,
        tys: &[Ty],
        ty: &Ty,
    ) -> Option<Row> {
        let field_tys = self.fields(ty, c);
        let arity = field_tys.len();
        let rows = specialize(rows, c, arity);
        let (mut q2, mut t2) = (q.clone(), tys.to_vec());
        q2.extend(subs.into_iter().rev());
        t2.extend(field_tys.into_iter().rev());
        let mut w = self.useful(rows, q2, t2)?;
        let args: Vec<Pat> = (0..arity).map(|_| w.pop().expect("a field")).collect();
        // A range stays a range in the witness: it cannot be named by one
        // value, so it is shown as `_`, but it is not a wildcard (the
        // value is partly covered, not missing whole).
        w.push(Pat::Ctor(c, args));
        Some(w)
    }

    /// With no rows nothing is covered: the witness is the question
    /// itself, open (`_`) wherever it does not name a constructor.
    fn uncovered(head: Pat, rest: Row) -> Row {
        let mut w: Row = rest.into_iter().map(witness_of).collect();
        w.push(witness_of(head));
        w
    }
}

/// A pattern as a value to show: an alternative is its first.
fn witness_of(p: Pat) -> Pat {
    match p {
        Pat::Wild => Pat::Wild,
        Pat::Ctor(c, subs) => Pat::Ctor(c, subs.into_iter().map(witness_of).collect()),
        Pat::Or(alts) => witness_of(alts.into_iter().next().expect("an alternative")),
    }
}

/// Rows whose first column is an alternative become one row per
/// alternative.
fn expand(rows: Vec<Row>) -> Vec<Row> {
    let mut out = Vec::with_capacity(rows.len());
    let mut work = rows;
    while let Some(mut r) = work.pop() {
        if matches!(r.last(), Some(Pat::Or(_))) {
            let Some(Pat::Or(alts)) = r.pop() else { unreachable!("checked above") };
            for alt in alts {
                let mut r2 = r.clone();
                r2.push(alt);
                work.push(r2);
            }
        } else {
            out.push(r);
        }
    }
    out
}

/// Does constructor `have`, in a row, match every value of `want`?
fn covers(have: Ctor, want: Ctor) -> bool {
    match (have, want) {
        (Ctor::Variant(a), Ctor::Variant(b)) => a == b,
        (Ctor::Range(a, b), Ctor::Range(c, d)) => a <= c && d <= b,
        _ => false,
    }
}

fn specialize(rows: &[Row], c: Ctor, arity: usize) -> Vec<Row> {
    rows.iter()
        .filter_map(|r| {
            let mut r = r.clone();
            match r.pop()? {
                Pat::Wild => r.extend(wilds(arity)),
                Pat::Ctor(have, subs) if covers(have, c) => r.extend(subs.into_iter().rev()),
                _ => return None,
            }
            Some(r)
        })
        .collect()
}

fn default_rows(rows: &[Row]) -> Vec<Row> {
    rows.iter()
        .filter_map(|r| {
            let mut r = r.clone();
            matches!(r.pop()?, Pat::Wild).then_some(r)
        })
        .collect()
}
