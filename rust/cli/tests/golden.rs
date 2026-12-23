//! The `detrytus` command's output, held to recorded transcripts.
//!
//! Each file in tests/golden/ lists cases: arguments, optional stdin and
//! debugger script, and the exact stdout, stderr and exit status. They
//! were recorded when the Python tools were retired (docs/rust-plan.md,
//! phase 6), from inputs on which the Python and Rust commands agreed
//! character for character, so they carry that agreement forward.
//!
//! A case may also name a `file` the command writes, whose bytes must be
//! `file_hex`. In arguments and outputs, {root} is the repository,
//! {here} this directory and {tmp} a scratch directory for the case. To accept new
//! output after a deliberate change, run with DETRYTUS_UPDATE_GOLDEN=1
//! and review the diff. Only the outputs that changed are written back,
//! in the files' own style (`record`); every other byte is kept, comments
//! too, though not one on the same line as a value that changed.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use toml::{Table, Value};
use toml_edit::DocumentMut;

fn here() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").canonicalize().unwrap()
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

struct Places {
    root: String,
    here: String,
    tmp: String,
}

impl Places {
    fn fill(&self, text: &str) -> String {
        text.replace("{here}", &self.here).replace("{root}", &self.root).replace("{tmp}", &self.tmp)
    }

    /// Paths back to placeholders, the most specific first.
    fn generalise(&self, text: &str) -> String {
        text.replace(&self.tmp, "{tmp}").replace(&self.here, "{here}").replace(&self.root, "{root}")
    }
}

fn strings(case: &Table, key: &str) -> Vec<String> {
    case.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
        .unwrap_or_default()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Run one case; its actual (status, stdout, stderr), placeholders back
/// in, and the hex of the file it names, if it names one.
fn run(case: &Table, places: &Places) -> (i64, String, String, Option<String>) {
    let binary = env!("CARGO_BIN_EXE_detrytus");
    // Steps that build what the case needs, such as an image.
    for setup in case.get("setup").and_then(Value::as_array).into_iter().flatten() {
        let args: Vec<String> =
            setup.as_array().unwrap().iter().map(|v| places.fill(v.as_str().unwrap())).collect();
        let done = Command::new(binary).args(&args).current_dir(&places.root).output().unwrap();
        assert!(done.status.success(), "setup {args:?}: {}", String::from_utf8_lossy(&done.stderr));
    }
    if let Some(script) = case.get("script").and_then(Value::as_str) {
        fs::write(Path::new(&places.tmp).join("script.txt"), script).unwrap();
    }
    let args: Vec<String> = strings(case, "args").iter().map(|a| places.fill(a)).collect();
    let cwd =
        case.get("cwd").and_then(Value::as_str).map_or(places.root.clone(), |c| places.fill(c));
    let mut child = Command::new(binary)
        .args(&args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = case.get("stdin").and_then(Value::as_str).unwrap_or("").to_string();
    let mut pipe = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        use std::io::Write;
        let _ = pipe.write_all(stdin.as_bytes());
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let status = i64::from(out.status.code().unwrap_or(-1));
    let text = |b: &[u8]| places.generalise(&String::from_utf8_lossy(b));
    let file = case.get("file").and_then(Value::as_str).map(|f| {
        fs::read(places.fill(f)).map(|b| hex(&b)).unwrap_or_else(|e| format!("unreadable: {e}"))
    });
    (status, text(&out.stdout), text(&out.stderr), file)
}

#[test]
fn transcripts_match() {
    let update = std::env::var_os("DETRYTUS_UPDATE_GOLDEN").is_some();
    let mut files: Vec<PathBuf> = fs::read_dir(here())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    files.sort();
    let (mut count, mut failures) = (0, Vec::new());
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        let data: Table = text.parse().unwrap();
        let mut doc: DocumentMut = text.parse().unwrap();
        let mut changed = false;
        let cases = data.get("case").and_then(Value::as_array).unwrap();
        for (i, case) in cases.iter().enumerate() {
            let case = case.as_table().unwrap();
            let tmp = tempdir(&format!("{}-{count}", path.file_stem().unwrap().to_string_lossy()));
            let places = Places {
                root: root().display().to_string(),
                here: here().display().to_string(),
                tmp: tmp.display().to_string(),
            };
            let (status, stdout, stderr, file) = run(case, &places);
            let _ = fs::remove_dir_all(&tmp);
            count += 1;
            let want = (
                case["status"].as_integer().unwrap(),
                case["stdout"].as_str().unwrap().to_string(),
                case["stderr"].as_str().unwrap().to_string(),
            );
            let want_file = case.get("file_hex").and_then(Value::as_str).map(str::to_string);
            if want == (status, stdout.clone(), stderr.clone()) && want_file == file {
                continue;
            }
            if update {
                record(&mut doc, i, status, &stdout, &stderr, file.as_deref());
                changed = true;
                continue;
            }
            let name = case["name"].as_str().unwrap();
            failures.push(format!(
                "{} :: {name}\n  status {} -> {status}\n  stdout {:?}\n      -> {stdout:?}\n  stderr {:?}\n      -> {stderr:?}\n  file {want_file:?}\n      -> {file:?}",
                path.display(),
                want.0,
                want.1,
                want.2
            ));
        }
        if changed {
            fs::write(&path, doc.to_string()).unwrap();
        }
    }
    assert!(count > 100, "found only {count} cases");
    assert!(
        failures.is_empty(),
        "{} of {count} transcripts differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("detrytus-golden-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// Write case `i`'s outputs into `doc`, each only if it differs from what
/// is there, so an unchanged output keeps the way it is written. A
/// `file_hex` is written only when the case names a file.
fn record(
    doc: &mut DocumentMut,
    i: usize,
    status: i64,
    stdout: &str,
    stderr: &str,
    file: Option<&str>,
) {
    let case = doc["case"].as_array_of_tables_mut().unwrap().get_mut(i).unwrap();
    if case.get("status").and_then(|v| v.as_integer()) != Some(status) {
        case["status"] = toml_edit::value(status);
    }
    let strings = [("stdout", Some(stdout)), ("stderr", Some(stderr)), ("file_hex", file)];
    for (key, new) in strings {
        let Some(new) = new else { continue };
        if case.get(key).and_then(|v| v.as_str()) != Some(new) {
            case[key] = toml_edit::Item::Value(styled(new));
        }
    }
}

/// A string as the golden files write it: `""` when empty, a multi-line
/// literal (`'''`, its first newline dropped by TOML) for text over several
/// lines that a literal can hold, else whatever string toml_edit picks.
fn styled(text: &str) -> toml_edit::Value {
    let literal = !text.contains("'''")
        && !text.ends_with('\'')
        && text.chars().all(|c| c == '\n' || c == '\t' || !c.is_control());
    let mut value: toml_edit::Value = if text.contains('\n') && literal {
        format!("'''\n{text}'''").parse().unwrap()
    } else {
        text.into()
    };
    value.decor_mut().set_prefix(" ");
    value
}

/// Every golden file, rewritten with each case's outputs as they are, is
/// the same file byte for byte: the regenerator adds no churn.
#[test]
fn recording_unchanged_outputs_keeps_every_file() {
    for entry in fs::read_dir(here()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "toml") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        let data: Table = text.parse().unwrap();
        let mut doc: DocumentMut = text.parse().unwrap();
        for (i, case) in data["case"].as_array().unwrap().iter().enumerate() {
            let s = |k: &str| case[k].as_str().unwrap().to_string();
            let file = case.get("file_hex").and_then(Value::as_str);
            record(
                &mut doc,
                i,
                case["status"].as_integer().unwrap(),
                &s("stdout"),
                &s("stderr"),
                file,
            );
        }
        assert_eq!(doc.to_string(), text, "{}", path.display());
    }
}

/// A multi-line output the files write as a literal is written so again,
/// exactly as it is there.
#[test]
fn styled_writes_each_files_literals_as_they_are() {
    let mut seen = 0;
    for entry in fs::read_dir(here()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "toml") {
            continue;
        }
        let doc: DocumentMut = fs::read_to_string(&path).unwrap().parse().unwrap();
        for case in doc["case"].as_array_of_tables().unwrap() {
            for key in ["stdout", "stderr"] {
                let value = case[key].as_value().unwrap();
                let written = value.to_string();
                if written.trim_start().starts_with("'''") {
                    assert_eq!(styled(value.as_str().unwrap()).to_string(), written);
                    seen += 1;
                }
            }
        }
    }
    assert!(seen > 100, "only {seen} literals");
}

/// A changed output is written in the files' style, and reads back as the
/// same text, whatever it holds.
#[test]
fn styled_text_reads_back_the_same() {
    let cases = [
        ("", "\"\""),
        ("one line", "\"one line\""),
        ("two\nlines\n", "'''\ntwo\nlines\n'''"),
        ("\nstarts with a newline\n", "'''\n\nstarts with a newline\n'''"),
        ("no newline at the end\nhere", "'''\nno newline at the end\nhere'''"),
    ];
    for (text, want) in cases {
        assert_eq!(styled(text).to_string().trim_start(), want, "{text:?}");
    }
    let awkward =
        ["has ''' in it\n", "a\u{1b}[0m escape\n", "ends with a quote\n'", "cr\r\n", "tab\there\n"];
    for text in cases.iter().map(|(t, _)| *t).chain(awkward) {
        let doc: DocumentMut = format!("x ={}\n", styled(text)).parse().unwrap();
        assert_eq!(doc["x"].as_str(), Some(text), "{text:?}");
    }
}

/// Changed outputs go into the file where the old ones were, with the
/// status an integer, a new `file_hex` after the case's other keys, and
/// every comment and unchanged case left alone.
#[test]
fn recording_changed_outputs_edits_in_place() {
    let text = "# head\n\n[[case]]\nname = \"a\"\nstatus = 0\nstdout = \'\'\'\nold\n\'\'\'\nstderr = \"\"\n\n# between\n[[case]]\nname = \"b\"\nstatus = 1\nstdout = \"\"\nstderr = \'\'\n";
    let mut doc: DocumentMut = text.parse().unwrap();
    record(&mut doc, 0, 3, "new\n", "", Some("ab"));
    let want = "# head\n\n[[case]]\nname = \"a\"\nstatus = 3\nstdout = \'\'\'\nnew\n\'\'\'\nstderr = \"\"\nfile_hex = \"ab\"\n\n# between\n[[case]]\nname = \"b\"\nstatus = 1\nstdout = \"\"\nstderr = \'\'\n";
    assert_eq!(doc.to_string(), want);
    let back: Table = doc.to_string().parse().unwrap();
    assert_eq!(back["case"][0]["status"].as_integer(), Some(3));
}
