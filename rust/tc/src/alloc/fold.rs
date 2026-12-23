//! Constants folded into what uses them (the back end's first step,
//! with `reuse`): arithmetic on them, the branches they decide, a
//! multiply by 3^k as a shift, offsets merged into loads and stores.

use super::{BRANCH1, BRANCH2, Line, base_of, def_counts, effects, tracked};
use crate::lex::WORD_MAX;
use std::collections::HashMap;

/// The `k` of a constant `3^k` that `shi rd, rs, k` multiplies by
/// (#150): isa.md 7.3 defines a left shift by `k` as `wrap(rs * 3^k)`,
/// which is the low word `mul` gives, for any sign. Not 1 (`k` = 0
/// needs no instruction) and not past 26, where the constant no longer
/// fits a word and a shift gives 0.
pub(crate) fn pow3_exponent(c: i128) -> Option<u32> {
    (1..=26).find(|&k| 3i128.pow(k) == c)
}

/// `v` as a word holds it: modulo 3^27, in balanced range (isa.md 7.1).
fn wrap(v: i128) -> i128 {
    (v + WORD_MAX).rem_euclid(2 * WORD_MAX + 1) - WORD_MAX
}

/// The largest immediate of formats I and S (isa.md 6: 16 trits), which
/// `addi` and a load's or store's offset hold.
pub(super) const IMM_MAX: i128 = (43_046_721 - 1) / 2;

/// What a virtual register written once holds, as far as [`fold`] uses
/// it.
enum Known {
    /// `li r, c`.
    Constant(i128),
    /// `addi r, base, c`, with `base` written once too.
    Offset(String, i128),
}

/// Fold what is known at compile time from the values registers written
/// once hold: arithmetic on constants, and the branches constants decide.
/// An `add` or `sub` of a constant is an `addi` (or a copy, of 0), a
/// chain of `addi` one, a multiply by 3^k a shift (isa.md 7.3 defines
/// `shi` as `wrap(rs * 3^k)`, the low word `mul` gives), a load's or
/// store's address the offset from where its `addi` started, and a
/// compare with 0 a branch on the register itself. Each keeps the value
/// the machine computes, its wrap included: `add`, `sub`, `mul` and the
/// shifts never trap, and no division is folded, since one by zero traps.
/// A register written once holds one value wherever it is read, as
/// `reuse` takes it to, if its write comes before every read in line
/// order: one read first is a loop's next turn reading the last turn's
/// value, which a register it was folded from may no longer hold.
/// Whether anything changed.
pub(super) fn fold(lines: &mut Vec<Line>) -> bool {
    let mut any = false;
    loop {
        let defs = def_counts(lines);
        let mut first_read: HashMap<&str, usize> = HashMap::new();
        for (i, line) in lines.iter().enumerate() {
            for u in effects(line).uses {
                first_read.entry(u).or_insert(i);
            }
        }
        let mut written: HashMap<&str, usize> = HashMap::new();
        for (i, line) in lines.iter().enumerate() {
            for d in effects(line).defs {
                written.insert(d, i);
            }
        }
        let once = |r: &str| {
            r.starts_with('%')
                && defs.get(r) == Some(&1)
                && first_read.get(r).is_none_or(|&u| written.get(r).is_some_and(|&w| w < u))
        };
        let mut known: HashMap<String, Known> = HashMap::new();
        for line in lines.iter() {
            if let Line::Op { op, args } = line
                && args.first().is_some_and(|d| once(d))
            {
                let k = match op.as_str() {
                    "li" => args[1].parse().ok().map(Known::Constant),
                    "addi" if once(&args[1]) && args[1] != args[0] => {
                        args[2].parse().ok().map(|c| Known::Offset(args[1].clone(), c))
                    }
                    _ => None,
                };
                if let Some(k) = k {
                    known.insert(args[0].clone(), k);
                }
            }
        }
        let mut changed = false;
        let mut out = Vec::with_capacity(lines.len());
        for line in lines.drain(..) {
            match folded(&line, &known) {
                None => out.push(line),
                Some(l) => {
                    changed = true;
                    out.extend(l);
                }
            }
        }
        *lines = out;
        if !changed {
            return any;
        }
        any = true;
    }
}

/// What `line` folds to ([`fold`]): `None` if it stays, else the line in
/// its place, or none for a branch never taken.
fn folded(line: &Line, known: &HashMap<String, Known>) -> Option<Option<Line>> {
    let Line::Op { op, args } = line else { return None };
    let op = op.as_str();
    let c = |a: &str| match known.get(a) {
        Some(Known::Constant(c)) => Some(*c),
        _ => None,
    };
    let to = |op: &str, args: Vec<String>| Some(Some(Line::Op { op: op.into(), args }));
    let fits = |v: i128| v.abs() <= IMM_MAX;
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    let d = arg(0);
    // Arithmetic is folded only into registers the allocator tracks: a
    // `li` into sp, which it does not, would be taken for dead.
    let into = tracked(&d);
    match op {
        "add" | "sub" | "mul" if into => {
            let (x, y) = (c(&args[1]), c(&args[2]));
            if let (Some(x), Some(y)) = (x, y) {
                let v = match op {
                    "add" => x + y,
                    "sub" => x - y,
                    _ => x * y,
                };
                return to("li", vec![d, wrap(v).to_string()]);
            }
            // The other operand, and the constant; `sub` only takes one
            // on the right.
            let (r, k) = match (x, y) {
                (_, Some(y)) => (arg(1), y),
                (Some(x), None) if op != "sub" => (arg(2), x),
                _ => return None,
            };
            match (op, k) {
                ("mul", 0) => to("li", vec![d, "0".into()]),
                ("mul", 1) | ("add" | "sub", 0) => to("mv", vec![d, r]),
                ("mul", _) => pow3_exponent(k).and_then(|e| to("shi", vec![d, r, e.to_string()])),
                ("add", _) if fits(k) => to("addi", vec![d, r, k.to_string()]),
                ("sub", _) if fits(k) => to("addi", vec![d, r, (-k).to_string()]),
                _ => None,
            }
        }
        "addi" if into => {
            let k: i128 = args[2].parse().ok()?;
            match known.get(&args[1]) {
                Some(Known::Constant(x)) => to("li", vec![d, wrap(x + k).to_string()]),
                _ if k == 0 => to("mv", vec![d, arg(1)]),
                Some(Known::Offset(base, j)) if fits(j + k) => {
                    to("addi", vec![d, base.clone(), (j + k).to_string()])
                }
                _ => None,
            }
        }
        "shi" if into && args[2] == "0" => to("mv", vec![d, arg(1)]),
        // Negation never wraps: the range is symmetric (isa.md 7.1).
        "neg" if into => c(&args[1]).and_then(|x| to("li", vec![d, (-x).to_string()])),
        "lw" | "lt" | "bld" | "blds" | "sw" | "st" | "bst" => {
            let at = &args[1];
            let open = at.find('(')?;
            let off: i128 = if open == 0 { 0 } else { at[..open].parse().ok()? };
            let Known::Offset(base, j) = known.get(base_of(at)?)? else { return None };
            if !fits(off + j) {
                return None;
            }
            to(op, vec![d, format!("{}({base})", off + j)])
        }
        _ if BRANCH2.contains(&op) => {
            let (x, y) = (c(&args[0]), c(&args[1]));
            let taken = if args[0] == args[1] {
                Some(compare(op, 0, 0))
            } else {
                x.zip(y).map(|(x, y)| compare(op, x, y))
            };
            match (taken, x, y) {
                (Some(true), ..) => to("j", vec![arg(2)]),
                (Some(false), ..) => Some(None),
                (None, _, Some(0)) => to(&format!("{op}z"), vec![arg(0), arg(2)]),
                // 0 op y is y op' 0, op' the compare turned round.
                (None, Some(0), _) => {
                    let turned = match op {
                        "blt" => "bgtz",
                        "bgt" => "bltz",
                        "ble" => "bgez",
                        "bge" => "blez",
                        _ => return to(&format!("{op}z"), vec![arg(1), arg(2)]),
                    };
                    to(turned, vec![arg(1), arg(2)])
                }
                _ => None,
            }
        }
        _ if BRANCH1.contains(&op) => {
            let x = c(&args[0])?;
            if compare(&op[..op.len() - 1], x, 0) { to("j", vec![arg(1)]) } else { Some(None) }
        }
        _ => None,
    }
}

/// Whether branch `op` (`beq` .. `bgt`) is taken on `x` and `y`.
fn compare(op: &str, x: i128, y: i128) -> bool {
    match op {
        "beq" => x == y,
        "bne" => x != y,
        "blt" => x < y,
        "bge" => x >= y,
        "ble" => x <= y,
        "bgt" => x > y,
        other => unreachable!("not a branch: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{clean, dead_code, ir_line, parse, vreg};
    use super::*;

    /// `body` cleaned up as `finish` begins, as IR lines, with one
    /// result in a0.
    fn folded_body(body: &[String]) -> Vec<String> {
        let mut lines = parse(body.to_vec());
        clean(&mut lines);
        dead_code(&mut lines, 1);
        lines.iter().map(ir_line).filter(|l| !l.trim().is_empty()).collect()
    }

    fn ops(lines: &[String]) -> Vec<String> {
        lines.iter().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect()
    }

    /// Constants fold into the instructions that use them: an add of 0
    /// is the value itself, of a small constant an `addi`, chains of
    /// `addi` one, a multiply by 3^k a shift, and a constant negated a
    /// constant.
    #[test]
    fn constants_fold_into_their_uses() {
        let v = |n| vreg(n);
        let body = vec![
            format!("        mv    {}, a0", v(1)),
            format!("        li    {}, 0", v(2)),
            format!("        add   {}, {}, {}", v(3), v(1), v(2)),
            format!("        li    {}, 19683", v(4)),
            format!("        mul   {}, {}, {}", v(5), v(4), v(3)),
            format!("        li    {}, 1", v(6)),
            format!("        add   {}, {}, {}", v(7), v(5), v(6)),
            format!("        addi  {}, {}, 2", v(8), v(7)),
            format!("        lw    {}, 3({})", v(9), v(8)),
            format!("        li    {}, 4", v(10)),
            format!("        neg   {}, {}", v(11), v(10)),
            format!("        sub   {}, {}, {}", v(12), v(9), v(11)),
            format!("        mv    a0, {}", v(12)),
        ];
        let out = ops(&folded_body(&body));
        let want = [
            format!("mv {}, a0", v(1)),
            format!("shi {}, {}, 9", v(5), v(1)),
            format!("lw {}, 6({})", v(9), v(5)),
            format!("addi {}, {}, 4", v(12), v(9)),
            format!("mv a0, {}", v(12)),
        ];
        assert_eq!(out, want);
    }

    /// A branch on constants, or on one register against itself, is
    /// decided: taken, it is a jump; never taken, it goes. A compare
    /// with a constant 0 branches on the other register.
    #[test]
    fn constant_branches_are_decided() {
        let v = |n| vreg(n);
        let body = vec![
            format!("        mv    {}, a0", v(1)),
            format!("        li    {}, 0", v(2)),
            format!("        li    {}, 12", v(3)),
            format!("        bltz  {}, f$oob", v(2)),
            format!("        bgt   {}, {}, f$oob", v(3), v(3)),
            format!("        bge   {}, {}, f$oob", v(2), v(3)),
            format!("        blt   {}, {}, f$oob", v(1), v(2)),
            format!("        bgt   {}, {}, f$oob", v(2), v(1)),
            format!("        beq   {}, {}, f$1", v(3), v(3)),
            format!("        mv    a0, {}", v(1)),
            "f$1:".to_string(),
            format!("        mv    a0, {}", v(1)),
        ];
        let out = ops(&folded_body(&body));
        let want = [
            format!("mv {}, a0", v(1)),
            format!("bltz {}, f$oob", v(1)),
            format!("bltz {}, f$oob", v(1)),
            "j f$1".to_string(),
            format!("mv a0, {}", v(1)),
            "f$1:".to_string(),
            format!("mv a0, {}", v(1)),
        ];
        assert_eq!(out, want);
    }

    /// What folds keeps the machine's values: sums and products of
    /// constants wrap as a word does, a constant too large for an
    /// immediate stays in a register, and division is never folded,
    /// since one by zero traps.
    #[test]
    fn folds_keep_the_wrap_and_the_traps() {
        let v = |n| vreg(n);
        let max = WORD_MAX.to_string();
        let big = (IMM_MAX + 1).to_string();
        let body = vec![
            format!("        mv    {}, a0", v(1)),
            format!("        li    {}, {max}", v(2)),
            format!("        li    {}, 1", v(3)),
            format!("        add   {}, {}, {}", v(4), v(2), v(3)),
            format!("        li    {}, {big}", v(5)),
            format!("        add   {}, {}, {}", v(6), v(1), v(5)),
            format!("        li    {}, 0", v(7)),
            format!("        div   {}, {}, {}", v(8), v(1), v(7)),
            format!("        add   {}, {}, {}", v(9), v(4), v(6)),
            format!("        add   {}, {}, {}", v(10), v(9), v(8)),
            format!("        mv    a0, {}", v(10)),
        ];
        let out = ops(&folded_body(&body));
        assert!(out.contains(&format!("li {}, {}", v(4), -WORD_MAX)), "{out:#?}");
        assert!(out.contains(&format!("li {}, {big}", v(5))), "{out:#?}");
        assert!(out.contains(&format!("add {}, {}, {}", v(6), v(1), v(5))), "{out:#?}");
        assert!(out.contains(&format!("div {}, {}, {}", v(8), v(1), v(7))), "{out:#?}");
    }

    /// A register written once but read before its write in line order
    /// (a loop's next turn would read the last turn's value) is not taken
    /// as known: the add that reads it first stays an add.
    #[test]
    fn a_register_read_before_its_write_is_not_folded() {
        let body = [
            "        li    %s, 0",
            "f$L:",
            "        add   %s, %s, %k",
            "        li    %k, 4",
            "        blt   %s, a0, f$L",
            "        mv    a0, %s",
        ]
        .map(String::from)
        .to_vec();
        let out = ops(&folded_body(&body));
        assert!(out.contains(&"add %s, %s, %k".to_string()), "{out:#?}");
    }
}
