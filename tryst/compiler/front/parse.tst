// The parser (parse.rs): recursive descent over a file's tokens. This is
// what every part of it uses; the rest is in the files it is named for.
//
// What is refused gives `None`, and `fault` says why.

use asm::names::Names;
use fault::Fault;
use fault::not_yet;
use known;
use known::ASYNC;
use known::AWAIT;
use known::DYN;
use lex;
use lex::Tok;
use lex::Token;
use syntax::Kind;
use syntax::Node;
use syntax::Tree;
use walk;

// How deep expressions, types, patterns and blocks may nest, which keeps
// the parser's stack small.
const MAX_DEPTH: Word = 128;

// The tallest tree there may be, chains that lean left included: the
// later passes recurse on it.
const MAX_HEIGHT: Word = 1000;

pub struct Parser {
    pub names: Names,
    pub tree: Tree,
    pub toks: Vec[Token],
    pub pos: Word,
    // Set in a condition, where `Name {` opens the body and is no struct
    // literal.
    pub no_struct: bool,
    fault: Option[Fault],
    depth: Word,
    first: Word,                // the file's first node
    heights: Vec[Tryte],        // of each node from there on
    parts: Vec[Word],
}

impl Parser {
    pub fn new() -> Parser {
        Parser {
            names: known::names(),
            tree: Tree::new(),
            toks: Vec::new(),
            pos: 0,
            no_struct: false,
            fault: None,
            depth: 0,
            first: 0,
            heights: Vec::new(),
            parts: Vec::new(),
        }
    }

    // Adds the file `text` to the program. Its items are those there are
    // more of after this. What was read of one that is refused stays in
    // the tree, and another may follow it.
    pub fn file(inout self, text: [Tryte]) -> Result[(), Fault] {
        self.toks = lex::tokens(text, inout self.names)?;
        self.pos = 0;
        self.first = self.tree.nodes.len();
        self.heights.truncate(0);
        self.depth = 0;
        self.no_struct = false;
        while self.pos < self.toks.len() {
            match self.item() {
                Some(item) => self.tree.items.push(item),
                None => return Err(self.fault.take().unwrap()),
            }
        }
        Ok(())
    }

    // Ends it: the names and the tree of every file.
    pub fn done(sink self) -> (Names, Tree) { (self.names, self.tree) }

    // The token `n` ahead.
    pub fn peek(self, n: Word) -> Option[Tok] {
        if self.pos + n < self.toks.len() { Some(self.toks[self.pos + n].tok) } else { None }
    }

    // The same, if it is a keyword or punctuation: its number in `known`,
    // or else -1.
    pub fn fixed(self, n: Word) -> Word {
        match self.peek(n) {
            Some(Tok::Fixed(k)) => k,
            _ => -1,
        }
    }

    pub fn is(self, k: Word) -> bool { self.fixed(0) == k }

    pub fn bump(inout self) { self.pos += 1; }

    pub fn eat(inout self, k: Word) -> bool {
        let yes = self.is(k);
        if yes { self.pos += 1; }
        yes
    }

    pub fn expect(inout self, k: Word) -> Option[()] {
        if self.eat(k) { return Some(()); }
        let what = format("`{}`", self.names.text(k));
        self.unexpected(what[..])
    }

    // The current token's line, or the last one's at the end of the file.
    pub fn line(self) -> Word {
        if self.toks.is_empty() { return 0; }
        self.toks[self.pos.min(self.toks.len() - 1)].line
    }

    pub fn fail[T](inout self, message: [Tryte]) -> Option[T] {
        let line = self.line();
        self.fail_at(line, message)
    }

    pub fn fail_at[T](inout self, line: Word, message: [Tryte]) -> Option[T] {
        self.fault = Some(Fault { line: line, message: String::of(message) });
        None
    }

    // A word that is reserved and never to be used is refused by name,
    // wherever it is.
    pub fn unexpected[T](inout self, what: [Tryte]) -> Option[T] {
        let found = match self.peek(0) {
            None => String::of("the end of file"),
            Some(Tok::Fixed(DYN)) => return self.fail("`dyn` is not planned for Tryst"),
            Some(Tok::Fixed(ASYNC | AWAIT)) => {
                return self.fail("`async` and `await` are not planned for Tryst");
            }
            Some(Tok::Ident(n) | Tok::Fixed(n)) => format("`{}`", self.names.text(n)),
            Some(Tok::Int(_) | Tok::Float(_)) => String::of("a number"),
            Some(Tok::Str(_)) => String::of("a string"),
            Some(Tok::Char(_)) => String::of("a character"),
        };
        self.fail(format("expected {}, found {}", what, found)[..])
    }

    pub fn ident(inout self, what: [Tryte]) -> Option[Word] {
        match self.peek(0) {
            Some(Tok::Ident(n)) => { self.pos += 1; Some(n) }
            // One the reader may not know is a keyword, as `from`.
            Some(Tok::Fixed(k)) if known::is_keyword(k) && k < known::ASYNC => {
                let k = self.names.text(k);
                let message = format(
                    "expected {}, found `{}`: `{}` is a keyword, so it cannot name anything",
                    what, k, k
                );
                self.fail(message[..])
            }
            _ => self.unexpected(what),
        }
    }

    pub fn name(inout self) -> Option[Word] { self.ident("a name") }

    // Refuses a macro, if one is here: a name and `!`, which is nothing
    // else.
    pub fn no_macro(inout self) -> Option[()] {
        match self.peek(0) {
            Some(Tok::Ident(n)) if self.fixed(1) == known::NOT => {
                let what = format("the macro `{}!`", self.names.text(n));
                self.fail(not_yet(what[..], "whether macros come at all is a later decision")[..])
            }
            _ => Some(()),
        }
    }

    pub fn no_angle[T](inout self) -> Option[T] {
        self.fail("type parameters and arguments are written in square brackets: `fn f[T]`, `Option[Word]`; `<` and `>` are only comparisons")
    }

    // One level deeper. Who calls this subtracts it again, unless what
    // follows is refused.
    pub fn enter(inout self) -> Option[()] {
        if self.depth >= MAX_DEPTH { return self.fail("nested too deeply"); }
        self.depth += 1;
        Some(())
    }

    pub fn leave(inout self) { self.depth -= 1; }

    // A node whose height nothing asks for, or is 0.
    pub fn node(inout self, kind: Kind, line: Word) -> Word {
        self.tree.nodes.push(Node { kind: kind, line: line });
        self.heights.push(0);
        self.tree.nodes.len() - 1
    }

    // A node as tall as the tallest of its parts.
    pub fn over(inout self, kind: Kind, line: Word) -> Word {
        let n = self.node(kind, line);
        self.parts.truncate(0);
        walk::parts(self.tree, n, inout self.parts);
        let mut most: Tryte = 0;
        for p in self.parts[..] { most = most.max(self.heights[p - self.first]); }
        self.heights[n - self.first] = most;
        n
    }

    // A node a level above its parts: an expression, or a type that has any.
    pub fn above(inout self, kind: Kind, line: Word) -> Option[Word] {
        let n = self.over(kind, line);
        let height = self.heights[n - self.first] as Word + 1;
        if height > MAX_HEIGHT { return self.fail_at(line, "expression nested too deeply"); }
        self.heights[n - self.first] = height as Tryte;
        Some(n)
    }
}
