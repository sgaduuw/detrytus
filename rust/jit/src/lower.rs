//! How compiled code loads from and stores to RAM, per layout: the one
//! part of compiling that depends on how a memory keeps its pages
//! (`JitMemory::Layout`). `compile` and `Gen` keep everything else, the
//! arithmetic, the control flow and the helper calls, for every layout.

use cranelift_codegen::ir::{FuncRef, Value};

use detrytus_core::isa::Decoded;

use crate::Gen;

pub(crate) mod packed;
pub(crate) mod tryte;

/// The inline loads and stores for one RAM layout.
///
/// A page slot holds what the layout's `JitMemory::ram_page` gave for
/// the page; the lowering decides what that points at, when an access
/// may take it, and how it reads or writes there. Anything it does not
/// make inline it makes through the load and store helpers, which run
/// the core's code on any memory.
pub(crate) trait Lower {
    /// Whether compiled code keeps `fence` in place, as a call of the
    /// memory's own `fence` that does not end the block, rather than
    /// leaving it to the interpreter (survey decision 8): on the layout
    /// harts on threads share, where a barrier must sit where the guest
    /// put it for guest-level ordering to hold, and to be tested. The
    /// interpreter's `fence` runs nothing else, so the two agree.
    const FENCE: bool = false;

    /// Compile load or store instruction `d` (`Class::Load` or
    /// `Class::Store`) at pc, which goes on at `next`: `cx` is the
    /// call's `Ctx`, `load` and `store` the helpers. Leaves the builder
    /// in the block that follows the access.
    fn access(
        g: &mut Gen<'_>,
        cx: Value,
        load: FuncRef,
        store: FuncRef,
        d: &Decoded,
        pc: i64,
        next: i64,
    );
}
