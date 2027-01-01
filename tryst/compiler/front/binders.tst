// The names a pattern binds (in resolve.rs `bind_name` and `pattern`).

use defs::Def;
use fault::Fault;
use fault::refuse;
use load::Program;
use lookup::Want;
use resolve::Named;
use resolve::Resolver;
use syntax::Item;
use syntax::Kind;
use syntax::Parts;

// What was bound so far. A later alternative of `a | b` binds the locals
// of the first again, which are then in `known`.
struct Binder { again: bool, known: Vec[Named], bound: Vec[Named] }

impl Binder {
    fn new() -> Binder { Binder { again: false, known: Vec::new(), bound: Vec::new() } }
}

fn find(list: [Named], name: Word) -> Option[Word] {
    match list.position(fn(n) n.name == name) {
        Some(i) => Some(list[i].local),
        None => None,
    }
}

impl Resolver {
    // Brings the names of the pattern `n` into scope. Gives how many were
    // in scope before.
    pub fn open(inout self, p: Program, n: Word) -> Result[Word, Fault] {
        let mark = self.scopes.len();
        let mut b = Binder::new();
        self.pattern(p, n, inout b)?;
        self.scopes.append(b.bound[..]);
        Ok(mark)
    }

    // A name alone: if it is a constant's or that of a variant with no
    // data, the pattern is that value.
    fn constant_named(
        inout self, p: Program, n: Word, name: Word
    ) -> Result[bool, Fault] {
        let def = self.head(p, name, false, true).unwrap_or(Def::No);
        match def {
            Def::Const(_) => {}
            Def::Variant(e, v) => {
                let Item::Enum(e) = p.tree.items[e] else { return Ok(false); };
                let Parts::Unit = p.tree.variants.row(e.parts)[v].parts else {
                    let name = p.names.text(name);
                    return refuse(p.tree.nodes[n].line, format(
                        "`{}` is a variant with data: write its fields, as `{}(..)`", name, name
                    ));
                };
            }
            _ => return Ok(false),
        }
        self.defs.nodes[n] = def;
        Ok(true)
    }

    fn bind_name(
        inout self, p: Program, n: Word, name: Word, inout b: Binder
    ) -> Result[(), Fault] {
        let line = p.tree.nodes[n].line;
        if find(b.bound[..], name).is_some() {
            return refuse(line, format("`{}` is bound more than once in this pattern", p.names.text(name)));
        }
        let local = if !b.again {
            self.bind(p, n, name)?
        } else if let Some(l) = find(b.known[..], name) {
            self.defs.nodes[n] = Def::Local(l);
            l
        } else {
            return refuse(line, format(
                "`{}` is not bound in the first alternative of this pattern", p.names.text(name)
            ));
        };
        b.bound.push(Named { name: name, local: local });
        Ok(())
    }

    fn pattern(inout self, p: Program, n: Word, inout b: Binder) -> Result[(), Fault] {
        let line = p.tree.nodes[n].line;
        match p.tree.nodes[n].kind {
            Kind::PatElems(list, _) => self.patterns(p, list, inout b),
            Kind::Bind(name) => {
                if self.constant_named(p, n, name)? { Ok(()) } else { self.bind_name(p, n, name, inout b) }
            }
            Kind::PatPath(path) => {
                self.defs.nodes[n] = self.path(p, path, Want::UnitPattern, line)?;
                Ok(())
            }
            Kind::PatTuple(path, list, _) => {
                self.defs.nodes[n] = self.path(p, path, Want::Variant, line)?;
                self.patterns(p, list, inout b)
            }
            Kind::PatStruct(path, fields, _) => {
                self.defs.nodes[n] = self.path(p, path, Want::Adt, line)?;
                for f in p.tree.field_pats.row(fields) {
                    // `Rect { w }` always binds `w`.
                    match p.tree.nodes[f.pat].kind {
                        Kind::Bind(name) if name == f.name => self.bind_name(p, f.pat, name, inout b)?,
                        _ => self.pattern(p, f.pat, inout b)?,
                    }
                }
                Ok(())
            }
            Kind::Or(list) => self.alternatives(p, p.tree.lists.row(list), inout b),
            _ => Ok(()),
        }
    }

    fn patterns(inout self, p: Program, list: Word, inout b: Binder) -> Result[(), Fault] {
        for n in p.tree.lists.row(list) { self.pattern(p, n, inout b)?; }
        Ok(())
    }

    fn alternatives(
        inout self, p: Program, list: [Word], inout b: Binder
    ) -> Result[(), Fault] {
        let start = b.bound.len();
        self.pattern(p, list[0], inout b)?;
        for n in list[1..] {
            let mut other = Binder { again: true, known: Vec::of(b.bound[start..]), bound: Vec::new() };
            self.pattern(p, n, inout other)?;
            for k in other.known[..] {
                if find(other.bound[..], k.name).is_some() { continue; }
                return refuse(p.tree.nodes[n].line, format(
                    "`{}` is bound in the first alternative but not in this one", p.names.text(k.name)
                ));
            }
        }
        Ok(())
    }
}
