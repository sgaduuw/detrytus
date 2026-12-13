//! What a hart's accesses carry to memory and the devices, and bring
//! back: [`Context`].

/// One hart's side of its accesses. The hart owns it and passes it to
/// every access, so memory and the devices keep no notion of whose turn
/// it is: in rounds mode the harts take turns on one bus, and in
/// parallel mode (platform.md, Rounds and parallel mode) each hart's
/// thread will carry its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Context {
    /// The hart making the accesses: the devices with a register per
    /// hart (the hart controller's own slot, the interrupt controller's
    /// CLAIM, the floating point coprocessor, the clock's latches)
    /// answer for it, and its own stores keep its reservation.
    pub(crate) hart: i64,
    /// Set by an access to a device page that may change what the
    /// machine looks at between steps (interrupt lines, harts started
    /// or stopped, transfers begun): the machine's fast loop
    /// (`Machine::fast_rounds`) stops at once. Cleared by the machine.
    pub(crate) touched_device: bool,
    /// How many of the hart's stores have broken another hart's
    /// reservation: a hart waiting in `wrs` may wake, so a batch of
    /// rounds, or a run of compiled code, ends after one.
    pub(crate) broken: u64,
}

impl Context {
    /// The context of hart `hart`, before any access.
    pub fn new(hart: i64) -> Self {
        Context { hart, ..Context::default() }
    }
}
