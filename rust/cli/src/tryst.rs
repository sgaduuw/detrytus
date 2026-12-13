//! `detrytus tryst`: compile a Tryst program (docs/tryst.md) to
//! assembly, or straight to an image; with `--test`, the image of its
//! tests.

use crate::{BAD_INPUT, Fail, NO_INPUT, usage};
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
    let compiled = compile(Path::new(&file)).map_err(|e| Fail::new(e.to_string(), BAD_INPUT))?;
    // Warnings never change the exit status.
    for w in &compiled.warnings {
        eprintln!("{w}");
    }
    let write = |path: &str, bytes: &[u8]| {
        std::fs::write(path, bytes)
            .map_err(|e| Fail::new(format!("{path}: {}", crate::program::strerror(&e)), NO_INPUT))
    };
    match output {
        None => print!("{}", compiled.assembly),
        Some(out) if out.ends_with(".dti") => {
            // Assembled as if it were the .s beside the image, so its
            // messages read the same.
            let shown = format!("{}.s", out.trim_end_matches(".dti"));
            let image = detrytus_asm::assemble(&compiled.assembly, Some(&shown))
                .map_err(|e| Fail::new(e.to_string(), BAD_INPUT))?;
            write(&out, &image.to_bytes())?;
        }
        Some(out) => write(&out, compiled.assembly.as_bytes())?,
    }
    Ok(0)
}
