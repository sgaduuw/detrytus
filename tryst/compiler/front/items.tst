// Items (in parse.rs `item`, and from `fields` to `trait_def`).

use fault::not_yet;
use known;
use known::CONST;
use known::ENUM;
use known::EXTERN;
use known::FN;
use known::IMPL;
use known::MOD;
use known::STATIC;
use known::STRUCT;
use known::TRAIT;
use known::TYPE;
use known::UNSAFE;
use known::USE;
use lex::Tok;
use parse::Parser;
use paths::NO_PATH;
use rows::EMPTY;
use syntax::AssocType;
use syntax::FieldDef;
use syntax::FnDef;
use syntax::Generics;
use syntax::ImplDef;
use syntax::Item;
use syntax::Kind;
use syntax::NO;
use syntax::Parts;
use syntax::TraitDef;
use syntax::TraitItem;
use syntax::TypeDef;
use syntax::Value;
use syntax::Variant;

impl Parser {
    pub fn item(inout self) -> Option[Item] {
        let mut test = false;
        let mut attr_line = 0;
        let mut derives: Vec[Word] = Vec::new();
        while self.is(known::HASH) {
            attr_line = self.line();
            self.bump();
            self.expect(known::OPEN_SQUARE)?;
            let name = self.ident("an attribute name")?;
            if name == known::TEST {
                test = true;
            } else if name == known::DERIVE {
                derives.push(self.derive()?);
            } else {
                return self.fail(format(
                    "unknown attribute `{}`; only `#[test]` and `#[derive]` exist",
                    self.names.text(name)
                )[..]);
            }
            self.expect(known::CLOSE_SQUARE)?;
        }
        let line = self.line();
        let public = self.eat(known::PUB);
        let const_ = self.const_fn();
        let what = self.fixed(0);
        if !derives.is_empty() && what != STRUCT && what != ENUM {
            return self.fail_at(attr_line, "`#[derive]` applies to a struct or an enum");
        }
        if test && what == EXTERN {
            return self.fail_at(attr_line, "`#[test]` applies to a function with a body");
        }
        if test && what != FN {
            return self.fail_at(attr_line, "`#[test]` applies to a function");
        }
        Some(match what {
            FN => {
                let mut f = self.fn_head(false)?;
                f.public = public;
                f.test = test;
                f.const_ = const_;
                Item::Fn(self.with_body(f)?)
            }
            TRAIT => Item::Trait(self.trait_def(public, line)?),
            EXTERN => self.extern_item(public, line)?,
            STRUCT | ENUM => {
                self.bump();
                let name = self.name()?;
                let params = self.generic_params()?;
                let generics = self.where_clause(params)?;
                let mut def = TypeDef {
                    name: name,
                    public: public,
                    derives: self.tree.lists.add(derives[..]),
                    generics: generics,
                    parts: EMPTY,
                    line: line,
                };
                if what == ENUM {
                    def.parts = self.variants()?;
                    return Some(Item::Enum(def));
                }
                if self.is(known::SEMI) || self.is(known::OPEN) {
                    return self.fail("a struct has its fields in braces: `struct Name { field: T }`");
                }
                def.parts = self.fields()?;
                Item::Struct(def)
            }
            CONST | STATIC => {
                self.bump();
                let mutable = what == STATIC && self.eat(known::MUT);
                let mut v = self.declared(public, mutable, line)?;
                self.expect(known::SET)?;
                v.value = self.expr()?;
                self.expect(known::SEMI)?;
                if what == CONST { Item::Const(v) } else { Item::Static(v) }
            }
            MOD => {
                self.bump();
                let name = self.name()?;
                if self.is(known::OPEN_BRACE) {
                    return self.fail(format(
                        "modules are files: write `mod {};`", self.names.text(name)
                    )[..]);
                }
                self.expect(known::SEMI)?;
                Item::Mod(name, public, line)
            }
            USE => {
                if public { return self.fail("`pub use` (re-exporting) is not supported yet"); }
                self.bump();
                Item::Use(self.use_path()?, line)
            }
            TYPE => {
                self.bump();
                let name = self.name()?;
                let what = format("a type alias, `type {} = ..`,", self.names.text(name));
                return self.fail(not_yet(what[..], "no stage planned")[..]);
            }
            IMPL => self.impl_def(public, line)?,
            UNSAFE if self.fixed(1) == IMPL => self.impl_def(public, line)?,
            UNSAFE => {
                return self.fail("`unsafe fn` is not supported; use an `unsafe` block");
            }
            _ => {
                self.no_macro()?;
                return self.unexpected("an item");
            }
        })
    }

    // Whether this is a `const fn`, whose `const` is then eaten.
    fn const_fn(inout self) -> bool { self.fixed(1) == FN && self.eat(CONST) }

    // `(Copy, Clone)` after `derive`.
    fn derive(inout self) -> Option[Word] {
        self.expect(known::OPEN)?;
        let mut list: Vec[Word] = Vec::new();
        while !self.is(known::CLOSE) {
            let name = self.ident("a trait to derive")?;
            if name < known::COPY || name > known::ORDERS {
                return self.fail(format(
                    "`{}` cannot be derived: only Copy, Clone, Eq and Ord can",
                    self.names.text(name)
                )[..]);
            }
            list.push(name);
            if !self.eat(known::COMMA) { break; }
        }
        self.expect(known::CLOSE)?;
        if list.is_empty() { return self.fail("`#[derive]` names at least one trait"); }
        Some(self.tree.lists.add(list[..]))
    }

    // Reads the body of `f` and adds it to the functions.
    fn with_body(inout self, sink mut f: FnDef) -> Option[Word] {
        f.body = self.block()?;
        self.tree.fns.push(f);
        Some(self.tree.fns.len() - 1)
    }

    fn extern_item(inout self, public: bool, line: Word) -> Option[Item] {
        self.bump();
        match self.peek(0) {
            Some(Tok::Ident(n)) if n == known::CRATE => {
                self.bump();
                let name = self.name()?;
                return self.fail(format(
                    "`extern crate {}`: a crate is named with `--crate NAME=PATH`, not declared in the program",
                    self.names.text(name)
                )[..]);
            }
            _ => {}
        }
        // Written and read as a `static mut`, and defined by the host.
        if self.eat(STATIC) {
            let v = self.declared(public, true, line)?;
            if self.is(known::SET) {
                return self.fail("an `extern static` has no initialiser: the host defines its data");
            }
            self.expect(known::SEMI)?;
            return Some(Item::Static(v));
        }
        self.expect(FN)?;
        let name = self.name()?;
        if self.is(known::LT) || self.is(known::OPEN_SQUARE) {
            return self.fail("an `extern fn` is not generic: it is written in assembly");
        }
        let mut none = NO;
        let params = self.params(false, inout none)?;
        let ret = self.ret()?;
        self.expect(known::SEMI)?;
        self.tree.fns.push(FnDef {
            name: name,
            public: public,
            test: false,
            const_: false,
            generics: Generics { params: EMPTY, wheres: EMPTY, fn_wheres: EMPTY },
            receiver: NO,
            params: params,
            ret: ret,
            returns_from: NO,
            body: NO,
            line: line,
        });
        Some(Item::Extern(self.tree.fns.len() - 1))
    }

    // `NAME: T`, without its value.
    fn declared(inout self, public: bool, mutable: bool, line: Word) -> Option[Value] {
        let name = self.name()?;
        self.expect(known::COLON)?;
        let ty = self.ty(false)?;
        Some(Value { name: name, public: public, mutable: mutable, ty: ty, value: NO, line: line })
    }

    fn use_path(inout self) -> Option[Word] {
        let name = self.name()?;
        let mut path = self.tree.paths.id(NO_PATH, name);
        while self.eat(known::COLONS) {
            if self.is(known::STAR) || self.is(known::OPEN_BRACE) { return self.not_one_item(); }
            let name = self.name()?;
            path = self.tree.paths.id(path, name);
        }
        if self.is(known::OPEN_BRACE) { return self.not_one_item(); }
        self.expect(known::SEMI)?;
        Some(path)
    }

    fn not_one_item(inout self) -> Option[Word] {
        self.fail("`use` names one item: write `use a::b::item;`")
    }

    fn fields(inout self) -> Option[Word] {
        self.expect(known::OPEN_BRACE)?;
        let mut list: Vec[FieldDef] = Vec::new();
        while !self.is(known::CLOSE_BRACE) {
            let line = self.line();
            let public = self.eat(known::PUB);
            let name = self.ident("a field name")?;
            self.expect(known::COLON)?;
            let ty = self.ty(false)?;
            list.push(FieldDef { name: name, public: public, ty: ty, line: line });
            if !self.eat(known::COMMA) { break; }
        }
        self.expect(known::CLOSE_BRACE)?;
        Some(self.tree.fields.add(list[..]))
    }

    fn variants(inout self) -> Option[Word] {
        self.expect(known::OPEN_BRACE)?;
        let mut list: Vec[Variant] = Vec::new();
        while !self.is(known::CLOSE_BRACE) {
            let line = self.line();
            let name = self.ident("a variant name")?;
            let parts = if self.eat(known::OPEN) {
                let mut types: Vec[Word] = Vec::new();
                while !self.is(known::CLOSE) {
                    types.push(self.ty(false)?);
                    if !self.eat(known::COMMA) { break; }
                }
                self.expect(known::CLOSE)?;
                Parts::Tuple(self.tree.lists.add(types[..]))
            } else if self.is(known::OPEN_BRACE) {
                Parts::Struct(self.fields()?)
            } else {
                Parts::Unit
            };
            list.push(Variant { name: name, parts: parts, line: line });
            if !self.eat(known::COMMA) { break; }
        }
        self.expect(known::CLOSE_BRACE)?;
        Some(self.tree.variants.add(list[..]))
    }

    // At `impl`, or at the `unsafe` before it.
    fn impl_def(inout self, public: bool, line: Word) -> Option[Item] {
        if public { return self.fail("an `impl` block is not `pub`; mark its functions"); }
        let unsafe_ = self.eat(UNSAFE);
        self.bump();
        let params = self.generic_params()?;
        let mut self_ty = self.ty(false)?;
        let mut trait_ = NO;
        if self.eat(known::FOR) {
            let first = self.tree.nodes[self_ty];
            let Kind::TyPath(path) = first.kind else {
                return self.fail_at(
                    first.line, "a trait is named by its path, without type arguments"
                );
            };
            trait_ = path;
            self_ty = self.ty(false)?;
        }
        let generics = self.where_clause(params)?;
        // A slice's are the prelude's, as the resolver says.
        let named = match self.tree.nodes[self_ty].kind {
            Kind::TyPath(_) | Kind::TyGeneric(..) | Kind::TySlice(_) => true,
            _ => false,
        };
        if trait_ == NO && !named {
            return self.fail_at(line, "an `impl` is for a struct or an enum");
        }
        self.expect(known::OPEN_BRACE)?;
        let mut methods: Vec[Word] = Vec::new();
        let mut types: Vec[AssocType] = Vec::new();
        while !self.is(known::CLOSE_BRACE) {
            if self.is(known::HASH) {
                return self.fail("attributes on methods are not supported; `#[test]` marks a function");
            }
            if self.is(TYPE) {
                types.push(self.assoc_type(true)?);
                continue;
            }
            let public = self.eat(known::PUB);
            let const_ = self.const_fn();
            if !self.is(FN) { return self.unexpected("`fn`"); }
            let mut f = self.fn_head(true)?;
            f.public = public;
            f.const_ = const_;
            methods.push(self.with_body(f)?);
        }
        if unsafe_ && (!methods.is_empty() || !types.is_empty()) {
            return self.fail("an `unsafe impl` has no body: it only says the type is safe");
        }
        self.expect(known::CLOSE_BRACE)?;
        Some(Item::Impl(ImplDef {
            generics: generics,
            trait_: trait_,
            self_ty: self_ty,
            unsafe_: unsafe_,
            assoc_types: self.tree.assoc_types.add(types[..]),
            methods: self.tree.lists.add(methods[..]),
            line: line,
        }))
    }

    // `type Key = T;`, or without the type in a trait.
    fn assoc_type(inout self, given: bool) -> Option[AssocType] {
        let line = self.line();
        self.bump();
        let name = self.ident("an associated type name")?;
        let mut ty = NO;
        if given {
            self.expect(known::SET)?;
            ty = self.ty(false)?;
        }
        self.expect(known::SEMI)?;
        Some(AssocType { name: name, ty: ty, line: line })
    }

    fn trait_def(inout self, public: bool, line: Word) -> Option[TraitDef] {
        self.bump();
        let name = self.name()?;
        if self.is(known::LT) || self.is(known::OPEN_SQUARE) {
            return self.fail("a trait has no type parameters: use an associated type, `type Key;`");
        }
        self.expect(known::OPEN_BRACE)?;
        let mut items: Vec[TraitItem] = Vec::new();
        while !self.is(known::CLOSE_BRACE) {
            if self.is(known::HASH) {
                return self.fail("attributes on trait items are not supported");
            }
            if self.is(known::PUB) {
                return self.fail("a trait's items are as public as the trait: leave out `pub`");
            }
            if self.is(TYPE) {
                items.push(TraitItem::Type(self.assoc_type(false)?));
                continue;
            }
            if !self.is(FN) { return self.unexpected("`fn` or `type`"); }
            let f = self.fn_head(true)?;
            if self.eat(known::SEMI) {
                self.tree.fns.push(f);
                items.push(TraitItem::Fn(self.tree.fns.len() - 1));
            } else {
                items.push(TraitItem::Fn(self.with_body(f)?));
            }
        }
        self.expect(known::CLOSE_BRACE)?;
        let items = self.tree.trait_items.add(items[..]);
        Some(TraitDef { name: name, public: public, items: items, line: line })
    }
}
