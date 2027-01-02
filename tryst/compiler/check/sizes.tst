// How much room a value takes (types.rs, `try_layout`; abi.md section 1).

use checker::Checker;
use front::fault::Fault;
use front::fault::refuse;
use front::load::Program;
use front::syntax::Item;
use front::syntax::NO;
use inside;
use table::Type;

// In trytes, and whether it is centred on a word. Or why it has none: a
// type may hold several, and the first counts.
#[derive(Copy, Clone)]
pub struct Size { pub size: Word, pub aligned: bool }

const LARGE: Word = -1;         // larger than SIZE_MOST
const GENERIC: Word = -2;       // its instances have sizes
const UNKNOWN: Word = -3;       // not asked yet

// The largest `Word`, since a size is one.
const SIZE_MOST: DWord = 3812798742493;

impl Checker {
    // Refuses a type with no size or one larger than a word can count. A
    // generic type's size is its instances' (lowering's).
    pub fn fits_memory(inout self, p: Program, ty: Word, line: Word) -> Result[(), Fault] {
        let found = self.inside_itself(p, ty);
        if found != NO { return refuse(line, inside::no_size(self.show(p, found)[..])); }
        if self.types.is_generic(ty) || self.size(p, ty).size != LARGE { return Ok(()); }
        refuse(line, format(
            "`{}` is larger than a word can count, {} trytes", self.show(p, ty), SIZE_MOST
        ))
    }

    // The size of a type that does not contain itself. What it is made of
    // comes first.
    pub fn size(inout self, p: Program, ty: Word) -> Size {
        let mut next = Vec::of([ty][..]);
        while let Some(ty) = next.last() {
            if self.known(ty).size != UNKNOWN { next.pop(); continue; }
            let (word, two) = (Size { size: 3, aligned: true }, Size { size: 6, aligned: true });
            let done = match self.types.of(ty) {
                Type::Bool | Type::Trit | Type::Tryte => Size { size: 1, aligned: false },
                Type::Word | Type::Float | Type::Ptr(..) => word,
                Type::DWord | Type::Slice(_) => two,
                Type::Unit | Type::Never => Size { size: 0, aligned: false },
                Type::Param(..) | Type::Assoc(..) | Type::Var(_) => Size { size: GENERIC, aligned: false },
                Type::Array(e, n) => {
                    let one = self.known(e);
                    if one.size == UNKNOWN { next.push(e); continue; }
                    if one.size < 0 { one } else { at_most(one.size as DWord * n as DWord, one.aligned) }
                }
                Type::Tuple(list) => {
                    let parts = Vec::of(self.types.list(list));
                    if self.ask(parts[..], inout next) { continue; }
                    self.together(parts[..], 0, false)
                }
                Type::Adt(item, args) => {
                    let parts = self.held_by(p, item, args);
                    if self.ask(parts[..], inout next) { continue; }
                    if let Item::Enum(_) = p.tree.items[item] { self.one_of(parts[..]) } else {
                        self.together(parts[..parts.len() - 1], 0, false)
                    }
                }
            };
            self.sizes[ty] = done;
        }
        self.sizes[ty]
    }

    fn known(inout self, ty: Word) -> Size {
        while self.sizes.len() <= ty { self.sizes.push(Size { size: UNKNOWN, aligned: false }); }
        self.sizes[ty]
    }

    // Puts those with no size yet on the list; whether there are any.
    fn ask(inout self, parts: [Word], inout next: Vec[Word]) -> bool {
        let before = next.len();
        for ty in parts {
            if ty != NO && self.known(ty).size == UNKNOWN { next.push(ty); }
        }
        next.len() > before
    }

    // Fields placed in order as the assembler lays out `.word` and `.tryte`
    // (abi.md 1.2), after `start` trytes. A word-aligned object is centred
    // on a word, so it begins a tryte before its address.
    fn together(self, parts: [Word], start: DWord, aligned: bool) -> Size {
        let aligned = aligned || parts.any(fn(ty) self.sizes[ty].aligned);
        let first: DWord = if aligned { -1 } else { 0 };
        let mut at = first + start;
        for ty in parts {
            let f = self.sizes[ty];
            if f.size < 0 { return f; }
            // A word's place is the first multiple of 3 whose tryte below
            // is free.
            if f.aligned { at = up_to_word(at + 1) - 1; }
            at += f.size as DWord;
        }
        // A word-aligned size is of whole words, so that arrays tile.
        at_most(if aligned { up_to_word(at - first) } else { at - first }, aligned)
    }

    // An enum's tag and its largest variant (abi.md 1.3). `parts` has NO
    // after each variant's. The tag is a tryte, or a word if any variant
    // has a word-aligned field.
    fn one_of(self, parts: [Word]) -> Size {
        let aligned = parts.any(fn(ty) ty != NO && self.sizes[ty].aligned);
        let tag: DWord = if aligned { 3 } else { 1 };
        // Any with no size makes the whole so, before any sum is too large.
        for ty in parts {
            if ty != NO && self.sizes[ty].size < 0 { return self.sizes[ty]; }
        }
        let mut most = Size { size: tag as Word, aligned: aligned };
        let mut first = 0;
        for i in parts.indices() {
            if parts[i] != NO { continue; }
            let one = self.together(parts[first..i], tag, aligned);
            if one.size < 0 { return one; }
            if one.size > most.size { most = one; }
            first = i + 1;
        }
        most
    }
}

fn at_most(size: DWord, aligned: bool) -> Size {
    Size { size: if size > SIZE_MOST { LARGE } else { size as Word }, aligned: aligned }
}

// The first multiple of 3 at or above `n`, which is never negative.
fn up_to_word(n: DWord) -> DWord { (n + 2) / 3 * 3 }
