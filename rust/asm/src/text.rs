//! Lines, words and blanks as the assembler splits its source: only
//! ASCII characters count, so any other is part of the text it is in.

/// Whether c is a blank. A line's end is not one: lines are split first.
pub fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{b}' | '\u{c}')
}

/// s without the blanks around it.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// The lines of text without their ends: LF, CR LF or CR.
pub fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(['\n', '\r']) {
        lines.push(&rest[..i]);
        let end = if rest[i..].starts_with("\r\n") { 2 } else { 1 };
        rest = &rest[i + end..];
    }
    if !rest.is_empty() {
        lines.push(rest);
    }
    lines
}

/// The first word and the rest, stripped on the left.
pub fn split_first_word(text: &str) -> (&str, Option<&str>) {
    let text = text.trim_start_matches(is_space);
    match text.find(is_space) {
        None => (text, None),
        Some(i) => {
            let rest = text[i..].trim_start_matches(is_space);
            (&text[..i], (!rest.is_empty()).then_some(rest))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_end_at_lf_cr_lf_and_cr() {
        assert_eq!(split_lines("a\nb\r\nc\rd"), vec!["a", "b", "c", "d"]);
        assert_eq!(split_lines("a\n"), vec!["a"]);
        assert_eq!(split_lines("a\n\nb"), vec!["a", "", "b"]);
        assert_eq!(split_lines(""), Vec::<&str>::new());
        assert_eq!(split_lines("a\u{2028}b"), vec!["a\u{2028}b"]);
        assert_eq!(split_lines("a\r\r\n\nb"), vec!["a", "", "", "b"]);
    }

    #[test]
    fn first_word() {
        assert_eq!(split_first_word("  add a0, a1 "), ("add", Some("a0, a1 ")));
        assert_eq!(split_first_word("nop"), ("nop", None));
    }
}
