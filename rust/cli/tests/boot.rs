//! Booting from a disk: `run --disk FILE` with no program loads the boot
//! ROM, which reads the image block 0's boot record names and starts it
//! (docs/platform.md, Booting from a disk).

use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use detrytus_asm::assemble;

const PAGE: i64 = 19683;
const HALF: i64 = PAGE / 2;
const MAGIC: i64 = 20261128;

/// Two pages from page 2: code in the first jumps to code in the second,
/// which prints and powers off with 7 + a0 + BLOCK + (COUNT - 1) + LIST,
/// so a status of 7 also says the ROM started it with a0 = 0 and put the
/// block device's registers back as reset left them.
const PROGRAM: &str = "
        .equ  PAGE, 19683
        .section one, 2 * PAGE - 9840, 2 * PAGE - 9840
start:  mv    s0, a0
        li    t1, -275562
        lw    t2, -6(t1)
        add   s0, s0, t2
        lw    t2, -3(t1)
        addi  t2, t2, -1
        add   s0, s0, t2
        lw    t2, 0(t1)
        add   s0, s0, t2
        li    t0, far
        jalr  zero, 0(t0)
        .section two, 3 * PAGE - 9840, 3 * PAGE - 9840
far:    la    t0, message
        li    t1, -19683
1:      lt    t2, 0(t0)
        beqz  t2, 2f
        sw    t2, 0(t1)
        addi  t0, t0, 1
        j     1b
2:      li    t1, -39366
        addi  a0, s0, 7
        sw    a0, 0(t1)
message: .string \"booted from the disk\\n\"
";

/// A disk of `blocks` blocks, as trytes, block by block.
struct Disk(Vec<Vec<i64>>);

impl Disk {
    fn new(blocks: usize) -> Disk {
        Disk(vec![vec![0; PAGE as usize]; blocks])
    }

    fn set_word(&mut self, block: usize, offset: i64, mut value: i64) {
        let i = (offset + HALF) as usize;
        for k in 0..3 {
            let low = (value + HALF).rem_euclid(PAGE) - HALF;
            self.0[block][i - 1 + k] = low;
            value = (value - low) / PAGE;
        }
    }

    /// The boot record: words 3 to 7 of block 0.
    fn record(&mut self, magic: i64, first: i64, count: i64, page: i64, entry: i64) {
        for (w, v) in [magic, first, count, page, entry].into_iter().enumerate() {
            self.set_word(0, -9840 + 3 * (3 + w as i64), v);
        }
    }

    /// PROGRAM's pages 2 and 3 in blocks 1 and 2, and a record for them.
    fn bootable() -> Disk {
        let image = assemble(PROGRAM, None).unwrap();
        let mut disk = Disk::new(3);
        for (addr, tryte) in image.trytes {
            let page = (addr + HALF).div_euclid(PAGE);
            disk.0[(page - 1) as usize][(addr - page * PAGE + HALF) as usize] = tryte;
        }
        disk.record(MAGIC, 1, 2, 2, 2 * PAGE - 9840);
        disk
    }

    fn write(&self, name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("detrytus-boot-{}-{name}", std::process::id()));
        let bytes: Vec<u8> =
            self.0.iter().flatten().flat_map(|&t| (t as i16).to_le_bytes()).collect();
        fs::write(&path, bytes).unwrap();
        path
    }
}

/// `detrytus run --disk` on this disk, with more arguments: the exit
/// status, stdout and stderr.
fn boot(disk: &Disk, name: &str, more: &[&str]) -> (i32, String, String) {
    let path = disk.write(name);
    let out = Command::new(env!("CARGO_BIN_EXE_detrytus"))
        .arg("run")
        .args(more)
        .arg("--disk")
        .arg(&path)
        .output()
        .unwrap();
    fs::remove_file(&path).unwrap();
    let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (out.status.code().unwrap(), text(out.stdout), text(out.stderr))
}

#[test]
fn boots_the_image_the_record_names() {
    let (status, out, err) = boot(&Disk::bootable(), "ok", &[]);
    assert_eq!((status, out.as_str(), err.as_str()), (7, "booted from the disk\n", ""));
}

#[test]
fn boots_in_the_debugger_too() {
    let path = Disk::bootable().write("debug");
    let commands = path.with_extension("commands");
    fs::write(&commands, "continue\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_detrytus"))
        .args(["debug", "--batch", "-x"])
        .arg(&commands)
        .arg("--disk")
        .arg(&path)
        .output()
        .unwrap();
    fs::remove_file(&path).unwrap();
    fs::remove_file(&commands).unwrap();
    let out = String::from_utf8(out.stdout).unwrap();
    assert!(out.contains("booted from the disk\n"), "{out}");
    assert!(out.contains("exit code 7"), "{out}");
}

#[test]
fn a_disk_without_a_record_is_not_bootable() {
    let (status, out, _) = boot(&Disk::new(2), "blank", &[]);
    assert_eq!((status, out.as_str()), (1, "boot: no boot record in block 0\n"));
}

#[test]
fn a_record_of_no_blocks_is_refused() {
    let mut disk = Disk::bootable();
    disk.record(MAGIC, 1, 0, 2, 2 * PAGE - 9840);
    let (status, out, _) = boot(&disk, "empty", &[]);
    assert_eq!((status, out.as_str()), (1, "boot: the boot record is not valid\n"));
}

#[test]
fn a_record_aimed_at_the_boot_page_is_refused() {
    let mut disk = Disk::bootable();
    disk.record(MAGIC, 1, 2, 0, 2 * PAGE - 9840);
    let (status, out, _) = boot(&disk, "page0", &[]);
    assert_eq!((status, out.as_str()), (1, "boot: the boot record is not valid\n"));
}

#[test]
fn an_image_larger_than_ram_is_refused() {
    let (status, out, _) = boot(&Disk::bootable(), "small", &["--ram-pages", "2"]);
    assert_eq!((status, out.as_str()), (1, "boot: the image does not fit in RAM\n"));
}

#[test]
fn blocks_past_the_disk_fail_the_read() {
    let mut disk = Disk::bootable();
    disk.record(MAGIC, 2, 2, 2, 2 * PAGE - 9840);
    let (status, out, _) = boot(&disk, "short", &[]);
    assert_eq!((status, out.as_str()), (1, "boot: reading the disk failed\n"));
}

#[test]
fn no_program_and_no_disk_is_a_usage_error() {
    let out = Command::new(env!("CARGO_BIN_EXE_detrytus")).arg("run").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr).unwrap().contains("a disk to boot from"));
}

/// The banner and the first prompt.
const HELLO: &str = ">> Detrytus BOOT 1.0\nboot> ";

/// Powers off with the first thing console in reads.
const READER: &str = "
        .equ  PAGE, 19683
        .section one, 2 * PAGE - 9840, 2 * PAGE - 9840
        li    t0, -19680
        lw    a0, 0(t0)
        li    t0, -39366
        sw    a0, 0(t0)
";

/// READER in block 1, and a record for it.
fn reader() -> Disk {
    let mut disk = Disk::new(2);
    for (addr, tryte) in assemble(READER, None).unwrap().trytes {
        disk.0[1][(addr - 2 * PAGE + HALF) as usize] = tryte;
    }
    disk.record(MAGIC, 1, 1, 2, 2 * PAGE - 9840);
    disk
}

/// Boot `disk` with someone at the console, who types each of `lines` once
/// the prompt has been shown again: a live console, from a pipe, that has a
/// size as a terminal has. Its exit status and stdout.
fn attended(disk: &Disk, name: &str, more: &[&str], lines: &[&str]) -> (i32, String) {
    let path = disk.write(name);
    let mut child = Command::new(env!("CARGO_BIN_EXE_detrytus"))
        .args(["run", "--live", "--console-size", "24x80"])
        .args(more)
        .arg("--disk")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut out = String::new();
    let mut read = |out: &mut String| {
        let mut buf = [0; 256];
        let n = stdout.read(&mut buf).unwrap();
        out.push_str(std::str::from_utf8(&buf[..n]).unwrap());
        n
    };
    for (i, line) in lines.iter().enumerate() {
        while out.matches("boot> ").count() <= i {
            assert_ne!(read(&mut out), 0, "ended before prompt {i}: {out}");
        }
        stdin.write_all(line.as_bytes()).unwrap();
    }
    while read(&mut out) != 0 {}
    drop(stdin);
    let status = child.wait().unwrap().code().unwrap();
    fs::remove_file(&path).unwrap();
    (status, out)
}

#[test]
fn someone_at_the_console_is_asked_and_enter_boots() {
    for (name, line, echo) in [("enter", "\n", ""), ("boot", "boot  \r", "boot  ")] {
        let (status, out) = attended(&Disk::bootable(), name, &[], &[line]);
        let want = format!("{HELLO}{echo}\nbooting disk0: 2 blocks at 1\nbooted from the disk\n");
        assert_eq!((status, out), (7, want));
    }
}

#[test]
fn the_prompt_works_in_parallel_mode() {
    let (status, out) = attended(&Disk::bootable(), "threads", &["--threads"], &["boot\n"]);
    assert_eq!(status, 7);
    assert!(out.ends_with("booted from the disk\n"), "{out}");
}

#[test]
fn machine_says_what_there_is() {
    let more = ["--harts", "3", "--ram-pages", "243", "--net", "loop"];
    let (status, out) = attended(&Disk::bootable(), "machine", &more, &["machine\n", "halt\n"]);
    let want = format!(
        "{HELLO}machine\nmemory: 243 pages\nharts: 3\ndisk0: 3 blocks\nnet0: link up\nboot> halt\n"
    );
    assert_eq!((status, out), (0, want));
}

#[test]
fn a_line_can_be_corrected_and_an_unknown_one_asks_again() {
    // Backspace with nothing typed, both backspaces, Ctrl-U, and a key that
    // is not ASCII, which types nothing.
    let lines = ["\x7fboo\n", "hx\x08alz\x7ft\u{e9}s\x15halt\n"];
    let (status, out) = attended(&Disk::bootable(), "edit", &[], &lines);
    let rub = "\x08 \x08";
    let want = format!(
        "{HELLO}boo\nunknown command; help lists them\nboot> hx{rub}alz{rub}ts{}halt\n",
        rub.repeat(5)
    );
    assert_eq!((status, out), (0, want));
}

#[test]
fn a_line_too_long_keeps_its_first_72_characters() {
    let line = format!("{}\n", "x".repeat(100));
    let (_, out) = attended(&Disk::bootable(), "long", &[], &[&line, "halt\n"]);
    let want = format!("{HELLO}{}\nunknown command", "x".repeat(72));
    assert!(out.starts_with(&want), "{out}");
}

#[test]
fn a_boot_that_fails_asks_again() {
    let (status, out) = attended(&Disk::new(2), "again", &[], &["\n", "halt\n"]);
    let want = format!("{HELLO}\nboot: no boot record in block 0\nboot> halt\n");
    assert_eq!((status, out), (0, want));
}

#[test]
fn a_console_that_closes_at_the_prompt_boots_or_powers_off() {
    // Closed by hand, not by `attended`, which holds it open.
    for (disk, name, status, end) in [
        (Disk::bootable(), "closed", 7, "booted from the disk\n"),
        (Disk::new(2), "closed-blank", 1, "boot: no boot record in block 0\n"),
    ] {
        let path = disk.write(name);
        let mut child = Command::new(env!("CARGO_BIN_EXE_detrytus"))
            .args(["run", "--live", "--console-size", "24x80", "--disk"])
            .arg(&path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut seen = vec![0; HELLO.len()];
        child.stdout.as_mut().unwrap().read_exact(&mut seen).unwrap();
        assert_eq!(seen, HELLO.as_bytes());
        drop(child.stdin.take());
        let out = child.wait_with_output().unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(out.status.code(), Some(status));
        assert!(String::from_utf8(out.stdout).unwrap().ends_with(end));
    }
}

#[test]
fn input_is_the_images_and_never_the_prompts() {
    let input = std::env::temp_dir().join(format!("detrytus-boot-{}-typed", std::process::id()));
    fs::write(&input, "A").unwrap();
    let more = ["--console-size", "24x80", "--input", input.to_str().unwrap()];
    let (status, out, _) = boot(&reader(), "input", &more);
    fs::remove_file(&input).unwrap();
    assert_eq!((status, out.as_str()), (65, ""));
}

#[test]
fn a_run_nobody_can_type_into_is_not_asked() {
    // `boot`'s stdin is a pipe that has ended or this test's own: no size,
    // or a size and a closed console.
    let booted = (7, "booted from the disk\n".to_string());
    let (status, out, _) = boot(&Disk::bootable(), "sized", &["--console-size", "24x80"]);
    assert_eq!((status, out), booted);
    // A live pipe with no size, held open, as a container's console is.
    let path = Disk::bootable().write("piped");
    let mut child = Command::new(env!("CARGO_BIN_EXE_detrytus"))
        .args(["run", "--live", "--disk"])
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let held = child.stdin.take();
    let out = child.wait_with_output().unwrap();
    drop(held);
    fs::remove_file(&path).unwrap();
    assert_eq!((out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap()), booted);
}
