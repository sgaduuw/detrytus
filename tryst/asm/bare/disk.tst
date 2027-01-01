// The block device by polling (docs/platform.md), as the place files are
// read from and the result is written to. For one hart in rounds mode,
// which needs no fences.
//
// The disk is one run of trytes. First, in words: what to do, how many
// files, and how long the current directory's name is; then for each file
// how long its name and its text are. Then the texts of all these, in
// that order. The result goes over it from the start: text, a -9841, and
// what an image holds.

use asm::files::Files;
use asm::text;

const PAGE: Word = 19683;
const HALF: Word = 9841;
const DEVICE: Word = -275562;
const READ: Word = 1;
const WRITE: Word = -1;
const BUSY: Word = 1;

// RAM for whole blocks.
struct Pages { room: Vec[Tryte], first: Word, count: Word }

impl Pages {
    fn new(count: Word) -> Pages {
        let mut room: Vec[Tryte] = Vec::new();
        if !room.try_reserve((count + 1) * PAGE) { panic("out of memory"); }
        room.push(0);
        // SAFETY: only its address is used.
        let at = unsafe { builtin::addr(room[0]) } as Word;
        // Page p begins at p * PAGE - HALF.
        Pages { room: room, first: (at + HALF + PAGE - 1) / PAGE, count: count }
    }

    fn at(self, i: Word) -> Word { self.first * PAGE - HALF + i }

    fn text(self, i: Word, n: Word) -> [Tryte] from self {
        // SAFETY: `room` has memory for the pages, and a block filled it.
        unsafe { builtin::slice(self.at(i) as *const Tryte, n) }
    }

    fn put(inout self, i: Word, s: [Tryte]) {
        if s.len() == 0 { return; }
        // SAFETY: `room` has memory for the pages, and `s` fits in them.
        unsafe { builtin::copy(self.at(i) as *mut Tryte, builtin::addr(s[0]), s.len()); }
    }

    // All of them to or from the blocks from `block` on.
    fn move_blocks(self, command: Word, block: Word) {
        let mut list: Vec[Word] = Vec::new();
        for i in 0..self.count { list.push(self.first + i); }
        // SAFETY: the device's registers, and the pages are ours.
        let status = unsafe {
            *((DEVICE - 6) as *mut Word) = block;
            *((DEVICE - 3) as *mut Word) = self.count;
            *(DEVICE as *mut Word) = builtin::addr(list[0]) as Word;
            *((DEVICE + 3) as *mut Word) = command;
            while *((DEVICE + 6) as *const Word) == BUSY {}
            *((DEVICE + 6) as *const Word)
        };
        if status != 0 { panic("the disk failed"); }
    }
}

// The `n` trytes from `at` on.
fn read(at: Word, n: Word) -> String {
    if n == 0 { return String::new(); }
    let first = at / PAGE;
    let pages = Pages::new((at + n - 1) / PAGE - first + 1);
    pages.move_blocks(READ, first);
    String::of(pages.text(at - first * PAGE, n))
}

struct Entry { name: String, at: Word, len: Word }

pub struct Disk { pub task: Word, current: String, entries: Vec[Entry] }

impl Disk {
    pub fn new() -> Disk {
        let word = fn(s: [Tryte], i: Word) {
            s[i * 3] as Word + s[i * 3 + 1] as Word * PAGE + s[i * 3 + 2] as Word * PAGE * PAGE
        };
        let count = word(read(0, 6)[..], 1);
        let head = read(0, count * 6 + 9);
        let task = word(head[..], 0);
        let len = word(head[..], 2);
        let mut at = head.len();
        let current = read(at, len);
        at += len;
        let mut entries: Vec[Entry] = Vec::new();
        for i in 0..count {
            let name = word(head[..], i * 2 + 3);
            let len = word(head[..], i * 2 + 4);
            entries.push(Entry { name: read(at, name), at: at + name, len: len });
            at += name + len;
        }
        Disk { task: task, current: current, entries: entries }
    }

    // The first file's: empty for source from no file.
    pub fn first(self) -> [Tryte] from self { self.entries[0].name[..] }
}

impl Files for Disk {
    // There are no links here, and no directories: in `a/../b` there need
    // be no `a`.
    fn real(inout self, path: [Tryte]) -> String {
        let mut all = String::new();
        if path.len() == 0 || path[0] != '/' { all.append(self.current[..]); all.append("/"); }
        all.append(path);
        let mut parts: Vec[Tryte] = Vec::new();
        let mut at = 0;
        while at < all.len() {
            let end = text::run(all[..], at, fn(c) c != '/');
            let part = all[at..end];
            if part.same("..") {
                // Back over a '/' that is a character of its own.
                while let Some(c) = parts.pop() {
                    if c == '/' && parts.last().is_none_or(fn(lead) lead >= 0) { break; }
                }
            } else if part.len() > 0 && !part.same(".") {
                parts.push('/');
                parts.append(part);
            }
            at = end + 1;
        }
        if parts.is_empty() { parts.push('/'); }
        String::of(parts[..])
    }

    fn read(inout self, path: [Tryte]) -> Result[String, String] {
        let real = self.real(path);
        let mut named = fn(e: Entry) e.name[..].same(path) || e.name[..].same(real[..]);
        let Some(i) = self.entries[..].position(inout named) else {
            return Err(String::of("No such file or directory"));
        };
        Ok(read(self.entries[i].at, self.entries[i].len))
    }
}

// What is written goes to the disk a block at a time.
pub struct Out { page: Pages, block: Word, used: Word }

impl Out {
    pub fn new() -> Out { Out { page: Pages::new(1), block: 0, used: 0 } }

    pub fn finish(inout self) {
        self.page.move_blocks(WRITE, self.block);
    }
}

impl Writer for Out {
    fn write(inout self, s: [Tryte]) {
        let mut at = 0;
        while at < s.len() {
            if self.used == PAGE {
                self.page.move_blocks(WRITE, self.block);
                self.block += 1;
                self.used = 0;
            }
            let n = (s.len() - at).min(PAGE - self.used);
            self.page.put(self.used, s[at..at + n]);
            self.used += n;
            at += n;
        }
    }
}
