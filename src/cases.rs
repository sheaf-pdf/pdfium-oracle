//! A set's generator run into a folder of its own, and what it writes
//! held to the set's cases/ and cases.tsv, or written in their place:
//! pdfium.py's `write_cases` and `cases`.

use std::collections::{BTreeSet, HashSet};
use std::io::Write;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::config::{Generator, How, Loaded};
use crate::set::{Set, read_cases};

/// The shim that runs a `python` set's cases.py and writes its cases.
pub const SHIM: &str = include_str!("../shim/write_cases.py");

/// The set's generator, run from the config's root (a command, from the
/// set's), writing the set into `out`; then its names held unique.
pub fn generate(loaded: &Loaded, set: &Set, generator: &Generator, out: &Path) -> Result<()> {
    let folder = std::path::absolute(&set.folder)?;
    let out = std::path::absolute(out)?;
    let (mut command, what) = match generator.how()? {
        How::Shim => {
            let mut c = Command::new("python3");
            c.args(["-I", "-B", "-c", SHIM]).arg(&folder).arg(&out).current_dir(&loaded.root);
            (c, "cases.py".to_string())
        }
        How::Command(argv) => {
            let mut c = Command::new(&argv[0]);
            c.args(&argv[1..]).arg(&out).current_dir(&folder);
            (c, argv.join(" "))
        }
        How::Kept => bail!("{}: kept as it is, with no generator", set.name),
    };
    let status = command.status().with_context(|| format!("{}: running {what}", set.name))?;
    if !status.success() {
        bail!("{}: {what} failed: {status}", set.name);
    }
    if !out.join("cases.tsv").is_file() {
        bail!("{}: {what} wrote no cases.tsv", set.name);
    }
    let tsv = std::fs::read_to_string(out.join("cases.tsv"))?;
    let names: Vec<&str> = tsv
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| l.split('\t').next().unwrap_or(""))
        .collect();
    if names.iter().collect::<HashSet<_>>().len() != names.len() {
        bail!("{}: a case's name written twice", set.name);
    }
    // A file system that ignores case (macOS's, Windows') would keep one
    // file for both.
    if names.iter().map(|n| n.to_lowercase()).collect::<HashSet<_>>().len() != names.len() {
        bail!("{}: two cases' names alike but for case", set.name);
    }
    Ok(())
}

fn listing(dir: &Path) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    if dir.is_dir() {
        for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
            out.insert(entry?.file_name().to_string_lossy().into_owned());
        }
    }
    Ok(out)
}

/// What the generator writes held to the set: each file that differs, or
/// is on one side alone, listed. How many.
pub fn compare(loaded: &Loaded, set: &Set, generator: &Generator, out: &mut dyn Write) -> Result<usize> {
    if let How::Kept = generator.how()? {
        writeln!(out, "{}: {} cases, kept as they are", set.name, read_cases(&set.folder)?.len())?;
        return Ok(0);
    }
    let tmp = tempfile::tempdir()?;
    generate(loaded, set, generator, tmp.path())?;
    let made_dir = tmp.path().join("cases");
    let kept_dir = set.folder.join("cases");
    let (made, kept) = (listing(&made_dir)?, listing(&kept_dir)?);
    let mut wrong = 0;
    for file in made.union(&kept) {
        let (a, b) = (made_dir.join(file), kept_dir.join(file));
        if !(made.contains(file) && kept.contains(file)) || std::fs::read(&a)? != std::fs::read(&b)? {
            writeln!(out, "{}: cases/{file} isn't what cases.py writes", set.name)?;
            wrong += 1;
        }
    }
    let kept_tsv = std::fs::read(set.folder.join("cases.tsv")).unwrap_or_default();
    if std::fs::read(tmp.path().join("cases.tsv"))? != kept_tsv {
        writeln!(out, "{}: cases.tsv isn't what cases.py writes", set.name)?;
        wrong += 1;
    }
    if wrong > 0 {
        writeln!(out, "{}: {wrong} files not as cases.py writes them", set.name)?;
    } else {
        writeln!(out, "{}: {} cases, as cases.py writes them", set.name, read_cases(&set.folder)?.len())?;
    }
    Ok(wrong)
}

/// The generator's cases written into the set, cases/ and cases.tsv, in
/// place of any there.
pub fn write(loaded: &Loaded, set: &Set, generator: &Generator, out: &mut dyn Write) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    generate(loaded, set, generator, tmp.path())?;
    let cases = set.folder.join("cases");
    std::fs::create_dir_all(&cases)?;
    for file in listing(&cases)? {
        std::fs::remove_file(cases.join(file))?;
    }
    for file in listing(&tmp.path().join("cases"))? {
        std::fs::copy(tmp.path().join("cases").join(&file), cases.join(&file))?;
    }
    std::fs::copy(tmp.path().join("cases.tsv"), set.folder.join("cases.tsv"))?;
    writeln!(out, "{}: {} cases written", set.name, read_cases(&set.folder)?.len())?;
    Ok(())
}
