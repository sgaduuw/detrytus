// What `format`, `write` and the print forms call (docs/tryst.md section
// 31). The compiler checks a form's format and turns it into calls of
// `Writer::write` for its text, `Show::show` for a value and `pad` for a
// number with a width; it finds them here by name.

pub trait Writer { fn write(inout self, s: [Tryte]); }

pub trait Show { fn show[W: Writer](self, inout w: W); }

impl Writer for String { fn write(inout self, s: [Tryte]) { self.append(s); } }

fn format_start() -> String { String::new() }

// One print's text on its way to a stream.
struct Printer { stream: Word, used: Word, buf: [Tryte; 243] }

extern fn tryst_write(stream: Word, p: *const Tryte, n: Word);

fn print_start() -> Printer { Printer { stream: 1, used: 0, buf: [0; 243] } }

fn eprint_start() -> Printer { Printer { stream: 2, used: 0, buf: [0; 243] } }

fn print_end(inout p: Printer) {
    if p.used == 0 { return; }
    // SAFETY: `used` trytes of `buf` are written.
    unsafe { tryst_write(p.stream, builtin::addr(p.buf[0]), p.used); }
    p.used = 0;
}

impl Writer for Printer {
    fn write(inout self, s: [Tryte]) {
        for c in s {
            // A character of two trytes, whose first is negative, is not
            // cut in two: a stream may take each write as text.
            if self.used + (if c < 0 { 2 } else { 1 }) > 243 { print_end(inout self); }
            self.buf[self.used] = c;
            self.used += 1;
        }
    }
}

fn repeat[W: Writer](s: [Tryte], times: Word, inout w: W) {
    for i in 0..times { w.write(s); }
}

// `n` in decimal, at least `width` wide: zeros go after the sign, spaces
// before it.
fn pad[W: Writer](n: Word, width: Word, zeros: bool, inout w: W) {
    // A Word has at most 13 digits.
    let mut buf: [Tryte; 13] = [0; 13];
    let mut at = 13;
    let mut rest = n;
    loop {
        at -= 1;
        buf[at] = ('0' + builtin::abs(rest % 10)) as Tryte;
        rest /= 10;
        if rest == 0 { break; }
    }
    let short = width - (13 - at) - (if n < 0 { 1 } else { 0 });
    if !zeros { repeat(" ", short, inout w); }
    if n < 0 { w.write("-"); }
    if zeros { repeat("0", short, inout w); }
    w.write(buf[at..]);
}

impl Show for Word { fn show[W: Writer](self, inout w: W) { pad(self, 0, false, inout w); } }

impl Show for Tryte {
    fn show[W: Writer](self, inout w: W) { pad(self as Word, 0, false, inout w); }
}

impl Show for DWord {
    fn show[W: Writer](self, inout w: W) {
        let part: DWord = 1000000000000;
        let high = self / part;
        let low = (self % part) as Word;
        if high == 0 { return pad(low, 0, false, inout w); }
        // The sign is `high`'s.
        high.show(inout w);
        pad(builtin::abs(low), 12, true, inout w);
    }
}

impl Show for bool {
    fn show[W: Writer](self, inout w: W) { w.write(if self { "true" } else { "false" }); }
}

impl Show for Trit {
    fn show[W: Writer](self, inout w: W) { pad(self as Word, 0, false, inout w); }
}

impl Show for String { fn show[W: Writer](self, inout w: W) { w.write(self.text[..]); } }

impl[T: Show] Show for Box[T] { fn show[W: Writer](self, inout w: W) { (*self).show(inout w); } }

impl[T: Show] Show for Vec[T] {
    fn show[W: Writer](self, inout w: W) {
        w.write("[");
        for i in 0..self.len() {
            if i > 0 { w.write(", "); }
            self[i].show(inout w);
        }
        w.write("]");
    }
}
