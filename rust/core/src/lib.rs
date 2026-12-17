//! The detrytus machine: balanced-ternary harts, their bus and devices,
//! with no dependencies.
//!
//! Status: the integer core, traps, delegation, interrupts, the timer,
//! single step, paged virtual memory, up to 729 harts with the hart
//! controller, the interrupt controller for devices, the block device
//! compressed bundles, the ternary floating point unit, the binary
//! floating point coprocessor, the network device and the real-time
//! clock. Debug
//! triggers are specified but not implemented yet.

pub mod accel;
pub mod alu;
pub mod block;
pub mod bus;
pub mod clock;
pub mod compressed;
pub mod entropy;
pub mod fastmap;
pub mod float;
pub mod fpu;
pub mod hart;
pub mod harts;
pub mod image;
pub mod irq;
pub mod isa;
pub mod latency;
pub mod machine;
pub mod memory;
pub mod mmu;
pub mod net;
pub mod packed;
mod privileged;
pub mod ram;
pub mod trits;

pub use machine::{Hotplug, Idle, Machine, Outcome};
/// The clock moved on, held below its end (privileged.rs).
/// For detrytus-parallel, not a stable interface.
#[doc(hidden)]
pub use privileged::advance;
