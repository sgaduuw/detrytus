//! The complete programs of docs/tryst.md sections 24 to 31 (```rust
//! blocks; fragments and refusals are ```text), each compiled and run on
//! the bare machine for the value its text works out. A block added
//! there needs its value added here.

mod common;

use common::*;

/// Each block's exit value, in the order the blocks appear.
const VALUES: [i64; 12] = [
    39,   // 24: a closure adding its capture
    23,   // 24: FnMut, FnOnce and a where-clause bound
    5,    // 24: a closure kept in a struct
    6,    // 25: for over a slice, for inout
    2,    // 25: the slice methods
    3,    // 25: the Option and Result helpers
    6,    // 25: a program's own Iterator
    490,  // 25: the adapters
    17,   // 26: borrow-holding types
    2143, // 29: what is dropped, and when
    1374, // 30: a `Vec` of structs that own text
    8,    // 31: a `Show` of the program's own, and widths
];

/// The ```rust blocks from section 24 to the end of section 31.
fn blocks() -> Vec<(usize, String)> {
    let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/tryst.md"))
        .expect("docs/tryst.md");
    let lines: Vec<&str> = doc.lines().collect();
    let start = lines.iter().position(|l| l.starts_with("## 24.")).expect("section 24");
    let end = lines.iter().position(|l| l.starts_with("## 32.")).unwrap_or(lines.len());
    let mut out = Vec::new();
    let mut i = start;
    while i < end {
        if lines[i].trim() == "```rust" {
            let close = (i + 1..end).find(|&j| lines[j].trim() == "```").expect("a closed block");
            out.push((i + 1, lines[i + 1..close].join("\n")));
            i = close;
        }
        i += 1;
    }
    out
}

#[test]
fn every_complete_program_of_sections_24_to_31_runs() {
    let blocks = blocks();
    assert_eq!(blocks.len(), VALUES.len(), "a block was added or removed: list its value");
    for ((line, src), want) in blocks.iter().zip(VALUES) {
        assert_eq!(exit(src), want, "the block at docs/tryst.md:{line}");
    }
}
