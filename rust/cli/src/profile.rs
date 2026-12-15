//! `run --profile FILE`: how many steps each function ran, from what the
//! harts report as they execute (as `--mix` counts), written once at the
//! end. Only self steps: a call's callee takes its own.
//!
//! A row is a function in a mode (the ring's tag, as `--trace` prints it).
//! Kernel code and code that runs untranslated is named from the image's
//! labels, the nearest at or below the pc. User code (ring -1, translated)
//! is keyed by its address space too, as two programs' code shares
//! addresses, and named from the `--symbols` files, if one covers it.

use std::collections::{BTreeMap, HashMap};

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
        let mut by_addr = BTreeMap::new();
        for (name, addr) in labels {
            if !is_local(name) {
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

/// A compiler's local label: rustc's `.L3.0`, the ll translator's `f$L3`,
/// `f$S1` and `f$ret`, tc's and tryst's `f$12`, and tc's inliner's
/// `callee$12_3` and `callee$ret_3`. A name with another tail, such as
/// `ll$udiv64`, is a function.
fn is_local(name: &str) -> bool {
    let numbers =
        |t: &str| t.split('_').all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
    if name.starts_with(".L") {
        return true;
    }
    let Some((_, tail)) = name.rsplit_once('$') else { return false };
    tail == "ret"
        || tail.strip_prefix("ret_").is_some_and(numbers)
        || tail.strip_prefix(['L', 'S']).is_some_and(numbers)
        || numbers(tail)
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
}
