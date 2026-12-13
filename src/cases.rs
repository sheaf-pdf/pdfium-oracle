//! A set's generator run into a folder of its own, and what it writes
//! held to the set's cases/ and cases.tsv, or written in their place:
//! pdfium.py's `write_cases` and `cases`.

use std::collections::{BTreeSet, HashSet};
use std::fs::OpenOptions;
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
    // The allowlisted environment alone (env.rs): no token reaches it.
    command.env_clear().envs(crate::env::clean());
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

/// The regular files directly in `dir`: anything else there (a link, a
/// folder, a device) refused, naming `what`.
fn regular_files(dir: &Path, what: &str) -> Result<BTreeSet<std::ffi::OsString>> {
    let mut out = BTreeSet::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            bail!("{what}: {} isn't a regular file: nothing was written", entry.path().display());
        }
        out.insert(entry.file_name());
    }
    Ok(out)
}

/// The generator's cases written into the set, cases/ and cases.tsv, in
/// place of any there. A cases/ or cases.tsv that is a link, or a cases/
/// holding anything but regular files, is refused before anything is
/// written; only the regular files directly in cases/ are removed.
pub fn write(loaded: &Loaded, set: &Set, generator: &Generator, out: &mut dyn Write) -> Result<()> {
    let cases = set.folder.join("cases");
    let tsv = set.folder.join("cases.tsv");
    let refuse = |path: &Path, dir: bool| -> Result<()> {
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
            Ok(m) if m.is_symlink() => {
                bail!("{}: {} is a link: nothing was written", set.name, path.display())
            }
            Ok(m) if m.is_dir() != dir => bail!(
                "{}: {} isn't a {}: nothing was written",
                set.name,
                path.display(),
                if dir { "folder" } else { "file" }
            ),
            Ok(_) => Ok(()),
        }
    };
    refuse(&cases, true)?;
    refuse(&tsv, false)?;
    let old = if cases.exists() { regular_files(&cases, &set.name)? } else { BTreeSet::new() };
    let tmp = tempfile::tempdir()?;
    generate(loaded, set, generator, tmp.path())?;
    let made = tmp.path().join("cases");
    let new = if made.is_dir() {
        regular_files(&made, &format!("{}: what the generator wrote", set.name))?
    } else {
        BTreeSet::new()
    };
    std::fs::create_dir_all(&cases)?;
    for file in old {
        std::fs::remove_file(cases.join(file))?;
    }
    for file in new {
        let at = cases.join(&file);
        let mut to = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&at)
            .with_context(|| format!("writing {}", at.display()))?;
        to.write_all(&std::fs::read(made.join(&file))?).with_context(|| format!("writing {}", at.display()))?;
    }
    // cases.tsv by a new file renamed over it, which replaces a link rather
    // than following it.
    let fresh = set.folder.join(format!(".cases.tsv.{}.tmp", std::process::id()));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&fresh)
        .and_then(|mut f| f.write_all(&std::fs::read(tmp.path().join("cases.tsv"))?))
        .with_context(|| format!("writing {}", fresh.display()))?;
    std::fs::rename(&fresh, &tsv).with_context(|| format!("writing {}", tsv.display()))?;
    writeln!(out, "{}: {} cases written", set.name, read_cases(&set.folder)?.len())?;
    Ok(())
}
