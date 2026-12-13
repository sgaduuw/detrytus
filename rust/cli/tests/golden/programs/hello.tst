// Prints through the platform console.
extern fn putc(c: Word);

fn put(c: Word) {
    unsafe { putc(c); }
}

fn main() {
    put('h');
    put('i');
    put('\n');
}
