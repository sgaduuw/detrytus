//! `run --profile FILE`: how many steps each function ran, from what the
//! harts report as they execute (as `--mix` counts), written once at the
//! end. Only self steps: a call's callee takes its own.
//!
//! A row is a function in a mode (the ring's tag, as `--trace` prints it).
//! Kernel code and code that runs untranslated is named from the image's
//! labels, the nearest at or below the pc. User code (ring -1, translated)
//! is keyed by its address space too, as two programs' code shares
//! addresses, and named from the `--symbols` files, if one covers it.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::mix::percent;
use crate::program::Program;

/// Labels by address, for finding the nearest one at or below a pc.
#[derive(Default)]
pub struct Labels(Vec<(i64, String)>);

impl Labels {
    /// Where several labels share an address the first listed wins, as the
    /// debugger names it. Local labels are left out, so what follows one
    /// is charged to the function before it, an inlined tail to its caller.
    pub fn new(labels: &[(String, i64)]) -> Self {
        let names = labels.iter().map(|(name, _)| name.as_str()).collect();
        let mut by_addr = BTreeMap::new();
        for (name, addr) in labels {
            if !is_local(name, &names) {
                by_addr.entry(*addr).or_insert(name);
            }
        }
        Labels(by_addr.into_iter().map(|(a, n)| (a, n.clone())).collect())
    }

    /// The function `pc` is in: the nearest label at or below it.
    fn function(&self, pc: i64) -> Option<&str> {
        let i = self.0.partition_point(|(addr, _)| *addr <= pc);
        Some(&self.0.get(i.checked_sub(1)?)?.1)
    }
}

/// A compiler's local label, among the program's `labels`: rustc's
/// `.L3.0`, the ll translator's `f$L3`, `f$S1` and `f$ret`, tc's and
/// tryst's `f$12`, tryst's `f$br3$1`, and what the inliner made of a
/// callee's, as `callee$12_3` and `callee$ret_3`. A constant's label is no
/// function either: tc's `str$1`, tryst's `.tryst$str$1`. A name with
/// another tail, such as `ll$udiv64`, is one.
///
/// So is an instance of a generic Tryst function, whose symbol can end the
/// same way: `deep$$0Word$5Word$1` takes a `(Word, Word)`. A local label's
/// function is a label too, and what is before that `$1` is none. An
/// inlined callee may be gone, but only a function or type with such a name
/// of its own (`ret_3`) gives a symbol that ends as its labels do.
fn is_local(name: &str, labels: &HashSet<&str>) -> bool {
    let number = |t: &str| !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit());
    if name.starts_with(".L") {
        return true;
    }
    let Some((function, tail)) = name.rsplit_once('$') else { return false };
    let (kind, copies) = tail.split_once('_').map_or((tail, None), |(k, c)| (k, Some(c)));
    let local = kind == "ret" || number(kind.strip_prefix(['L', 'S']).unwrap_or(kind));
    let owned = || {
        labels.contains(function)
            || function.strip_suffix("$br3").is_some_and(|f| labels.contains(f))
    };
    let constant = number(tail) && (function == "str" || function.starts_with('.'));
    local && (constant || copies.map_or_else(owned, |c| c.split('_').all(number)))
}

/// What `--symbols` gave for one program.
pub struct Symbols {
    /// The address space it names.
    space: i64,
    labels: Labels,
}

impl Symbols {
    pub fn new(space: i64, program: &Program) -> Self {
        Symbols { space, labels: Labels::new(&program.labels) }
    }

    fn function(&self, space: i64, pc: i64) -> Option<&str> {
        (self.space == space).then(|| self.labels.function(pc)).flatten()
    }
}

/// An address as hex, with the sign in front when it has one.
fn hex(addr: i64) -> String {
    let sign = if addr < 0 { "-" } else { "" };
    format!("{sign}0x{:x}", addr.unsigned_abs())
}

#[derive(Default)]
pub struct Profile {
    /// Steps by ring, address space (None while translation is off) and pc.
    steps: HashMap<(i64, Option<i64>, i64), u64>,
    harts: BTreeMap<i64, u64>,
}

impl Profile {
    /// Count a step `hart` took at `pc`, in `ring` and `space` as it began.
    pub fn add(&mut self, hart: i64, ring: i64, space: Option<i64>, pc: i64) {
        *self.steps.entry((ring, space, pc)).or_default() += 1;
        *self.harts.entry(hart).or_default() += 1;
    }

    /// The table, most steps first, then the totals.
    pub fn report(&self, kernel: &Labels, user: &[Symbols]) -> String {
        let mut rows: HashMap<(i64, String), u64> = HashMap::new();
        for (&(ring, space, pc), &count) in &self.steps {
            let name = match space {
                Some(s) if ring < 0 => {
                    let found = user.iter().find_map(|u| u.function(s, pc));
                    format!("space {s}, {}", found.map_or_else(|| hex(pc), str::to_string))
                }
                _ => kernel.function(pc).map_or_else(|| hex(pc), str::to_string),
            };
            *rows.entry((ring, name)).or_default() += count;
        }
        let total: u64 = self.harts.values().sum();
        let mut rows: Vec<_> = rows.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.1.cmp(&b.0.1)).then(b.0.0.cmp(&a.0.0)));
        let mut out = format!("profile: {total} steps\n\n");
        out += &format!("{:>12} {:>7}  {:<4}  name\n", "steps", "share", "mode");
        for ((ring, name), count) in &rows {
            let share = percent(*count, total);
            out += &format!("{count:>12} {share:>7}  {:<4}  {name}\n", format!("r{ring:+}"));
        }
        let mut modes: BTreeMap<i64, u64> = BTreeMap::new();
        for ((ring, _), count) in &rows {
            *modes.entry(-ring).or_default() += count;
        }
        out += &format!("\n{:>12} {:>7}  mode\n", "steps", "share");
        for (ring, count) in modes {
            out += &format!("{count:>12} {:>7}  r{:+}\n", percent(count, total), -ring);
        }
        out += &format!("\n{:>12}  hart\n", "steps");
        for (hart, count) in &self.harts {
            out += &format!("{count:>12}  {hart}\n");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(names: &[(&str, i64)]) -> Labels {
        Labels::new(&names.iter().map(|(n, a)| (n.to_string(), *a)).collect::<Vec<_>>())
    }

    #[test]
    fn a_functions_local_labels_are_part_of_it() {
        let l = labels(&[
            ("f", 0),
            ("f$L3", 9),
            ("f$S1", 12),
            ("f$ret", 15),
            (".L1.0", 18),
            // Runtime functions that merely contain a $ are functions.
            ("ll$udiv64", 30),
        ]);
        for pc in [0, 9, 12, 15, 18, 27] {
            assert_eq!(l.function(pc), Some("f"), "pc {pc}");
        }
        assert_eq!(l.function(30), Some("ll$udiv64"));
        assert_eq!(l.function(-1), None);
    }

    /// tc and tryst number their local labels (`main$1`: `new_label` in
    /// tc's codegen.rs and tryst's lower.rs). tc's inliner leaves a copied
    /// callee's labels in its caller (`ab$1_1`, `ab$ret_1`: alloc.rs
    /// `inline`), where they label the caller's own code after the copy.
    /// All of these steps are the caller's.
    #[test]
    fn numbered_and_inlined_local_labels_are_part_of_their_function() {
        let l = labels(&[
            ("main", 0),
            ("main$1", 3),
            ("ab$1_1", 12),
            ("ab$ret_1", 12),
            ("main$2", 18),
            ("ll$udiv64", 30),
        ]);
        for pc in [0, 3, 12, 15, 18] {
            assert_eq!(l.function(pc), Some("main"), "pc {pc}");
        }
        assert_eq!(l.function(30), Some("ll$udiv64"));
    }

    /// An instance of a generic Tryst function has its type arguments in
    /// its symbol, which can end as a local label does: `(Word, Word)` is
    /// `$0Word$5Word$1` (`spell` in tryst's lower/mono.rs), and a struct
    /// may be called `L3` or `ret`.
    #[test]
    fn an_instance_is_a_function_whatever_its_symbol_ends_in() {
        let l = labels(&[
            ("look", 0),
            ("look$1", 3),
            ("deep$$0Word$5Word$1", 9),
            ("deep$$0Word$5Word$1$1", 12),
            ("deep$$0Word$5Word$1$ret", 15),
            ("wide$L3", 18),
            ("wide$L3$2", 21),
            ("wide$ret", 24),
            ("wide$br3", 27),
            ("wide$br3$1", 30),
        ]);
        for (pc, want) in [
            (0, "look"),
            (3, "look"),
            (9, "deep$$0Word$5Word$1"),
            (12, "deep$$0Word$5Word$1"),
            (15, "deep$$0Word$5Word$1"),
            (18, "wide$L3"),
            (21, "wide$L3"),
            (24, "wide$ret"),
            (30, "wide$br3"),
        ] {
            assert_eq!(l.function(pc), Some(want), "pc {pc}");
        }
    }

    /// The rest of what the compilers number: where a `br3` too far from
    /// its arms is reported, constants, and copies of copies, whose own
    /// function may be gone.
    #[test]
    fn other_numbered_labels_are_no_functions() {
        let l = labels(&[
            ("f", 0),
            ("f$br3$1", 3),
            ("get$$0Word$1$1_7_2", 6),
            ("str$1", 9),
            (".tryst$str$1", 12),
            (".k$tryst$flt$1", 15),
        ]);
        for pc in [0, 3, 6, 9, 12, 15] {
            assert_eq!(l.function(pc), Some("f"), "pc {pc}");
        }
    }

    /// Names a program may give its own functions, in a crate `text` or
    /// `str` or a section `srv`.
    #[test]
    fn a_function_named_like_a_label_is_a_function() {
        let names = ["text$cut_2", "text$ret_code", "str$cut", "str$ret", "srv", "srv$cut", ".foo"];
        let at: Vec<_> = names.iter().zip((0..).step_by(3)).map(|(n, a)| (*n, a)).collect();
        let l = labels(&at);
        for (name, pc) in at {
            assert_eq!(l.function(pc), Some(name));
        }
    }
}
