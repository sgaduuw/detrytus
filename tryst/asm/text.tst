// Lines, words and blanks (text.rs): only ASCII characters count, so any
// other is part of the text it is in. A character may be two trytes, the
// first below 0, and the second may be any number, a blank's too. So a
// walk goes by characters, and a look back asks `inside`.

pub fn is_space(c: Tryte) -> bool { c == ' ' || c == '\t' || c == 11 || c == 12 }

pub fn is_digit(c: Tryte) -> bool { c >= '0' && c <= '9' }

pub fn is_name_start(c: Tryte) -> bool {
    match c {
        'a'..='z' | 'A'..='Z' | '_' | '.' => true,
        _ => false,
    }
}

pub fn is_name_char(c: Tryte) -> bool { is_name_start(c) || is_digit(c) || c == '$' }

// Whether tryte `i` is the second of a character.
pub fn inside(t: [Tryte], i: Word) -> bool { i > 0 && t[i - 1] < 0 }

// The first character from `at` on for which `f` does not hold.
pub fn run[F: Fn(Tryte) -> bool](t: [Tryte], at: Word, f: F) -> Word {
    let mut i = at;
    while i < t.len() && f(t[i]) { i += if t[i] < 0 { 2 } else { 1 }; }
    i
}

pub fn skip(t: [Tryte], at: Word) -> Word { run(t, at, is_space) }

pub fn word_end(t: [Tryte], at: Word) -> Word { run(t, at, fn(c) !is_space(c)) }

// Where the text from `at` ends without the blanks after it.
pub fn trim_end(t: [Tryte], at: Word) -> Word {
    let mut end = t.len();
    while end > at && is_space(t[end - 1]) && !inside(t, end - 1) { end -= 1; }
    end
}

pub fn line_end(t: [Tryte], at: Word) -> Word { run(t, at, fn(c) c != '\n' && c != 13) }

// Where the line after the one that ends at `end` begins.
pub fn next_line(t: [Tryte], end: Word) -> Word {
    end + (if end + 1 < t.len() && t[end] == 13 && t[end + 1] == '\n' { 2 } else { 1 })
}

pub fn has_upper(t: [Tryte]) -> bool { t.any(fn(c) c >= 'A' && c <= 'Z') }

pub fn lower(t: [Tryte]) -> String {
    let mut out = String::new();
    let mut copied = 0;
    for i in 0..t.len() {
        if t[i] >= 'A' && t[i] <= 'Z' && !inside(t, i) {
            out.append(t[copied..i]);
            out.push(t[i] as Word + 32);
            copied = i + 1;
        }
    }
    out.append(t[copied..]);
    out
}

// The word of `list` at `at`, which moves to the next.
pub fn word(list: [Tryte], inout at: Word) -> [Tryte] from list {
    let start = at;
    let end = word_end(list, at);
    at = skip(list, end);
    list[start..end]
}

// Whether `name` is one of the words of `list`.
pub fn has_word(list: [Tryte], name: [Tryte]) -> bool {
    let mut at = 0;
    while at < list.len() {
        if word(list, inout at).same(name) { return true; }
    }
    false
}

#[test]
fn a_word_of_a_list_is_whole() {
    assert(has_word("ab cd ef", "ab") && has_word("ab cd ef", "ef"));
    assert(!has_word("ab cd ef", "c") && !has_word("ab cd ef", "b cd"));
    assert(!has_word("", "ab"));
}

#[test]
fn blanks_and_line_ends_go_by_characters() {
    // U+2692 is -1, 32; U+267C is -1, 10.
    let t = "a⚒b♼c \n";
    assert_eq(word_end(t, 0), 7);
    assert_eq(line_end(t, 0), 8);
    assert_eq(trim_end("a⚒ ", 0), 3);
    assert_eq(trim_end("  ", 1), 1);
}

#[test]
fn only_ascii_letters_become_lower_case() {
    // U+26B3 is -1, 65.
    assert(lower("AdDÄ⚳Z")[..].same("addÄ⚳z"));
}
