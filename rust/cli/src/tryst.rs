//! `detrytus tryst`: compile a Tryst program (docs/tryst.md) to
//! assembly, or straight to an image; with `--test`, the image of its
//! tests.

use crate::program::{write_file, write_image};
use crate::{BAD_INPUT, Fail, usage};
use std::path::Path;

pub(crate) fn cmd_tryst(args: impl Iterator<Item = String>) -> Result<u8, Fail> {
    let (mut file, mut output, mut tests) = (None, None, false);
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" | "--output" => {
                output = Some(args.next().ok_or_else(|| usage("-o needs a file"))?)
            }
            "--test" => tests = true,
            flag if flag.starts_with('-') => {
                return Err(usage(&format!("unknown option {flag}")));
            }
            _ if file.is_some() => return Err(usage("tryst takes one file")),
            _ => file = Some(arg),
        }
    }
    let file = file.ok_or_else(|| usage("tryst needs a file"))?;
    let compile = if tests { detrytus_tryst::compile_tests } else { detrytus_tryst::compile };
    // Warnings never change the exit status, and come out even when a
    // later check fails.
    let compiled = compile(Path::new(&file)).map_err(|e| {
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
