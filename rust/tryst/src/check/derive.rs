//! Derive and the compiler-known traits in the checker (docs/tryst.md
//! section 15): which prelude traits the compiler knows, what each struct
//! and enum derives, and that its fields have it.

use super::*;
use crate::types::{Derived, missing};

impl Checker<'_> {
    /// Finds the prelude's compiler-known traits, `Drop`, `UnsafeCell`,
    /// `Option`, `Result`, `Order`, `Vec`, `Box` and `String`.
    pub(super) fn known_items(&mut self) {
        for (i, (path, item)) in self.p.items.iter().enumerate() {
            if path.len() != 2 || path[0] != PRELUDE {
                continue;
            }
            match item {
                Item::Trait(_) if path[1] == "Sync" => self.sync = Some(ItemId(i)),
                Item::Trait(_) if path[1] == "Drop" => self.drop = Some(ItemId(i)),
                Item::Trait(_) if path[1] == "Iterator" => self.iterator = Some(ItemId(i)),
                Item::Struct(_) if path[1] == "Range" => self.range = Some(ItemId(i)),
                Item::Trait(_) => {
                    if let Some(d) = Derived::from_name(&path[1]) {
                        self.known.insert(ItemId(i), d);
                    }
                }
                Item::Struct(_) if path[1] == "Vec" => self.adts.heap.vec = Some(ItemId(i)),
                Item::Struct(_) if path[1] == "Box" => self.adts.heap.boxed = Some(ItemId(i)),
                Item::Struct(_) if path[1] == "String" => self.adts.heap.string = Some(ItemId(i)),
                Item::Struct(_) if path[1] == "UnsafeCell" => self.unsafe_cell = Some(ItemId(i)),
                Item::Enum(_) if path[1] == "Option" => self.option = Some(ItemId(i)),
                Item::Enum(_) if path[1] == "Result" => self.result = Some(ItemId(i)),
                Item::Enum(_) if path[1] == "Order" => self.order = Some(ItemId(i)),
                _ => {}
            }
        }
    }

    pub(super) fn known_trait(&self, d: Derived) -> ItemId {
        *self.known.iter().find(|(_, k)| **k == d).expect("the prelude declares it").0
    }

    /// What each struct and enum derives, each name once, `Ord` only with
    /// `Eq`, since an order needs equality; then that its fields have it, assuming its own type
    /// parameters do (a generic type's derive holds when its arguments
    /// have it).
    pub(super) fn derive_all(&mut self) -> R<()> {
        for (i, (_, item)) in self.p.items.iter().enumerate() {
            let (attrs, line) = match item {
                Item::Struct(s) => (&s.attrs, s.line),
                Item::Enum(e) => (&e.attrs, e.line),
                _ => continue,
            };
            let id = ItemId(i);
            self.in_item(id, |c| {
                let mut list = Vec::new();
                for Attr::Derive(names) in attrs {
                    for n in names {
                        // The parser refuses a name that cannot be derived.
                        let d = Derived::from_name(n).expect("a derivable trait");
                        if list.contains(&d) {
                            return c.err(line, format!("`{n}` is derived twice"));
                        }
                        list.push(d);
                    }
                }
                if list.contains(&Derived::Ord) && !list.contains(&Derived::Eq) {
                    return c.err(line, "`Ord` needs `Eq` derived too: write `#[derive(Eq, Ord)]`");
                }
                // Ruling R: what is `Copy` is `Clone`.
                if list.contains(&Derived::Copy) && !list.contains(&Derived::Clone) {
                    return c.err(
                        line,
                        "`Copy` needs `Clone` derived too: write `#[derive(Copy, Clone)]`",
                    );
                }
                if !list.is_empty() {
                    c.derives.insert(id, list);
                }
                Ok(())
            })?;
        }
        let mut derived: Vec<(ItemId, Vec<Derived>)> =
            self.derives.iter().map(|(k, v)| (*k, v.clone())).collect();
        derived.sort_by_key(|(k, _)| *k);
        for (id, list) in derived {
            for d in list {
                self.in_item(id, |c| c.fields_have(id, d))?;
            }
        }
        Ok(())
    }

    /// Refuses `d` derived on `id` when a field lacks it.
    fn fields_have(&self, id: ItemId, d: Derived) -> R<()> {
        let (line, fields): (usize, Vec<(String, &Field)>) = match &self.p.items[id.0].1 {
            Item::Struct(s) => (
                s.line,
                self.adts.structs[&id].iter().map(|f| (format!("`{}`", f.name), f)).collect(),
            ),
            Item::Enum(e) => (
                e.line,
                self.adts.enums[&id]
                    .iter()
                    .zip(&e.variants)
                    .flat_map(|(fs, v)| {
                        fs.iter().map(move |f| (format!("`{}` of `{}`", f.name, v.name), f))
                    })
                    .collect(),
            ),
            _ => unreachable!("only a struct or an enum derives"),
        };
        let own = |t: &Ty, d2: Derived| {
            matches!(t, Ty::Param(item, _) if *item == id) && super::traits::implies(d, d2)
        };
        for (what, f) in fields {
            if let Some(part) = missing(&f.ty, d, &self.derives, &own) {
                let n = self.p.items[id.0].0.last().expect("named");
                let why = if part == f.ty {
                    format!("which is not `{}`", d.name())
                } else {
                    format!("and `{}` is not `{}`", self.show(&part), d.name())
                };
                let shown = self.show(&f.ty);
                let a = if shown.starts_with(['A', 'E', 'I', 'O', 'U']) { "an" } else { "a" };
                return self.err(
                    line,
                    format!(
                        "`{n}` cannot derive `{}`: field {what} is {a} `{shown}`, {why}{}",
                        d.name(),
                        self.instead(&part, d)
                    ),
                );
            }
        }
        Ok(())
    }
}
