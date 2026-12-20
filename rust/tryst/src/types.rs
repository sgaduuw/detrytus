//! Tryst's types (docs/tryst.md section 3) and their layout in memory
//! (abi.md section 1).
//!
//! Public only for the crate's integration tests (tests/), which test it
//! directly; not a stable interface. `compile` is the entry.

use std::collections::HashMap;

use crate::resolve::{ItemId, Prim, Program};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    Bool,
    Trit,
    Tryte,
    Word,
    DWord,
    Float,
    Unit,
    /// `[T; N]`
    Array(Box<Ty>, i64),
    /// `[T]`
    Slice(Box<Ty>),
    /// `*mut T` when true, `*const T` when false.
    Ptr(bool, Box<Ty>),
    /// A struct or an enum, with its type arguments: none for one that is
    /// not generic.
    Adt(ItemId, Vec<Ty>),
    /// What `return`, `break`, `continue` and `panic` give: no value,
    /// so it fits where any type is expected.
    Never,
}

/// Trits in a `Tryte`, a `Word` and a `DWord`.
pub const TRYTE_TRITS: u32 = 9;
pub const WORD_TRITS: u32 = 27;
pub const DWORD_TRITS: u32 = 54;

impl Ty {
    pub fn from_prim(p: Prim) -> Ty {
        match p {
            Prim::Bool => Ty::Bool,
            Prim::Trit => Ty::Trit,
            Prim::Tryte => Ty::Tryte,
            Prim::Word => Ty::Word,
            Prim::DWord => Ty::DWord,
            Prim::Float => Ty::Float,
        }
    }

    /// `Tryte`, `Word` or `DWord`: what arithmetic wraps on.
    pub fn is_int(&self) -> bool {
        matches!(self, Ty::Tryte | Ty::Word | Ty::DWord)
    }

    /// The trits of an integer type, or of a `Trit`.
    pub fn trits(&self) -> Option<u32> {
        match self {
            Ty::Trit => Some(1),
            Ty::Tryte => Some(TRYTE_TRITS),
            Ty::Word => Some(WORD_TRITS),
            Ty::DWord => Some(DWORD_TRITS),
            _ => None,
        }
    }

    /// One of the six primitive types (section 3).
    pub fn is_primitive(&self) -> bool {
        matches!(self, Ty::Bool | Ty::Trit | Ty::Tryte | Ty::Word | Ty::DWord | Ty::Float)
    }
}

/// Copied when used rather than moved (section 8): the primitives, `()`,
/// raw pointers, and arrays of these. Stage 1 has no user `Copy` types.
pub fn is_copy(ty: &Ty) -> bool {
    match ty {
        Ty::Bool
        | Ty::Trit
        | Ty::Tryte
        | Ty::Word
        | Ty::DWord
        | Ty::Float
        | Ty::Unit
        | Ty::Ptr(..)
        | Ty::Never => true,
        Ty::Array(t, _) => is_copy(t),
        Ty::Slice(_) | Ty::Adt(..) => false,
    }
}

/// A type as the programmer writes it, for messages.
pub fn name(ty: &Ty, p: &Program) -> String {
    match ty {
        Ty::Bool => "bool".into(),
        Ty::Trit => "Trit".into(),
        Ty::Tryte => "Tryte".into(),
        Ty::Word => "Word".into(),
        Ty::DWord => "DWord".into(),
        Ty::Float => "Float".into(),
        Ty::Unit => "()".into(),
        Ty::Array(t, n) => format!("[{}; {n}]", name(t, p)),
        Ty::Slice(t) => format!("[{}]", name(t, p)),
        Ty::Ptr(true, t) => format!("*mut {}", name(t, p)),
        Ty::Ptr(false, t) => format!("*const {}", name(t, p)),
        Ty::Adt(id, _) => p.items[id.0].0.join("::"),
        Ty::Never => "!".into(),
    }
}

/// A field of a struct or of an enum variant. A tuple variant's fields
/// are named by their index, `0`, `1` and on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub public: bool,
    pub ty: Ty,
}

/// Every struct's fields and every enum's variants, by item.
#[derive(Debug, Clone, Default)]
pub struct Adts {
    pub structs: HashMap<ItemId, Vec<Field>>,
    /// Each variant's fields, in declaration order.
    pub enums: HashMap<ItemId, Vec<Vec<Field>>>,
}

/// How much room a value takes, and whether it is centred on a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// In trytes.
    pub size: i64,
    pub word_aligned: bool,
}

const TRYTE: Layout = Layout { size: 1, word_aligned: false };
const WORD: Layout = Layout { size: 3, word_aligned: true };
const TWO_WORDS: Layout = Layout { size: 6, word_aligned: true };

/// All the memory a `Word` address reaches, 3^27 trytes: no value is
/// larger.
pub const MEMORY_TRYTES: i64 = 7_625_597_484_987;

impl Adts {
    /// A type's size and alignment (abi.md 1). The checker refuses a type
    /// that contains itself or is larger than memory, so for a checked
    /// program this always ends and never overflows.
    pub fn layout(&self, ty: &Ty) -> Layout {
        self.try_layout(ty).expect("the checker refuses a type larger than memory")
    }

    /// A type's layout, or `None` when it is larger than memory.
    pub fn try_layout(&self, ty: &Ty) -> Option<Layout> {
        let l = match ty {
            Ty::Bool | Ty::Trit | Ty::Tryte => TRYTE,
            Ty::Word | Ty::Float | Ty::Ptr(..) => WORD,
            Ty::DWord | Ty::Slice(_) => TWO_WORDS,
            Ty::Unit | Ty::Never => Layout { size: 0, word_aligned: false },
            Ty::Array(t, n) => {
                let e = self.try_layout(t)?;
                Layout { size: e.size.checked_mul(*n)?, word_aligned: e.word_aligned }
            }
            Ty::Adt(id, _) if self.enums.contains_key(id) => self.try_enum_layout(*id)?.layout,
            Ty::Adt(id, _) => self.try_struct_layout(*id)?.1,
        };
        (l.size <= MEMORY_TRYTES).then_some(l)
    }

    /// A struct's field offsets from its address, and its layout.
    pub fn struct_layout(&self, s: ItemId) -> (Vec<i64>, Layout) {
        self.try_struct_layout(s).expect("the checker refuses a type larger than memory")
    }

    fn try_struct_layout(&self, s: ItemId) -> Option<(Vec<i64>, Layout)> {
        let fields =
            self.structs[&s].iter().map(|f| self.try_layout(&f.ty)).collect::<Option<Vec<_>>>()?;
        Some(place(&fields))
    }

    /// An enum's tag and each variant's payload offsets (abi.md 1.3):
    /// the one place the enum layout is decided (R41), so a change to
    /// abi.md's rule changes only this.
    pub fn enum_layout(&self, e: ItemId) -> EnumLayout {
        self.try_enum_layout(e).expect("the checker refuses a type larger than memory")
    }

    fn try_enum_layout(&self, e: ItemId) -> Option<EnumLayout> {
        let variants = self.enums[&e]
            .iter()
            .map(|v| v.iter().map(|f| self.try_layout(&f.ty)).collect::<Option<Vec<_>>>())
            .collect::<Option<Vec<_>>>()?;
        let tag = if variants.iter().flatten().any(|l| l.word_aligned) { WORD } else { TRYTE };
        let mut payloads = Vec::new();
        let mut size = tag.size;
        let mut tag_offset = 0;
        for v in &variants {
            let mut fields = vec![tag];
            fields.extend(v);
            let (offs, l) = place(&fields);
            tag_offset = offs[0];
            payloads.push(offs[1..].to_vec());
            size = size.max(l.size);
        }
        let layout = Layout { size: round(size, tag.word_aligned), word_aligned: tag.word_aligned };
        Some(EnumLayout { tag, tag_offset, payloads, layout })
    }
}

/// Where an enum keeps its tag and each variant's fields (abi.md 1.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumLayout {
    /// A tryte, or a word when any variant has a word-aligned field.
    pub tag: Layout,
    /// The tag's offset from the enum's address: 0, the first field's.
    pub tag_offset: i64,
    /// Each variant's field offsets, in declaration order.
    pub payloads: Vec<Vec<i64>>,
    pub layout: Layout,
}

/// Fields placed in order as the assembler lays out `.word` and `.tryte`
/// (abi.md 1.2): their offsets from the object's address, and its layout.
fn place(fields: &[Layout]) -> (Vec<i64>, Layout) {
    let word_aligned = fields.iter().any(|f| f.word_aligned);
    let first = if word_aligned { -1 } else { 0 };
    let mut cursor = first;
    let mut offsets = Vec::with_capacity(fields.len());
    for f in fields {
        if f.word_aligned {
            // The first multiple of 3 whose tryte below is at or after
            // the cursor; the cursor is never below -1.
            let at = up_to_word(cursor + 1);
            offsets.push(at);
            // Each field is at most memory's size; saturating keeps a sum
            // of very many from wrapping, and try_layout refuses it.
            cursor = (at - 1).saturating_add(f.size);
        } else {
            offsets.push(cursor);
            cursor = cursor.saturating_add(f.size);
        }
    }
    (offsets, Layout { size: round(cursor - first, word_aligned), word_aligned })
}

/// A word-aligned size rounds up to whole words, so arrays tile.
fn round(size: i64, word_aligned: bool) -> i64 {
    if word_aligned { up_to_word(size.min(i64::MAX - 2)) } else { size }
}

/// The first multiple of 3 at or above `n`, which is never negative.
fn up_to_word(n: i64) -> i64 {
    (n + 2) / 3 * 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(ty: Ty) -> Field {
        Field { name: String::new(), public: true, ty }
    }

    #[test]
    fn struct_layout_follows_abi_example() {
        // abi.md 1.2: int a; tryte b; tryte c; int d;
        let mut adts = Adts::default();
        let s = ItemId(0);
        adts.structs.insert(s, [Ty::Word, Ty::Tryte, Ty::Tryte, Ty::Word].map(field).to_vec());
        let (offsets, l) = adts.struct_layout(s);
        assert_eq!(offsets, vec![0, 2, 3, 6]);
        assert_eq!(l, Layout { size: 9, word_aligned: true });
        assert_eq!(adts.layout(&Ty::Array(Box::new(Ty::Adt(s, vec![])), 2)).size, 18);
    }

    #[test]
    fn enum_layout_follows_abi_examples() {
        // abi.md 1.3: Shape { Dot, Circle(Word), Line(Word, Tryte) }
        let mut adts = Adts::default();
        let shape = ItemId(0);
        adts.enums.insert(
            shape,
            vec![vec![], vec![field(Ty::Word)], vec![field(Ty::Word), field(Ty::Tryte)]],
        );
        let shape = adts.enum_layout(shape);
        assert_eq!((shape.tag, shape.tag_offset), (WORD, 0));
        assert_eq!(shape.payloads, vec![vec![], vec![3], vec![3, 5]]);
        assert_eq!(shape.layout, Layout { size: 9, word_aligned: true });
        // Key { None, Char(Tryte), Pair(Trit, Tryte) }
        let key = ItemId(1);
        adts.enums.insert(
            key,
            vec![vec![], vec![field(Ty::Tryte)], vec![field(Ty::Trit), field(Ty::Tryte)]],
        );
        let key = adts.enum_layout(key);
        assert_eq!((key.tag, key.tag_offset), (TRYTE, 0));
        assert_eq!(key.payloads, vec![vec![], vec![1], vec![1, 2]]);
        assert_eq!(key.layout, Layout { size: 3, word_aligned: false });
        // A fieldless enum is its tag alone.
        let unit = ItemId(2);
        adts.enums.insert(unit, vec![vec![], vec![]]);
        assert_eq!(adts.layout(&Ty::Adt(unit, vec![])), TRYTE);
    }

    #[test]
    fn copy_types() {
        assert!(is_copy(&Ty::Array(Box::new(Ty::Ptr(false, Box::new(Ty::Word))), 3)));
        assert!(!is_copy(&Ty::Array(Box::new(Ty::Adt(ItemId(0), vec![])), 3)));
        assert!(!is_copy(&Ty::Slice(Box::new(Ty::Word))));
        assert!(!is_copy(&Ty::Adt(ItemId(0), vec![])));
    }

    #[test]
    fn a_type_larger_than_memory_has_no_layout() {
        let adts = Adts::default();
        let words = |n| Ty::Array(Box::new(Ty::Word), n);
        assert_eq!(adts.try_layout(&words(MEMORY_TRYTES / 3)).map(|l| l.size), Some(MEMORY_TRYTES));
        assert_eq!(adts.try_layout(&words(MEMORY_TRYTES / 3 + 1)), None);
        let huge = Ty::Array(Box::new(words(i64::MAX / 2)), i64::MAX / 2);
        assert_eq!(adts.try_layout(&huge), None);
    }
}
