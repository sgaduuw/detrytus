//! `detrytus tryst`: compile a Tryst program (docs/tryst.md) to
//! assembly, or straight to an image; with `--test`, the image of its
//! tests; with `--crate NAME=PATH`, using the crates it names (section 27).

use crate::program::{write_file, write_image};
use crate::{BAD_INPUT, Fail, usage};
use detrytus_tryst::Options;
use std::path::{Path, PathBuf};

pub(crate) fn cmd_tryst(args: impl Iterator<Item = String>) -> Result<u8, Fail> {
    let (mut file, mut output, mut tests) = (None, None, false);
    let mut crates = Vec::new();
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" | "--output" => {
                output = Some(args.next().ok_or_else(|| usage("-o needs a file"))?)
            }
            "--test" => tests = true,
            "--crate" => crates.push(crate_option(args.next())?),
            flag if flag.starts_with('-') => {
                return Err(usage(&format!("unknown option {flag}")));
            }
            _ if file.is_some() => return Err(usage("tryst takes one file")),
            _ => file = Some(arg),
        }
    }
    let file = file.ok_or_else(|| usage("tryst needs a file"))?;
    let opts = Options { tests, section: None };
    // Warnings never change the exit status, and come out even when a
    // later check fails.
    let compiled = detrytus_tryst::compile_with(Path::new(&file), &crates, &opts).map_err(|e| {
        for w in &e.warnings {
            eprintln!("{w}");
        }
        Fail::new(e.error.to_string(), BAD_INPUT)
    })?;
    for w in &compiled.warnings {
        eprintln!("{w}");
    }
    match output {
        None => print!("{}", compiled.assembly),
        Some(out) if out.ends_with(".dti") => write_image(&compiled.assembly, &out)?,
        Some(out) => write_file(&out, compiled.assembly.as_bytes())?,
    }
    Ok(0)
}

/// `--crate NAME=PATH`: its shape only. Whether `NAME` may name a crate
/// is the compiler's to say, as it says what a program may name.
fn crate_option(value: Option<String>) -> Result<(String, PathBuf), Fail> {
    match value.as_deref().and_then(|v| v.split_once('=')) {
        Some((name, path)) if !name.is_empty() && !path.is_empty() => {
            Ok((name.to_string(), PathBuf::from(path)))
        }
        _ => Err(usage("--crate needs NAME=PATH")),
    }
}
