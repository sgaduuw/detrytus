//! The bare machine's memory map (docs/tryst.md section 9): the stack in
//! RAM pages 1 to `STACK_PAGES`, growing down toward the boot page; the
//! statics that are all zeros above it, reserved rather than stored; then
//! the program's code and the rest of its data.

use crate::types::{Layout, SIZE_MOST};

/// The trytes in a page (platform.md, Memory map).
const PAGE: i64 = 19683;

/// RAM pages the stack has: 3⁵, 1,594,323 words. A program runs in ring
/// +1, which is never translated (isa.md 9.5), so no page can be left
/// unmapped below the stack; the boot page under page 1 refuses stores
/// instead, and a stack that outgrows its pages stops there.
const STACK_PAGES: i64 = 243;

/// The first tryte of RAM page `p`: a page is centred on `p * PAGE`.
fn first_tryte(p: i64) -> i64 {
    p * PAGE - PAGE / 2
}

/// The `.equ` lines that place the reserved statics, each `(symbol,
/// layout)`, in order above the stack, and that tell the start code where
/// the stack ends and the program begins. Symbols the start code reads
/// are `tryst$` names, which no Tryst item can take. If the program would
/// then begin past the largest `Word`, which no address is, the index of
/// the static that is too many.
pub(super) fn lines(reserved: &[(String, Layout)]) -> Result<Vec<String>, usize> {
    let mut lines = vec![
        "# The memory map (docs/tryst.md section 9): the stack, then the".to_string(),
        "# statics that are all zeros, reserved rather than stored.".to_string(),
        format!("        .equ  tryst$stack_pages, {STACK_PAGES}"),
    ];
    // The next free tryte.
    let mut free = first_tryte(STACK_PAGES + 1);
    for (i, (symbol, layout)) in reserved.iter().enumerate() {
        // A word-aligned value is named by its first word's centre.
        let at = if layout.word_aligned { word_centre(free) } else { free };
        lines.push(format!("        .equ  {symbol}, {at}"));
        let start = at - i64::from(layout.word_aligned);
        // A static of nothing still has a tryte for its symbol to name.
        free = start + layout.size.max(1);
        if word_centre(free) > SIZE_MOST {
            return Err(i);
        }
    }
    lines.push(format!("        .equ  tryst$program, {}", word_centre(free)));
    Ok(lines)
}

/// The centre of the first word whose low tryte is `free` or above.
fn word_centre(free: i64) -> i64 {
    let centre = free + 1;
    centre + (3 - centre.rem_euclid(3)) % 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_centred_at_or_above_the_free_tryte() {
        // Word centres are multiples of 3; the word covers centre - 1.
        assert_eq!(word_centre(-1), 0);
        assert_eq!(word_centre(0), 3);
        assert_eq!(word_centre(1), 3);
        assert_eq!(word_centre(2), 3);
        assert_eq!(word_centre(3), 6);
    }

    #[test]
    fn statics_follow_the_stack_and_the_program_follows_them() {
        let word = Layout { size: 3, word_aligned: true };
        let tryte = Layout { size: 1, word_aligned: false };
        let lines = lines(&[("A".into(), tryte), ("B".into(), word), ("C".into(), tryte)]).unwrap();
        let base = (STACK_PAGES + 1) * PAGE - PAGE / 2;
        let equ = |name: &str| {
            let line = lines.iter().find(|l| l.contains(&format!(" {name},"))).unwrap();
            line.rsplit(", ").next().unwrap().parse::<i64>().unwrap()
        };
        assert_eq!(equ("tryst$stack_pages"), STACK_PAGES);
        assert_eq!(equ("A"), base);
        // B's word starts past A's tryte, at a multiple of 3 less one.
        assert_eq!(equ("B") % 3, 0);
        assert!(equ("B") - 1 > base);
        assert_eq!(equ("C"), equ("B") + 2);
        assert!(equ("tryst$program") - 1 > equ("C"));
    }

    #[test]
    fn the_program_begins_where_a_word_can_say() {
        // The most a static may have above the stack: the largest Word is
        // no multiple of 3, and the one below it is.
        let most = SIZE_MOST - 1 - 1 - first_tryte(STACK_PAGES + 1);
        let bytes = |size| ("A".to_string(), Layout { size, word_aligned: false });
        let fits = lines(&[bytes(most)]).unwrap();
        assert!(fits.last().unwrap().ends_with(&format!(", {}", SIZE_MOST - 1)), "{fits:?}");
        assert_eq!(lines(&[bytes(most + 1)]), Err(0));
        assert_eq!(lines(&[bytes(1), bytes(most), bytes(1)]), Err(1));
    }
}
