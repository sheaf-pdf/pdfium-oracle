//! pdfium.py's `run`, in Rust on pdfium-render: each case of a set asked of
//! a PDFium library, its answer one line.
//!
//!     pdfium-oracle run LIB SET...
//!
//! A set is a crate's tests/pdfium folder: cases.tsv (`name<TAB>kind<TAB>
//! files`) and cases/. A case whose kind isn't ported is left out, and
//! counted on stderr.

mod ap;
mod fmt;
mod kinds;
mod pdf;
mod pdfium;
mod saved;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

struct Case {
    name: String,
    kind: String,
    files: HashMap<String, Vec<u8>>,
}

/// A set's cases, as cases.tsv lists them.
fn read_cases(folder: &Path) -> Result<Vec<Case>> {
    let tsv = std::fs::read_to_string(folder.join("cases.tsv")).with_context(|| format!("{}", folder.display()))?;
    let mut out = Vec::new();
    for line in tsv.split_inclusive('\n') {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.strip_suffix('\n').unwrap_or(line).split('\t').collect();
        let [name, kind, files] = fields[..] else { bail!("a cases.tsv line of {} fields", fields.len()) };
        let mut read = HashMap::new();
        for file in files.split(',') {
            let bytes = std::fs::read(folder.join("cases").join(file)).with_context(|| file.to_string())?;
            read.insert(file.get(name.len() + 1..).unwrap_or("").to_string(), bytes);
        }
        out.push(Case { name: name.into(), kind: kind.into(), files: read });
    }
    Ok(out)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("num") {
        // A check of `num` against Python's `%.9g`: each line of stdin a
        // double's bits in hex, each line out its `num`.
        let mut out = std::io::BufWriter::new(std::io::stdout().lock());
        for line in std::io::stdin().lines() {
            let bits = u64::from_str_radix(line?.trim(), 16)?;
            writeln!(out, "{}", fmt::num(f64::from_bits(bits)))?;
        }
        return Ok(());
    }
    if args.len() < 4 || args[1] != "run" {
        bail!("usage: pdfium-oracle run LIB SET...");
    }
    let lib = pdfium::Lib::load(Path::new(&args[2]))?;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for folder in &args[3..] {
        let cases = read_cases(&PathBuf::from(folder))?;
        writeln!(out, "# {folder}")?;
        let mut skipped = 0;
        for case in &cases {
            if !kinds::KINDS.contains(&case.kind.as_str()) {
                skipped += 1;
                continue;
            }
            let text =
                kinds::answer(&lib, &case.kind, &case.files).with_context(|| format!("{folder}: {}", case.name))?;
            writeln!(out, "{}\t{text}", case.name)?;
        }
        if skipped > 0 {
            eprintln!("{folder}: {skipped} cases of kinds not ported, left out");
        }
    }
    Ok(())
}
