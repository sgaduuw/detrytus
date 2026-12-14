//! `run --threads` (#114, stage 3): parallel mode from the command. Each
//! run is bounded in wall time, which only turns a hang into a failure,
//! and each test asserts only what no schedule can change: an example's
//! output and status, the order-free set of greetings from harts.s, an
//! exit status and a message, the harts `--stats` names. The refusals
//! are usage transcripts in golden/run.toml.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long one run may take before the test fails.
const GIVE_UP: Duration = Duration::from_secs(30);

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// Run the command with `args` from the repository's root, stdin empty;
/// its status, stdout and stderr. A run past `GIVE_UP` is killed and
/// fails the test.
fn detrytus(args: &[&str]) -> (i32, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_detrytus"))
        .args(args)
        .current_dir(root())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        out.read_to_string(&mut text).unwrap();
        text
    });
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        err.read_to_string(&mut text).unwrap();
        text
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > GIVE_UP {
            let _ = child.kill();
            panic!("detrytus {args:?} ran past {GIVE_UP:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    (status.code().unwrap_or(-1), reader.join().unwrap(), errors.join().unwrap())
}

/// A program in a file of its own, for `run`.
fn program(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("detrytus-threads-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, source).unwrap();
    path.display().to_string()
}

const FIXED: [&str; 4] = ["--seed", "1958", "--clock", "1767225600"];

/// Every example, as the example cases run it, under `--threads
/// --no-jit` and under rounds with `--no-jit`: the same status and
/// output, but for what the schedule or the host's clock decides.
#[test]
fn every_example_runs_under_threads() {
    let echo = program("echo.in", "Setun, 1958\n\0ok");
    let cases: [(&str, &[&str]); 11] = [
        ("hello.s", &[]),
        ("bsearch.s", &[]),
        ("paging.s", &[]),
        ("sections.s", &[]),
        ("harts.s", &["--harts", "3"]),
        ("harts.s", &[]),
        ("echo.s", &["--input", &echo]),
        ("clock.s", &[]),
        ("console-size.s", &[]),
        ("entropy.s", &[]),
        ("net.s", &["--net", "loop"]),
    ];
    for (example, extra) in cases {
        let file = format!("examples/{example}");
        let mut args = vec!["run", &file, "--no-jit"];
        args.extend(FIXED);
        args.extend(extra);
        let rounds = detrytus(&args);
        args.push("--threads");
        let threads = detrytus(&args);
        let what = format!("{example} {extra:?}");
        assert_eq!(threads.0, rounds.0, "{what}: status; stderr {:?}", threads.2);
        match (example, extra.len()) {
            // Each worker's greeting, in whichever order they came.
            ("harts.s", 2) => {
                let mut lines: Vec<&str> = threads.1.lines().collect();
                let mut want: Vec<&str> = rounds.1.lines().collect();
                lines.sort();
                want.sort();
                assert_eq!(lines, want, "{what}");
            }
            // The time read, a microsecond a tick in either mode: the
            // seconds `--clock` gave, and a fraction the host decides.
            ("clock.s", _) => {
                let (seconds, _) = threads.1.split_once('.').expect("seconds.fraction");
                assert_eq!(seconds, "1767225600", "{what}: {:?}", threads.1);
            }
            _ => assert_eq!(threads.1, rounds.1, "{what}"),
        }
    }
}

/// Hart 0 starts hart 1 and both stop themselves: nothing can run again
/// and nothing will power off. The run ends with a message and the step
/// limit's status (decision D9), as rounds mode would end at its limit.
#[test]
fn every_hart_stopped_ends_the_run_with_status_124() {
    let source = "
        .equ  SLOTS, -59049
        .equ  LOCAL, -78732
        .equ  START_PC, -9
        .equ  CONTROL, -3
        li    t1, SLOTS + 27
        la    t2, stop
        sw    t2, START_PC(t1)
        li    t2, 1
        sw    t2, CONTROL(t1)
stop:   li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
";
    let file = program("stop.s", source);
    let (status, _, stderr) = detrytus(&["run", &file, "--threads", "--no-jit", "--harts", "2"]);
    assert_eq!(status, 124, "{stderr:?}");
    assert!(stderr.contains("detrytus: every hart has stopped"), "{stderr:?}");
}

/// `--input`'s bytes are there from the first read, and then the console
/// is closed (CLOSED, -2), not merely empty (-1), as without a live
/// console no more can come. The program waits through empty reads, so
/// a console left open would keep it waiting.
#[test]
fn input_is_there_from_the_start_and_then_closed() {
    let source = "
        .equ  CONSOLE_IN, -19680
        .equ  POWER, -39366
        li    t0, CONSOLE_IN
        li    s0, 0               # characters read
        lw    t2, 0(t0)
        blez  t2, early           # the first read must find a character
1:      addi  s0, s0, 1
2:      lw    t2, 0(t0)
        bgtz  t2, 1b
        li    t3, -1
        beq   t2, t3, 2b          # empty: wait for more or the close
        li    t6, POWER
        sw    s0, 0(t6)
early:  li    t6, POWER
        li    a0, 99
        sw    a0, 0(t6)
";
    let file = program("input.s", source);
    let input = program("input.in", "trits");
    let (status, _, stderr) = detrytus(&["run", &file, "--threads", "--no-jit", "--input", &input]);
    assert_eq!(status, 5, "{stderr:?}");
}

/// `--stats` under threads: the wall time, `exit N` where a pattern can
/// find it, and every hart number that ran with its instructions; no
/// count of steps, which parallel mode has not.
#[test]
fn stats_give_the_exit_and_every_harts_instructions() {
    let (status, _, stderr) =
        detrytus(&["run", "examples/harts.s", "--harts", "3", "--threads", "--no-jit", "--stats"]);
    assert_eq!(status, 0, "{stderr:?}");
    let line = stderr.lines().find(|l| l.starts_with("detrytus: ")).expect("a stats line");
    let rest = line.strip_prefix("detrytus: ").unwrap();
    let (wall, rest) = rest.split_once(" s, ").expect("the wall time first");
    assert!(wall.parse::<f64>().is_ok(), "{line:?}");
    let (exit, instret) = rest.split_once(", instret ").expect("exit, then instret");
    assert_eq!(exit, "exit 0", "{line:?}");
    let harts: Vec<(i64, i64)> = instret
        .split(' ')
        .map(|h| h.split_once(':').expect("HART:COUNT"))
        .map(|(h, n)| (h.parse().unwrap(), n.parse().unwrap()))
        .collect();
    assert_eq!(harts.iter().map(|&(h, _)| h).collect::<Vec<_>>(), [-1, 0, 1], "{line:?}");
    assert!(harts.iter().all(|&(_, n)| n > 0), "{line:?}");
    assert!(!line.contains("steps"), "{line:?}");
}
