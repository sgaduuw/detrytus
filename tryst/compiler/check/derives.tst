// What each struct and enum derives, and what has the traits that are
// derived (check/derive.rs, `missing` in types.rs, check/heap_place.rs;
// docs/tryst.md section 15). Such a trait is known by its name.

use checker::Checker;
use front::fault::Fault;
use front::fault::refuse;
use front::known::CLONE;
use front::known::COPY;
use front::known::EQUALS;
use front::known::ORDERS;
use front::load::Program;
use front::syntax::Item;
use front::syntax::NO;
use front::syntax::Parts;
use front::syntax::TraitDef;
use front::syntax::TypeDef;
use names::is_prelude;
use names::item_name;
use table::TRYTE;
use table::Type;

impl Checker {
    pub fn known_items(inout self, p: Program) {
        for i in p.tree.items[..].indices() {
            if !is_prelude(p, p.modules[self.defs.item_mod[i]].path) { continue; }
            let Item::Struct(TypeDef { name, .. }) | Item::Enum(TypeDef { name, .. }) | Item::Trait(TraitDef { name, .. })
                = p.tree.items[i] else { continue; };
            let name = p.names.text(name);
            if name.same("Vec") { self.vec = i; }
            if name.same("Box") { self.boxed = i; }
            if name.same("String") { self.string = i; }
            if name.same("Sync") { self.sync = i; }
            if name.same("Drop") { self.drop = i; }
            if name.same("Order") { self.order = i; }
        }
    }

    // Each name once, `Ord` only with `Eq`, since an order needs equality,
    // and what is `Copy` is `Clone`; then that the fields have it, if its
    // own type parameters do.
    pub fn derive_all(inout self, p: Program) -> Result[(), Fault] {
        for i in p.tree.items[..].indices() {
            let Item::Struct(t) | Item::Enum(t) = p.tree.items[i] else { continue; };
            self.enter(i);
            let mut list: Vec[Word] = Vec::new();
            for names in p.tree.lists.row(t.derives) {
                for d in p.tree.lists.row(names) {
                    if list[..].any(fn(x) x == d) {
                        return refuse(t.line, format("`{}` is derived twice", p.names.text(d)));
                    }
                    list.push(d);
                }
            }
            let has = fn(d: Word) list[..].any(fn(x) x == d);
            if has(ORDERS) && !has(EQUALS) {
                return refuse(t.line, String::of("`Ord` needs `Eq` derived too: write `#[derive(Eq, Ord)]`"));
            }
            if has(COPY) && !has(CLONE) {
                return refuse(t.line, String::of("`Copy` needs `Clone` derived too: write `#[derive(Copy, Clone)]`"));
            }
            self.derives[i] = self.derived.add(list[..]);
        }
        for i in p.tree.items[..].indices() {
            self.enter(i);
            for d in self.derived.row(self.derives[i]) { self.fields_have(p, i, d)?; }
        }
        Ok(())
    }

    // Refuses `d` derived on `item` when a field lacks it.
    fn fields_have(self, p: Program, item: Word, d: Word) -> Result[(), Fault] {
        let Item::Struct(t) | Item::Enum(t) = p.tree.items[item] else { return Ok(()); };
        let lists = self.held.row(self.variants[item]);
        for v in lists.indices() {
            let fields = self.types.list(lists[v]);
            for f in fields.indices() {
                let part = self.missing(fields[f], d, fn(ty, _d) if let Type::Param(..) = self.types.of(ty) { true } else { false });
                if part == NO { continue; }
                let name = p.names.text(d);
                let why = if part == fields[f] { format("which is not `{}`", name) } else {
                    format("and `{}` is not `{}`", self.show(p, part), name)
                };
                let shown = self.show(p, fields[f]);
                let vowel = "AEIOU".any(fn(c) c == shown.as_str()[0]);
                return refuse(t.line, format(
                    "`{}` cannot derive `{}`: field {} is {} `{}`, {}{}", item_name(p, item), name,
                    field_name(p, item, v, f), if vowel { "an" } else { "a" }, shown, why, self.instead(part, d)
                ));
            }
        }
        Ok(())
    }

    // The innermost part of `ty` that lacks `d`, or NO when `ty` has it: a
    // struct or enum has what it derives when its type arguments have it
    // too, an array or a tuple what its elements have, a slice nothing.
    // `bounded` says what the bounds in scope give.
    pub fn missing[F: Fn(Word, Word) -> bool](self, ty: Word, d: Word, bounded: F) -> Word {
        if bounded(ty, d) { return NO; }
        let copied = d == COPY || d == CLONE;
        let has = match self.types.of(ty) {
            Type::Trit | Type::Tryte | Type::Word | Type::DWord | Type::Never => true,
            Type::Bool | Type::Unit | Type::Ptr(..) => d != ORDERS,
            Type::Float => copied,          // its `==` has a NaN (section 4)
            Type::Slice(_) | Type::Var(_) | Type::Param(..) | Type::Assoc(..) => false,
            Type::Array(e, _) => return self.missing(e, d, bounded),
            Type::Tuple(list) => return self.first_missing(list, d, bounded),
            Type::Adt(item, args) => {
                if !self.derived.row(self.derives[item]).any(fn(x) x == d) { return ty; }
                return self.first_missing(args, d, bounded);
            }
        };
        if has { NO } else { ty }
    }

    fn first_missing[F: Fn(Word, Word) -> bool](self, list: Word, d: Word, bounded: F) -> Word {
        for ty in self.types.list(list) {
            let part = self.missing(ty, d, bounded);
            if part != NO { return part; }
        }
        NO
    }

    // What a type holds a row of behind its pointer, if it is a `Vec` or a
    // `String`, or NO.
    fn row(self, ty: Word) -> Word {
        match self.types.of(ty) {
            Type::Adt(item, _) if item == self.string => TRYTE,
            Type::Adt(item, args) if item == self.vec => self.types.list(args)[0],
            _ => NO,
        }
    }

    // What a type keeps on the heap, if it is a `Box` or one of those.
    pub fn on_heap(self, ty: Word) -> Word {
        match self.types.of(ty) {
            Type::Adt(item, args) if item == self.boxed => self.types.list(args)[0],
            _ => self.row(ty),
        }
    }

    // What to write for the trait `d` that one of the heap's types, or a
    // slice, is without, and which no `derive` gives it.
    fn instead(self, ty: Word, d: Word) -> String {
        let (string, slice) = match self.types.of(ty) {
            Type::Adt(item, _) => (item == self.string, NO),
            Type::Slice(e) => (false, e),
            _ => (false, NO),
        };
        let of_these = self.row(ty) != NO;
        String::of(if (d == EQUALS || d == ORDERS) && (string || slice == TRYTE) {
            ": `compare_text(a, b)` orders two texts"
        } else if d == EQUALS && of_these {
            ": `a[..].same(b[..])` compares their elements"
        } else if d == EQUALS && slice != NO {
            ": `a.same(b)` compares their elements"
        } else if d == CLONE && string {
            ": `String::of(s[..])` makes a copy"
        } else if d == CLONE && of_these {
            ": `Vec::of(v[..])` makes a copy"
        } else {
            ""
        })
    }
}

// Field `f` of variant `v`, as an error says it.
fn field_name(p: Program, item: Word, v: Word, f: Word) -> String {
    match p.tree.items[item] {
        Item::Struct(s) => format("`{}`", p.names.text(p.tree.fields.row(s.parts)[f].name)),
        Item::Enum(e) => {
            let v = p.tree.variants.row(e.parts)[v];
            let of = p.names.text(v.name);
            match v.parts {
                Parts::Struct(fields) => format("`{}` of `{}`", p.names.text(p.tree.fields.row(fields)[f].name), of),
                _ => format("`{}` of `{}`", f, of),
            }
        }
        _ => String::new(),
    }
}
