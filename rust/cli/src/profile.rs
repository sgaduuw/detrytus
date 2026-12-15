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
    /// debugger names it.
    pub fn new(labels: &[(String, i64)]) -> Self {
        let mut by_addr = BTreeMap::new();
        for (name, addr) in labels {
            // rustc's own local labels (`.L3.0`) are not functions.
            if name.starts_with(".L") {
                continue;
            }
            by_addr.entry(*addr).or_insert(name);
        }
        Labels(by_addr.into_iter().map(|(a, n)| (a, n.clone())).collect())
    }

    /// The function `pc` is in: the nearest label's name, the local label
    /// suffix of the compilers (`f$L3`, `f$S1`) taken off.
    fn function(&self, pc: i64) -> Option<&str> {
        let i = self.0.partition_point(|(addr, _)| *addr <= pc);
        let name = &self.0.get(i.checked_sub(1)?)?.1;
        Some(match name.rfind('$') {
            Some(at) if is_local(&name[at + 1..]) => &name[..at],
            _ => name,
        })
    }
}

/// `L3`, `S12` or `ret`: the tail of a compiler's local label.
fn is_local(suffix: &str) -> bool {
    let mut chars = suffix.chars();
    suffix == "ret"
        || matches!(chars.next(), Some('L' | 'S'))
            && !chars.as_str().is_empty()
            && chars.all(|c| c.is_ascii_digit())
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
}
