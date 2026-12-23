// A crate: its `pub` items are what a program reaches.
extern fn putc(c: Word);

pub fn put(c: Word) {
    unsafe { putc(c); }
}

pub fn hi() {
    put('h');
    put('i');
}
