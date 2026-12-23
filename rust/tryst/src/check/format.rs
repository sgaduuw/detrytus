//! `format`, `write` and the print forms (docs/tryst.md section 31): the
//! format, a string literal, read into pieces, and each value matched to
//! its place in it. What a form calls is settled here, as a `Form`, which
//! the instances (crate::lower::mono) and lowering both read.

use super::*;
use crate::resolve::{PRELUDE, Path};

/// The form called `name`, if there is one.
pub(crate) fn form(name: &str) -> Option<&'static str> {
    ["format", "write", "print", "println", "eprint", "eprintln"].into_iter().find(|f| *f == name)
}

/// The calls one use of a form makes, in order, after its values are
/// worked out.
#[derive(Debug)]
pub struct Form {
    /// Makes the writer, where the form does not take one.
    pub start: Option<Callee>,
    pub steps: Vec<(Step, Callee)>,
    /// Ends the printing: takes the writer.
    pub end: Option<Callee>,
}

/// What one call writes; a value is an index into the form's arguments.
#[derive(Debug)]
pub enum Step {
    /// Trytes of the format.
    Text(Vec<i64>),
    /// A value that is itself text.
    Slice(usize),
    /// A value, by its `Show`.
    Value(usize),
    /// A `Word` or a `Tryte` with a width.
    Padded(usize, Width),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Width {
    pub zeros: bool,
    pub width: i64,
}

/// A part of a format: text, or the place of a value and the character,
/// from 1, it is at.
#[derive(Debug, PartialEq, Eq)]
enum Piece {
    Text(Vec<i64>),
    Value(Option<Width>, usize),
}

const SPECIFIERS: &str = "a format has `{}`, `{:>N}`, `{:0N}`, `{{` and `}}`";

/// The pieces of the format `lit`, or what is wrong in it.
fn pieces(lit: &[i64]) -> Result<Vec<Piece>, String> {
    // A character is one tryte, or a negative lead and the one after it,
    // which may have any character's number.
    let mut chars: Vec<&[i64]> = Vec::new();
    let mut rest = lit;
    while let Some(&t) = rest.first() {
        let (c, after) = rest.split_at(if t < 0 { 2.min(rest.len()) } else { 1 });
        chars.push(c);
        rest = after;
    }
    let is = |i: usize, c: char| chars.get(i).is_some_and(|t| **t == [c as i64]);
    let (mut out, mut text) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < chars.len() {
        let brace = is(i, '{') || is(i, '}');
        if !brace || chars.get(i + 1) == Some(&chars[i]) {
            text.extend(chars[i]);
            i += if brace { 2 } else { 1 };
            continue;
        }
        let at = i + 1;
        let end = (i..chars.len()).find(|&j| is(j, '}'));
        let (true, Some(end)) = (is(i, '{'), end) else {
            let c = if is(i, '{') { '{' } else { '}' };
            return Err(format!(
                "the `{c}` at character {at} of the format is alone: write `{c}{c}` for a brace"
            ));
        };
        let inside: String = chars[i + 1..end]
            .iter()
            .map(|c| match c {
                [t] => u32::try_from(*t).ok().and_then(char::from_u32).unwrap_or('?'),
                _ => '?',
            })
            .collect();
        let width = if inside.is_empty() {
            None
        } else {
            Some(width(&inside).ok_or_else(|| {
                format!(
                    "`{{{inside}}}` at character {at} of the format is no specifier: {SPECIFIERS}"
                )
            })?)
        };
        if !text.is_empty() {
            out.push(Piece::Text(std::mem::take(&mut text)));
        }
        out.push(Piece::Value(width, at));
        i = end + 1;
    }
    if !text.is_empty() {
        out.push(Piece::Text(text));
    }
    Ok(out)
}

/// `:>N` or `:0N`, N from 1.
fn width(inside: &str) -> Option<Width> {
    let (zeros, n) = match inside.strip_prefix(":0") {
        Some(n) => (true, n),
        None => (false, inside.strip_prefix(":>")?),
    };
    if !n.bytes().all(|b| b.is_ascii_digit()) || n.starts_with('0') {
        return None;
    }
    let width = n.parse().ok().filter(|&w| i128::from(w) <= crate::lex::WORD_MAX)?;
    Some(Width { zeros, width })
}

impl Checker<'_> {
    /// A use of the form `b`, recorded under `id`.
    #[inline(never)]
    pub(super) fn format(&mut self, id: ExprId, b: &str, args: &[Arg], line: usize) -> R<Ty> {
        let takes_writer = b == "write";
        let first = usize::from(takes_writer);
        let Some(lit) = args.get(first) else {
            let what = if takes_writer { "a writer and a format" } else { "a format" };
            return self.err(line, format!("`{b}` takes {what}, then the values it names"));
        };
        let ExprKind::Str(text) = &lit.expr.kind else {
            return self.err(
                lit.expr.line,
                format!("`{b}` takes its format as a string literal: `{b}({}\"{{}}\", x)` writes any value", if takes_writer { "inout w, " } else { "" }),
            );
        };
        if let Some(a) = args[first..].iter().find(|a| a.inout) {
            return self.err(a.expr.line, format!("`{b}` takes no `inout` argument here"));
        }
        self.expect(&lit.expr, &Ty::Slice(Box::new(Ty::Tryte)))?;
        let mut pieces = match pieces(text) {
            Ok(p) => p,
            Err(why) => return self.err(lit.expr.line, why),
        };
        if b.ends_with("ln") {
            match pieces.last_mut() {
                Some(Piece::Text(t)) => t.push('\n' as i64),
                _ => pieces.push(Piece::Text(vec!['\n' as i64])),
            }
        }
        let (start, end) = match b {
            "write" => (None, None),
            "format" => (Some("format_start"), None),
            "print" | "println" => (Some("print_start"), Some("print_end")),
            _ => (Some("eprint_start"), Some("print_end")),
        };
        let start = start.map(|f| self.library_call(f, None, line)).transpose()?;
        let end = end.map(|f| self.library_call(f, None, line)).transpose()?;
        let writer = match &start {
            Some(c) => self.sigs[&c.item].ret.clone(),
            None => self.writer(&args[0])?,
        };
        let write = self.trait_call("Writer", "write", &[&writer], line)?;
        let mut values = first + 1..args.len();
        let mut steps = Vec::new();
        for p in pieces {
            let (width, at) = match p {
                Piece::Text(t) => {
                    steps.push((Step::Text(t), write.clone()));
                    continue;
                }
                Piece::Value(width, at) => (width, at),
            };
            let Some(i) = values.next() else {
                return self.err(
                    lit.expr.line,
                    format!("nothing is given for the value at character {at} of the format"),
                );
            };
            let e = &args[i].expr;
            let ty = self.expr(e, None)?;
            let step = match (&ty, width) {
                // Never reached, and so neither is the writing.
                (Ty::Never, _) => continue,
                (Ty::Word | Ty::Tryte, Some(w)) => {
                    (Step::Padded(i, w), self.library_call("pad", Some(&writer), e.line)?)
                }
                (_, Some(_)) => {
                    return self.err(
                        e.line,
                        format!(
                            "the width at character {at} of the format is for a `Word` or a `Tryte`, not `{}`",
                            self.show(&ty)
                        ),
                    );
                }
                (Ty::Slice(of), None) if **of == Ty::Tryte => (Step::Slice(i), write.clone()),
                (Ty::Slice(_), None) => {
                    return self.err(
                        e.line,
                        format!(
                            "`Show::show` needs `{}` to be `Show`, and it is not (the value at character {at} of the format): of slices, only text can be written",
                            self.show(&ty)
                        ),
                    );
                }
                (_, None) => {
                    let show = self.trait_call("Show", "show", &[&writer, &ty], e.line);
                    let show = show.map_err(|mut e| {
                        e.message += &format!(" (the value at character {at} of the format)");
                        e
                    })?;
                    (Step::Value(i), show)
                }
            };
            steps.push(step);
        }
        if let Some(i) = values.next() {
            return self.err(
                args[i].expr.line,
                format!(
                    "the format has a place for {}, and this is one more",
                    plural(i - first - 1, "value")
                ),
            );
        }
        self.forms.insert(id, Form { start, steps, end });
        Ok(if b == "format" { writer } else { Ty::Unit })
    }

    /// The type of the writer `a` that `write` is given.
    fn writer(&mut self, a: &Arg) -> R<Ty> {
        if !a.inout {
            return self.err(
                a.expr.line,
                "`write` takes its writer inout: write `inout` before the argument",
            );
        }
        let ty = self.expr(&a.expr, None)?;
        self.mutable_place(&a.expr, "passed `inout`")?;
        Ok(ty)
    }

    /// The library's item called `name`.
    fn library(&self, name: &str) -> ItemId {
        let named =
            |(path, _): &(Path, Item)| path.len() == 2 && path[0] == PRELUDE && path[1] == name;
        ItemId(self.p.items.iter().position(named).expect("an item of src/library/show.tst"))
    }

    /// The library's function `name`, at the writer it takes if it is
    /// generic.
    fn library_call(&mut self, name: &str, writer: Option<&Ty>, line: usize) -> R<Callee> {
        let id = self.library(name);
        let inst = self.begin(name, id, None, false);
        self.callee_at(Def::Fn(id), inst, writer.as_slice(), line)
    }

    /// The one method of the library's trait `name`, its own type
    /// parameters and then `Self` being `args`.
    fn trait_call(&mut self, name: &str, method: &str, args: &[&Ty], line: usize) -> R<Callee> {
        let id = self.library(name);
        let inst = self.begin(&format!("{name}::{method}"), id, Some(0), true);
        self.callee_at(Def::TraitMethod(id, 0), inst, args, line)
    }

    fn callee_at(&mut self, item: Def, inst: infer::Inst, args: &[&Ty], line: usize) -> R<Callee> {
        for (open, ty) in inst.args.clone().iter().zip(args) {
            self.unify(open, ty);
        }
        let type_args = self.finish(inst, line)?;
        Ok(Callee { item, type_args, orders: Vec::new() })
    }
}
