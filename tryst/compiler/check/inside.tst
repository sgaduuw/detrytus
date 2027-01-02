// Types that contain themselves, so have no size (types.rs,
// `inside_itself`).

use checker::Checker;
use front::load::Program;
use front::syntax::NO;
use search::DEPTH;
use search::push_all;
use table::PARTS;
use table::Type;

// What `walked` has of a type.
const INSIDE: Trit = Trit::Neg;     // the walk is in it
const SOUND: Trit = Trit::Pos;      // it has none that contains itself

// A struct or an enum the walk is inside.
#[derive(Copy, Clone)]
struct Outer { ty: Word, item: Word, parts: Word }

impl Checker {
    // The type in `ty` that has no size, since a value of it holds another
    // not through a pointer: met again inside itself, or taken to grow
    // without end as `search` does; or NO. One that `ty` only names, behind
    // a pointer or as an argument, counts: what has such a pointer may ask
    // for its size.
    pub fn inside_itself(inout self, p: Program, ty: Word) -> Word {
        let found = self.held_again(p, ty);
        if found != NO { return found; }
        let parts = self.types.parts(ty);
        for part in parts[..] {
            let found = self.inside_itself(p, part);
            if found != NO { return found; }
        }
        NO
    }

    fn held_again(inout self, p: Program, ty: Word) -> Word {
        let mut next = Vec::of([ty][..]);
        let mut path: Vec[Outer] = Vec::new();
        while let Some(ty) = next.pop() {
            // After all it holds.
            if ty == NO {
                self.walked[path.pop().unwrap().ty] = SOUND;
                continue;
            }
            let (item, args) = match self.types.of(ty) {
                Type::Array(e, _) => { next.push(e); continue; }
                Type::Tuple(list) => {
                    push_all(self.types.list(list), inout next);
                    continue;
                }
                Type::Adt(item, args) => (item, args),
                _ => continue,
            };
            while self.walked.len() <= ty { self.walked.push(Trit::Zero); }
            if self.walked[ty] == SOUND { continue; }
            if self.walked[ty] == INSIDE { return ty; }
            let parts = self.types.facts(ty).parts;
            let smaller = path[..].count(fn(o) o.item == item && o.parts < parts);
            if smaller > DEPTH || parts > PARTS {
                // It grows: named is the first that came back, as it was.
                for o in path[..] {
                    if path[..].count(fn(x) x.item == o.item) > 1 { return o.ty; }
                }
                return ty;
            }
            path.push(Outer { ty: ty, item: item, parts: parts });
            self.walked[ty] = INSIDE;
            next.push(NO);
            push_all(self.held_by(p, item, args)[..], inout next);
        }
        NO
    }
}

pub fn no_size(name: [Tryte]) -> String {
    format("`{}` contains itself, so it has no size", name)
}
