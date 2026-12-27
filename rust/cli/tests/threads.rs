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
    let mut command = Command::new(env!("CARGO_BIN_EXE_detrytus"));
    command.args(args);
    bounded(command, &format!("detrytus {args:?}"))
}

/// Run `command` as `detrytus` does, `what` naming it if it hangs.
fn bounded(mut command: Command, what: &str) -> (i32, String, String) {
    let mut child = command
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
            panic!("{what} ran past {GIVE_UP:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    (status.code().unwrap_or(-1), reader.join().unwrap(), errors.join().unwrap())
}

/// A scratch directory for one test's files, removed when it is
/// dropped, the test passing or failing.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Scratch {
        let name = format!("detrytus-threads-{}-{test}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    /// A file of `text` in the directory, for `run`: its path.
    fn file(&self, name: &str, text: &str) -> String {
        let path = self.0.join(name);
        fs::write(&path, text).unwrap();
        path.display().to_string()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const FIXED: [&str; 4] = ["--seed", "1958", "--clock", "1767225600"];

/// Every example, as the example cases run it, under `--threads`, with
/// the JIT and with `--no-jit`, and under rounds with `--no-jit`: the
/// same status and output, but for what the schedule or the host's
/// clock decides.
#[test]
fn every_example_runs_under_threads() {
    let scratch = Scratch::new("examples");
    let echo = scratch.file("echo.in", "Setun, 1958\n\0ok");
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
        let interpreted = detrytus(&args);
        args.remove(2);
        let compiled = detrytus(&args);
        for (threads, how) in [(interpreted, "--no-jit"), (compiled, "the JIT")] {
            let what = format!("{example} {extra:?}, {how}");
            same_as_rounds(example, extra, &rounds, &threads, &what);
        }
    }
}

/// What `every_example_runs_under_threads` asks of a run under threads
/// against the same run in rounds mode.
fn same_as_rounds(
    example: &str,
    extra: &[&str],
    rounds: &(i32, String, String),
    threads: &(i32, String, String),
    what: &str,
) {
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

/// Hart 0 starts hart +1 and both stop themselves, hart +1 after it has
/// said so on the console: nothing can run again and nothing will power
/// off. The run ends with a message and the step limit's status
/// (CONTEXT.md, #114 stage 3), as rounds mode would end at its limit. Three harts, as
/// the harts of `--harts 2` are 0 and -1.
#[test]
fn every_hart_stopped_ends_the_run_with_status_124() {
    let source = "
        .equ  SLOTS, -59049
        .equ  LOCAL, -78732
        .equ  START_PC, -9
        .equ  CONTROL, -3
        .equ  CONSOLE, -19683
        li    t1, SLOTS + 27
        la    t2, plus
        sw    t2, START_PC(t1)
        li    t2, 1
        sw    t2, CONTROL(t1)
        j     stop
plus:   li    t1, CONSOLE
        li    t2, '+'
        sw    t2, 0(t1)
stop:   li    t1, LOCAL
        li    t0, -1
        sw    t0, CONTROL(t1)
";
    let scratch = Scratch::new("stopped");
    let file = scratch.file("stop.s", source);
    let (status, stdout, stderr) =
        detrytus(&["run", &file, "--threads", "--no-jit", "--harts", "3"]);
    assert_eq!(status, 124, "{stderr:?}");
    assert_eq!(stdout, "+", "hart +1 ran");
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
    let scratch = Scratch::new("input");
    let file = scratch.file("input.s", source);
    let input = scratch.file("input.in", "trits");
    let (status, _, stderr) = detrytus(&["run", &file, "--threads", "--no-jit", "--input", &input]);
    assert_eq!(status, 5, "{stderr:?}");
}

/// `--stats` under threads: the wall time, `exit N` where a pattern can
/// find it, every hart number that ran with its instructions, and how
/// many of those ran compiled, then how many blocks its JIT compiled and
/// how many of those it dropped, for the same hart numbers: all none
/// with `--no-jit`. No count of steps, which parallel mode has not.
/// harts.s ends before any of its code is hot (`detrytus_jit::HOT`), so
/// its compiled counts are 0 with the JIT too: a loop that runs long
/// enough to compile shows that the counts are the JIT's.
#[test]
fn stats_give_the_exit_and_every_harts_instructions() {
    /// Each hart number with its count.
    type Harts = Vec<(i64, i64)>;
    /// The line, then each hart's instructions, compiled instructions,
    /// blocks compiled and blocks dropped.
    type Stats = (String, Harts, Harts, Harts, Harts);
    let stats = |args: &[&str]| -> Stats {
        let (status, _, stderr) = detrytus(args);
        assert_eq!(status, 0, "{stderr:?}");
        let line = stderr.lines().find(|l| l.starts_with("detrytus: ")).expect("a stats line");
        let rest = line.strip_prefix("detrytus: ").unwrap();
        let (wall, rest) = rest.split_once(" s, ").expect("the wall time first");
        assert!(wall.parse::<f64>().is_ok(), "{line:?}");
        let (exit, rest) = rest.split_once(", instret ").expect("exit, then instret");
        assert_eq!(exit, "exit 0", "{line:?}");
        let (instret, rest) = rest.split_once(", compiled ").expect("instret, then compiled");
        let (compiled, rest) = rest.split_once(", compiles ").expect("then compiles");
        let (compiles, drops) = rest.split_once(", drops ").expect("then drops");
        let harts = |counts: &str| -> Harts {
            counts
                .split(' ')
                .map(|h| h.split_once(':').expect("HART:COUNT"))
                .map(|(h, n)| (h.parse().unwrap(), n.parse().unwrap()))
                .collect()
        };
        let (instret, compiled) = (harts(instret), harts(compiled));
        let (compiles, drops) = (harts(compiles), harts(drops));
        assert!(instret.iter().all(|&(_, n)| n > 0), "{line:?}");
        let numbers = |counts: &Harts| counts.iter().map(|&(h, _)| h).collect::<Vec<_>>();
        for counts in [&compiled, &compiles, &drops] {
            assert_eq!(numbers(counts), numbers(&instret), "{line:?}");
        }
        let pairs = instret.iter().zip(&compiled);
        assert!(pairs.clone().all(|(i, c)| c.1 <= i.1), "{line:?}");
        assert!(compiles.iter().zip(&drops).all(|(c, d)| d.1 <= c.1), "{line:?}");
        assert!(!line.contains("steps"), "{line:?}");
        (line.to_string(), instret, compiled, compiles, drops)
    };
    for jit in [false, true] {
        let mut args = vec!["run", "examples/harts.s", "--harts", "3", "--threads", "--stats"];
        if !jit {
            args.push("--no-jit");
        }
        let (line, instret, compiled, compiles, drops) = stats(&args);
        assert_eq!(instret.iter().map(|&(h, _)| h).collect::<Vec<_>>(), [-1, 0, 1], "{line:?}");
        if !jit {
            for counts in [&compiled, &compiles, &drops] {
                assert!(counts.iter().all(|&(_, n)| n == 0), "{line:?}");
            }
        }
    }
    let source = "
        .equ  POWER, -39366
        li    t0, 20000
1:      addi  t0, t0, -1
        bne   t0, zero, 1b
        li    t6, POWER
        sw    zero, 0(t6)
";
    let scratch = Scratch::new("compiled");
    let file = scratch.file("loop.s", source);
    for jit in [false, true] {
        let mut args = vec!["run", &file, "--threads", "--stats"];
        if !jit {
            args.push("--no-jit");
        }
        let (line, _, compiled, compiles, _) = stats(&args);
        assert_eq!(compiled.iter().any(|&(_, n)| n > 0), jit, "{line:?}");
        assert_eq!(compiles.iter().any(|&(_, n)| n > 0), jit, "{line:?}");
    }
}

/// A live console whose input has ended (stdin at its end here; Ctrl-D
/// on a terminal) leaves the command's thread waiting on the run, not
/// spinning on the devices' lock: a guest asleep in `wfi` for two
/// seconds costs the host next to no processor time. Under a limit of
/// one second of it (`ulimit -t`), a spin is killed with SIGXCPU.
#[cfg(unix)]
#[test]
fn a_live_console_whose_input_ended_waits_rather_than_spins() {
    let source = "
        .equ  POWER, -39366
        csrr  s0, time
        li    t0, 2000000         # two seconds of the host's clock
        add   s0, s0, t0
        csrw  mtimecmp, s0
        li    t0, 0t+0            # ie trit 1: the timer ends a wfi
        csrw  mie, t0
1:      wfi
        csrr  t0, time
        blt   t0, s0, 1b
        li    t6, POWER
        li    a0, 5
        sw    a0, 0(t6)
";
    let scratch = Scratch::new("live");
    let file = scratch.file("sleep.s", source);
    let exe = env!("CARGO_BIN_EXE_detrytus");
    let script = format!("ulimit -t 1 && exec '{exe}' run '{file}' --threads --no-jit --live");
    let mut command = Command::new("sh");
    command.args(["-c", &script]);
    let (status, _, stderr) = bounded(command, &script);
    assert_eq!(status, 5, "killed for processor time, or failed: {stderr:?}");
}

/// An unhandled trap is told as rounds mode tells it: the same message
/// on stderr and status 70. A store to page 0 faults.
#[test]
fn an_unhandled_trap_is_told_as_in_rounds_mode() {
    let scratch = Scratch::new("trap");
    let file = scratch.file("trap.s", "li t2, 300\n sw t1, 0(t2)\n");
    let rounds = detrytus(&["run", &file, "--no-jit"]);
    let threads = detrytus(&["run", &file, "--no-jit", "--threads"]);
    assert_eq!(rounds.0, 70, "{:?}", rounds.2);
    assert!(rounds.2.contains("detrytus: unhandled trap: "), "{:?}", rounds.2);
    assert_eq!((threads.0, &threads.2), (rounds.0, &rounds.2));
}

/// A leaf entry made valid on one hart reaches another hart's walks with
/// no `fence.vm` (isa.md 5.5 and 9.7), on host threads as in rounds:
/// conformance/paging/valid_seen.s, whose hart +1 faults until it sees
/// the store and powers off with the word it then reads. A walker that
/// never saw the store would run past `GIVE_UP`.
#[test]
fn a_newly_valid_entry_reaches_another_harts_walks() {
    let file = "conformance/paging/valid_seen.s";
    for jit in [true, false] {
        let mut args = vec!["run", file, "--harts", "3", "--threads"];
        if !jit {
            args.push("--no-jit");
        }
        let (status, _, stderr) = detrytus(&args);
        assert_eq!(status, 7, "{args:?}: {stderr:?}");
    }
}
