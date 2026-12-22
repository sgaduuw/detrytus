// A server section with a debug assert (docs/tryst.md sections 9 and
// 28): with --checks it is code, which panics through the host's
// tryst_panic.
pub fn serve(n: Word) -> Word {
    debug_assert(n > 0);
    n
}
