//! `run --profile`: steps counted per function, checked against a program
//! whose counts follow from reading it (programs/profile.s): the main
//! loop runs four times, each calling f (3 steps) and g (8 steps, its
//! loop's local label `g$L1` folded into g).

use std::path::Path;
use std::process::Command;

fn profile() -> String {
    profile_of(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/programs/profile.s"),
        "asm",
    )
}

/// The profile of a run of `program`; `tag` keeps the tests' files apart.
fn profile_of(program: &Path, tag: &str) -> String {
    let table =
        std::env::temp_dir().join(format!("detrytus-profile-{tag}-{}.txt", std::process::id()));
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

/// The root a program's rows name is the same on identical runs, which is
/// what lets a second run pass it to `--symbols`.
#[test]
fn the_address_space_of_identical_runs_is_the_same() {
    let paging = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/paging.s");
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_detrytus"))
            .args(["run", "--seed", "1", "--profile", "/dev/stdout"])
            .arg(&paging)
            .output()
            .unwrap();
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        // Precondition: user rows exist, so there is a space to compare.
        assert!(text.contains("r-1   space 2, "), "{text}");
        text
    };
    assert_eq!(run(), run());
}

/// A generic function's instance has a row of its own (#249): `deep` runs
/// 10,001 times and `look` twice, and a check's panic is no row.
#[test]
fn an_instance_of_a_generic_function_has_its_own_row() {
    let path = |ext: &str| {
        std::env::temp_dir().join(format!("detrytus-profile-{}.{ext}", std::process::id()))
    };
    let (source, image) = (path("tst"), path("dti"));
    std::fs::write(
        &source,
        "fn look(v: [Word], i: Word) -> Word { if i == 0 { v[i] } else { 1 + look(v, i - 1) } }
         fn deep[T: Copy](x: T, n: Word) -> Word { if n == 0 { 0 } else { 1 + deep(x, n - 1) } }
         fn main() -> Word { let v = [1, 2, 3]; look(v[..], 1) + deep((1, 2), 10000) - 10002 }",
    )
    .unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_detrytus"))
        .arg("tryst")
        .arg(&source)
        .arg("-o")
        .arg(&image)
        .status()
        .unwrap();
    assert!(built.success());
    let table = profile_of(&image, "tryst");
    std::fs::remove_file(source).unwrap();
    std::fs::remove_file(image).unwrap();
    assert!(steps(&table, "r+1", "deep$$0Word$5Word$1") > 100_000, "{table}");
    assert!(steps(&table, "r+1", "look") < 100, "{table}");
    assert!(!table.contains("look$"), "{table}");
}
