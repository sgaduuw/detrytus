// A debug assert that fails (docs/tryst.md section 9): a build with
// --checks panics on it, one without runs past it.
extern fn putc(c: Word);

fn main() {
    let n = 2;
    debug_assert(n == 3);
    unsafe {
        putc('o');
        putc('k');
        putc('\n');
    }
}
