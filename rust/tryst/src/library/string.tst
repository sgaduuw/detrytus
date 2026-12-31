// `String`, text that grows (docs/tryst.md section 30), and what reads
// text. Text is trytes as section 10 has them: a character is one, or a
// negative lead and the one after it.
//
// The compiler knows `String` by this item: `s[i]` and `s[a..b]` read the
// row in `text`, a cut inside a character panics, and nothing is changed
// through them, so what is in a `String` stays text.

pub struct String {
    text: Vec[Tryte],
}

impl String {
    pub fn new() -> String { String { text: Vec::new() } }

    pub fn of(s: [Tryte]) -> String { String { text: Vec::of(s) } }

    pub fn len(self) -> Word { self.text.len() }

    pub fn is_empty(self) -> bool { self.text.is_empty() }

    pub fn clear(inout self) { self.text.truncate(0); }

    pub fn push(inout self, c: Word) {
        // Past the last character, and the halves of a UTF-16 pair.
        if c < 0 || c > 0x10FFFF || (c >= 0xD800 && c < 0xE000) { panic("not a character"); }
        if c <= 9841 { self.text.push(c as Tryte); return; }
        self.text.push((-1 - (c - 9842) / 9842) as Tryte);
        self.text.push(((c - 9842) % 9842) as Tryte);
    }

    pub fn append(inout self, s: [Tryte]) { self.text.append(s); }

    pub fn as_str(self) -> [Tryte] from self { self.text[..] }
}

// By code point. Up to the first tryte that differs the texts are the
// same, so there either each has a character's first tryte or both have
// the second of one lead. A lead is negative, and the further below zero
// the later its characters; all of them are after every single tryte.
pub fn compare_text(a: [Tryte], b: [Tryte]) -> Trit {
    for i in 0..a.len().min(b.len()) {
        if a[i] != b[i] {
            return if a[i] < 0 || b[i] < 0 { b[i] <=> a[i] } else { a[i] <=> b[i] };
        }
    }
    a.len() <=> b.len()
}

pub fn parse_word(s: [Tryte]) -> Option[Word] {
    let minus = s.len() > 0 && s[0] == '-';
    let start = if minus { 1 } else { 0 };
    if s.len() == start { return None; }
    // A Word reaches as far below zero as above it.
    let mut n = 0;
    for c in s[start..] {
        if c < '0' || c > '9' { return None; }
        n = n.checked_mul(10)?.checked_add(c as Word - '0')?;
    }
    Some(if minus { -n } else { n })
}

// The next four take whole texts, and match or cut only between
// characters.

pub fn starts_with(s: [Tryte], p: [Tryte]) -> bool {
    s.len() >= p.len() && s[..p.len()].same(p)
}

pub fn ends_with(s: [Tryte], p: [Tryte]) -> bool {
    let at = s.len() - p.len();
    at >= 0 && !inside(s, at) && s[at..].same(p)
}

pub fn find(s: [Tryte], p: [Tryte]) -> Option[Word] {
    // No rounds at all when `p` is the longer.
    for i in 0..s.len() - p.len() + 1 {
        if !inside(s, i) && starts_with(s[i..], p) { return Some(i); }
    }
    None
}

pub fn trim(s: [Tryte]) -> [Tryte] from s {
    let mut start = 0;
    let mut end = s.len();
    while start < end && blank(s[start]) { start += 1; }
    while start < end && blank(s[end - 1]) && !inside(s, end - 1) { end -= 1; }
    s[start..end]
}

// Whether tryte `i` is a character's second: that may be any number a
// character of one tryte is. It is what the compiler's code for a cut of
// a `String` tests before it panics (section 10).
fn inside(s: [Tryte], i: Word) -> bool { i > 0 && s[i - 1] < 0 }

fn blank(c: Tryte) -> bool {
    // 13 is a carriage return, which has no escape.
    c == ' ' || c == '\t' || c == '\n' || c == 13
}
