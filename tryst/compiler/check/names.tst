// Types as the programmer writes them, for messages (types.rs, `name`).

use checker::Checker;
use front::load::Program;
use front::syntax::Item;
use front::syntax::NO;
use front::syntax::TraitItem;
use front::known;
use front::paths::NO_PATH;
use table::Type;

impl Checker {
    pub fn show(self, p: Program, ty: Word) -> String {
        let mut out = String::new();
        self.name(p, ty, inout out);
        out
    }

    fn name(self, p: Program, ty: Word, inout out: String) {
        match self.types.of(ty) {
            Type::Bool => out.append("bool"),
            Type::Trit => out.append("Trit"),
            Type::Tryte => out.append("Tryte"),
            Type::Word => out.append("Word"),
            Type::DWord => out.append("DWord"),
            Type::Float => out.append("Float"),
            Type::Unit => out.append("()"),
            Type::Never => out.append("!"),
            Type::Var(_) => out.append("_"),
            Type::Array(e, n) => {
                out.append("[");
                self.name(p, e, inout out);
                write(inout out, "; {}]", n);
            }
            Type::Slice(e) => {
                out.append("[");
                self.name(p, e, inout out);
                out.append("]");
            }
            Type::Ptr(mutable, to) => {
                out.append(if mutable { "*mut " } else { "*const " });
                self.name(p, to, inout out);
            }
            Type::Adt(item, args) => {
                out.append(self.item_path(p, item)[..]);
                if self.types.list(args).len() > 0 { self.list(p, args, "[", "]", inout out); }
            }
            Type::Tuple(list) => self.list(p, list, "(", ")", inout out),
            Type::Param(item, i) => out.append(self.param_name(p, item, i)[..]),
            Type::Assoc(of, tr, i) => {
                self.name(p, of, inout out);
                write(inout out, "::{}", p.names.text(assoc_name(p, tr, i)));
            }
        }
    }

    fn list(self, p: Program, list: Word, open: [Tryte], close: [Tryte], inout out: String) {
        out.append(open);
        let types = self.types.list(list);
        for i in types.indices() {
            if i > 0 { out.append(", "); }
            self.name(p, types[i], inout out);
        }
        out.append(close);
    }

    // The name of parameter `i` of `item`; `Self` past a trait's own.
    pub fn param_name(self, p: Program, item: Word, i: Word) -> String {
        if i >= self.count(item) { return String::of("Self"); }
        String::of(p.names.text(self.defs.params[self.params[item].first + i].name))
    }

    // The prelude's types are named as a program names them.
    fn item_path(self, p: Program, item: Word) -> String {
        if is_prelude(p, p.modules[self.defs.item_mod[item]].path) { return item_name(p, item); }
        self.path_of(p, item)
    }

    // An item's path from its crate's root.
    pub fn path_of(self, p: Program, item: Word) -> String {
        let path = p.modules[self.defs.item_mod[item]].path;
        if path == NO_PATH { return item_name(p, item); }
        format("{}::{}", p.tree.paths.text(p.names, path), item_name(p, item))
    }

    // Two types quoted for an error. Where they are shown alike, one is the
    // prelude's, and is called that.
    pub fn show_apart(self, p: Program, a: Word, b: Word) -> (String, String) {
        let (x, y) = (self.show(p, a), self.show(p, b));
        let alike = x.as_str().same(y.as_str());
        let quoted = fn(ty: Word, name: String) {
            let prelude = if let Type::Adt(item, _) = self.types.of(ty) {
                is_prelude(p, p.modules[self.defs.item_mod[item]].path)
            } else { false };
            format("{}`{}`", if alike && prelude { "the prelude's " } else { "" }, name)
        };
        (quoted(a, x), quoted(b, y))
    }
}

pub fn is_prelude(p: Program, path: Word) -> bool {
    path != NO_PATH && p.tree.paths.before(path) == NO_PATH && p.tree.paths.name(path) == known::PRELUDE
}

pub fn item_name(p: Program, item: Word) -> String {
    String::of(p.names.text(p.tree.item_name(p.tree.items[item]).unwrap().name))
}

pub fn item_line(p: Program, item: Word) -> Word {
    match p.tree.items[item] {
        Item::Impl(x) => x.line,
        i => p.tree.item_name(i).unwrap().line,
    }
}

// The name of a trait's associated type: which of its items it is.
pub fn assoc_name(p: Program, tr: Word, i: Word) -> Word {
    let Item::Trait(t) = p.tree.items[tr] else { return NO; };
    match p.tree.trait_items.row(t.items)[i] {
        TraitItem::Type(t) => t.name,
        TraitItem::Fn(f) => p.tree.fns[f].name,
    }
}
