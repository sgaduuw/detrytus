//! `TRYST_CASES` (src/cases.rs). The variable is the process's, so the
//! programs are compiled by this test binary run again.

mod common;

use std::path::PathBuf;
use std::process::Command;

use common::*;
use detrytus_tryst::{Options, compile_with};

#[test]
#[ignore = "run by what_is_kept, with TRYST_CASES set"]
fn compile_some() {
    let files = [("main.tst", "mod m;\nfn main() { }"), ("m.tst", ""), ("c/lib.tst", "// é\n")];
    with_files(&files, |root| {
        let c = [("c".to_string(), root.parent().unwrap().join("c/lib.tst"))];
        let opts = Options { tests: true, ..Options::default() };
        compile_with(root, &c, &opts).unwrap();
    });
    with_file("pub fn f() {}", |root| {
        let opts = Options { section: Some("s".into()), checks: true, tests: false };
        compile_with(root, &[], &opts).unwrap();
    });
    // The same twice, each in a directory of its own, is one case.
    refused("mod gone;");
    refused("mod gone;");
    detrytus_tryst::lex::tokens("1z", "t.tst").unwrap_err();
}

#[test]
fn what_is_kept() {
    let dir = std::env::temp_dir().join(format!("detrytus-tryst-cases-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ran = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "compile_some"])
        .env("TRYST_CASES", &dir)
        .output()
        .unwrap();
    let kept: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().path()).collect();
    let mut kept: Vec<String> = kept.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
    kept.sort();
    assert_eq!(
        kept,
        [
            "checks\nsection s\nroot main.tst\nfile 13 main.tst\npub fn f() {}\n",
            "root main.tst\nfile 9 main.tst\nmod gone;\n",
            "tests\ncrate c c/lib.tst\nroot main.tst\nfile 20 main.tst\nmod m;\nfn main() { }\n\
             file 6 c/lib.tst\n// é\n\nfile 0 m.tst\n\n",
            "text 2 t.tst\n1z\n",
        ]
    );
}
