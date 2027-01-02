// What the operators of a constant give (consts.rs, docs/tryst.md section
// 6): the same as at run time, where they wrap.
//
// A value is a `DWord`: an integer or a pointer as itself, a `Trit` as -1,
// 0 or 1, and a `bool` as 1 or -1.

use front::syntax::BinOp;
use table::Type;

// What is known of a constant.
#[derive(Copy, Clone)]
pub enum Const {
    Unknown,
    Waits,                      // for those it names: naming it again is a circle
    Is(DWord),
}

pub const TRUE: DWord = 1;
pub const FALSE: DWord = -1;

fn of_bool(b: bool) -> DWord { if b { TRUE } else { FALSE } }

// Whether `v` fits an integer type or a `Trit`.
pub fn fits(v: DWord, ty: Type) -> bool { wrap(v, ty) == v }

// `v` in the range of `ty`: its low trits.
pub fn wrap(v: DWord, ty: Type) -> DWord {
    match ty {
        Type::Trit => v as Trit as DWord,
        Type::Tryte => v as Tryte as DWord,
        Type::Word | Type::Ptr(..) => v as Word as DWord,
        _ => v,
    }
}

// `a op b`, both of type `ty` but for a shift's count, a `Word`. None is a
// division by zero. The low trits of a result in a `DWord` are those of it
// in `ty`.
pub fn binary(op: BinOp, a: DWord, b: DWord, ty: Type) -> Option[DWord] {
    Some(match op {
        BinOp::Add => wrap(a.wrapping_add(b), ty),
        BinOp::Sub => wrap(a.wrapping_sub(b), ty),
        BinOp::Mul => wrap(a.wrapping_mul(b), ty),
        BinOp::Div | BinOp::Rem if b == 0 => return None,
        BinOp::Div => wrap(a / b, ty),
        BinOp::Rem => wrap(a % b, ty),
        BinOp::Shl => wrap(a << b as Word, ty),
        BinOp::Shr => wrap(a >> b as Word, ty),
        BinOp::Tmin => a & b,
        BinOp::Tmax => a | b,
        BinOp::Cmp => (a <=> b) as DWord,
        BinOp::Eq => of_bool(a == b),
        BinOp::Ne => of_bool(a != b),
        BinOp::Lt => of_bool(a < b),
        BinOp::Le => of_bool(a <= b),
        BinOp::Gt => of_bool(a > b),
        BinOp::Ge => of_bool(a >= b),
        BinOp::LogAnd => of_bool(a == TRUE && b == TRUE),
        BinOp::LogOr => of_bool(a == TRUE || b == TRUE),
    })
}
