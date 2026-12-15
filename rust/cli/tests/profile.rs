//! `run --profile`: steps counted per function, checked against a program
//! whose counts follow from reading it (programs/profile.s): the main
//! loop runs four times, each calling f (3 steps) and g (8 steps, its
//! loop's local label `g$L1` folded into g).

use std::path::Path;
use std::process::Command;

fn profile() -> String {
    let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/programs/profile.s");
    let table = std::env::temp_dir().join(format!("detrytus-profile-{}.txt", std::process::id()));
    let out = Command::new(env!("CARGO_BIN_EXE_detrytus"))
        .arg("run")
        .arg("--profile")
        .arg(&table)
        .arg(program)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = std::fs::read_to_string(&table).unwrap();
    std::fs::remove_file(table).unwrap();
    text
}

/// The steps of the row with this mode and name.
fn steps(table: &str, mode: &str, name: &str) -> u64 {
    let row = table
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .find(|f| f.len() == 4 && f[2] == mode && f[3] == name)
        .unwrap_or_else(|| panic!("no row {mode} {name} in\n{table}"));
    row[0].parse().unwrap()
}

#[test]
fn steps_land_on_the_function_that_ran_them() {
    let table = profile();
    assert_eq!(steps(&table, "r+1", "g"), 32, "{table}");
    assert_eq!(steps(&table, "r+1", "f"), 12, "{table}");
    // `start` is the one setup step; `again` owns what follows it: four
    // trips of two calls, a decrement and a branch, and the two exit steps.
    assert_eq!(steps(&table, "r+1", "start"), 1, "{table}");
    assert_eq!(steps(&table, "r+1", "again"), 18, "{table}");
    // Precondition: the rows account for every step the run took.
    assert!(table.contains("63 steps"), "{table}");
}
