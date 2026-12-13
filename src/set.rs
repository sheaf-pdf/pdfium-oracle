//! A set: a folder of cases (cases.tsv and cases/), the answers recorded
//! for them at a build (chromium-N.txt), and the answers a build is known
//! to give otherwise (chromium-N.differs). pdfium.py's `read_cases`,
//! `read_answers`, `recorded_file`, `words_agree`, and its `run`, `check`
//! and `record`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::kinds::{self, Files};
use crate::pdfium::Lib;

/// A set as a command takes it: its folder, and its name as the output
/// writes it (the path the config or the command line gave).
pub struct Set {
    pub folder: PathBuf,
    pub name: String,
}

pub struct Case {
    pub name: String,
    pub kind: String,
    pub files: Files,
}

/// A set's cases, as cases.tsv lists them.
pub fn read_cases(folder: &Path) -> Result<Vec<Case>> {
    let path = folder.join("cases.tsv");
    let tsv = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let tsv = String::from_utf8(tsv).with_context(|| format!("{} isn't UTF-8", path.display()))?;
    let mut out = Vec::new();
    for line in tsv.split_inclusive('\n') {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.strip_suffix('\n').unwrap_or(line).split('\t').collect();
        let [name, kind, files] = fields[..] else {
            bail!("{}: a line of {} fields, not three: {line:?}", path.display(), fields.len())
        };
        let mut read = BTreeMap::new();
        for file in files.split(',') {
            if file.is_empty() || file == "." || file == ".." || file.contains(['/', '\\', '\0']) {
                bail!("{}: {name}'s file {file:?} isn't a plain name in cases/", path.display());
            }
            let at = folder.join("cases").join(file);
            let bytes = std::fs::read(&at).with_context(|| format!("reading {}", at.display()))?;
            // pdfium.py's `file[len(name) + 1:]`, by characters.
            let ext: String = file.chars().skip(name.chars().count() + 1).collect();
            read.insert(ext, bytes);
        }
        out.push(Case { name: name.into(), kind: kind.into(), files: read });
    }
    Ok(out)
}

/// A file of answers, `name<TAB>answer` a line: nothing where it isn't.
pub fn read_answers(path: &Path) -> Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    if !path.exists() {
        return Ok(out);
    }
    let text = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let text = String::from_utf8(text).with_context(|| format!("{} isn't UTF-8", path.display()))?;
    for line in text.split_inclusive('\n') {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let line = line.strip_suffix('\n').unwrap_or(line);
        let Some((name, answer)) = line.split_once('\t') else {
            bail!("{}: a line with no tab: {line:?}", path.display())
        };
        out.insert(name.to_string(), answer.to_string());
    }
    Ok(out)
}

/// The one chromium-N.txt in a set.
pub fn recorded_file(set: &Set) -> Result<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&set.folder).with_context(|| format!("reading {}", set.folder.display()))? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with("chromium-") && name.ends_with(".txt") {
            found.push(name);
        }
    }
    if found.len() != 1 {
        bail!("{}: {} recorded answer files, not one", set.name, found.len());
    }
    Ok(set.folder.join(&found[0]))
}

/// The build a set's answers are recorded at, chromium-N.txt's N.
pub fn recorded_build(set: &Set) -> Result<String> {
    let file = recorded_file(set)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    Ok(name["chromium-".len()..name.len() - ".txt".len()].to_string())
}

/// Python's `struct.unpack("<f", struct.pack("<f", float(v)))[0]`: None
/// where `float` refuses the word or the f32 can't hold it.
fn as_f32(word: &str) -> Option<f32> {
    let v = crate::fmt::py_float(word)?;
    crate::fmt::f32(v).ok().map(|v| v as f32)
}

/// Two answers alike, word by word, numbers as f32s.
pub fn words_agree(a: &str, b: &str) -> bool {
    let (a, b): (Vec<&str>, Vec<&str>) = (py_split(a), py_split(b));
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(&b).all(|(x, y)| {
        x == y
            || match (as_f32(x), as_f32(y)) {
                (Some(fx), Some(fy)) => fx == fy || (fx.is_nan() && fy.is_nan()),
                _ => false,
            }
    })
}

/// Python's `str.split()`: on runs of Unicode whitespace.
fn py_split(s: &str) -> Vec<&str> {
    s.split(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)).filter(|w| !w.is_empty()).collect()
}

/// Each case's answer, in the set's order; a case `only` leaves out isn't
/// asked.
pub fn answers(lib: &Lib, set: &Set, only: &dyn Fn(&str) -> bool) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for case in read_cases(&set.folder)? {
        if !only(&case.name) {
            continue;
        }
        let answer =
            kinds::answer(lib, &case.kind, &case.files).with_context(|| format!("{}: {}", set.name, case.name))?;
        out.push((case.name, answer));
    }
    Ok(out)
}

/// `run`: each case's answer, after a line naming the set.
pub fn run(lib: &Lib, set: &Set, only: &dyn Fn(&str) -> bool, out: &mut dyn Write) -> Result<()> {
    let answers = answers(lib, set, only)?;
    writeln!(out, "# {}", set.name)?;
    for (name, text) in answers {
        writeln!(out, "{name}\t{text}")?;
    }
    Ok(())
}

/// `check`: each answer against the one recorded, as words that agree;
/// what's otherwise, listed. With `build`, the answers are that build's:
/// the set's record must be at it, and a case its .differs lists may give
/// the answer listed there. How many failed, and how many agreed but not
/// byte for byte.
pub fn check(
    lib: &Lib,
    set: &Set,
    build: Option<&str>,
    only: &dyn Fn(&str) -> bool,
    filtered: bool,
    out: &mut dyn Write,
) -> Result<(usize, usize)> {
    let answers = answers(lib, set, only)?;
    let mut failed = 0;
    let recorded_path = recorded_file(set)?;
    if let Some(build) = build
        && !recorded_path.to_string_lossy().ends_with(&format!("chromium-{build}.txt"))
    {
        writeln!(out, "{}: answers recorded at another build than chromium/{build}", set.name)?;
        failed += 1;
    }
    let recorded = read_answers(&recorded_path)?;
    // A case whose answer a build gives otherwise, kept at its recorded
    // answer, as PDFium's to fix.
    let known = match build {
        Some(build) => read_answers(&set.folder.join(format!("chromium-{build}.differs")))?,
        None => HashMap::new(),
    };
    let mut moved = 0;
    let mut inexact = 0;
    for (name, text) in &answers {
        match recorded.get(name) {
            None => {
                writeln!(out, "{}: {name} has no recorded answer", set.name)?;
                moved += 1;
            }
            Some(_) if known.get(name).is_some_and(|k| words_agree(k, text)) => {
                let build = build.unwrap_or_default();
                writeln!(out, "{}: {name} answered as chromium-{build}.differs lists", set.name)?;
            }
            Some(was) if !words_agree(was, text) => {
                writeln!(out, "{}: {name}\n  recorded: {was}\n  now:      {text}", set.name)?;
                moved += 1;
            }
            Some(was) if was != text => {
                writeln!(out, "{}: {name} agrees with its record word by word, not byte for byte", set.name)?;
                writeln!(out, "  recorded: {was}\n  now:      {text}")?;
                inexact += 1;
            }
            Some(_) => {}
        }
    }
    if !filtered {
        let asked: BTreeSet<&str> = answers.iter().map(|(n, _)| n.as_str()).collect();
        let mut gone: Vec<&String> = recorded.keys().filter(|n| !asked.contains(n.as_str())).collect();
        gone.sort();
        for name in gone {
            writeln!(out, "{}: {name} is recorded but no case", set.name)?;
            moved += 1;
        }
    }
    writeln!(out, "{}: {} cases, {moved} answered otherwise than recorded", set.name, answers.len())?;
    if inexact > 0 {
        writeln!(out, "{}: {inexact} answers agree with the record word by word but not byte for byte", set.name)?;
    }
    failed += moved;
    Ok((failed, inexact))
}

/// `record`: the set's answers written as chromium-`build`.txt, in place of
/// any chromium-N.txt; a case chromium-`build`.differs lists keeps the
/// answer recorded before, as PDFium's regression at the build.
pub fn record(lib: &Lib, set: &Set, build: &str, out: &mut dyn Write) -> Result<()> {
    let answers = answers(lib, set, &|_| true)?;
    let known = read_answers(&set.folder.join(format!("chromium-{build}.differs")))?;
    let before = if known.is_empty() { HashMap::new() } else { read_answers(&recorded_file(set)?)? };
    let mut missing: Vec<&String> = known.keys().filter(|n| !before.contains_key(*n)).collect();
    missing.sort();
    if let Some(name) = missing.first() {
        bail!("{}: {name} is in chromium-{build}.differs with no answer recorded before", set.name);
    }
    let answers: Vec<(String, String)> = answers
        .into_iter()
        .map(|(name, text)| {
            let text = if known.contains_key(&name) { before[&name].clone() } else { text };
            (name, text)
        })
        .collect();
    let path = set.folder.join(format!("chromium-{build}.txt"));
    let mut text = header(&path, build)?;
    for (name, answer) in &answers {
        text += &format!("{name}\t{answer}\n");
    }
    // A new file renamed into place, which replaces a link rather than
    // writing through it.
    let fresh = set.folder.join(format!(".chromium-{build}.txt.{}.tmp", std::process::id()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&fresh)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .with_context(|| format!("writing {}", fresh.display()))?;
    for entry in std::fs::read_dir(&set.folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("chromium-") && name.ends_with(".txt") && entry.path() != path {
            std::fs::remove_file(entry.path())?;
        }
    }
    std::fs::rename(&fresh, &path).with_context(|| format!("writing {}", path.display()))?;
    writeln!(
        out,
        "{}: {} answers recorded, {} kept as chromium-{build}.differs lists",
        set.name,
        answers.len(),
        known.len()
    )?;
    Ok(())
}

/// The header line a record at `build` is written with: the one the
/// file at `path` has where it is a record at that build already (so that
/// recording again changes nothing, whichever tool wrote it), else this
/// tool's.
fn header(path: &Path, build: &str) -> Result<String> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        let text = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let first = text.split_inclusive(|&b| b == b'\n').next().unwrap_or_default();
        if first.starts_with(b"# ")
            && first.ends_with(b"\n")
            && let Ok(first) = std::str::from_utf8(first)
        {
            return Ok(first.to_string());
        }
    }
    Ok(format!("# PDFium's answer for each case, as chromium/{build} gives it (pdfium-oracle record)\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_keeps_its_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chromium-1.txt");
        let ours = "# PDFium's answer for each case, as chromium/1 gives it (pdfium-oracle record)\n";
        assert_eq!(header(&path, "1").unwrap(), ours);
        let old = "# PDFium's answer for each case, as chromium/1 gives it (oracle/pdfium.py record)\n";
        std::fs::write(&path, format!("{old}a\tb\n")).unwrap();
        assert_eq!(header(&path, "1").unwrap(), old);
        std::fs::write(&path, "a\tb\n").unwrap();
        assert_eq!(header(&path, "1").unwrap(), ours);
    }

    #[test]
    fn words_agree_as_f32s() {
        assert!(words_agree("a 1 2", "a  1.0 2.00000001"));
        assert!(!words_agree("a 1 2", "a 1 3"));
        assert!(!words_agree("a 1", "a 1 2"));
        assert!(words_agree("nan x", "NaN x"));
        assert!(!words_agree("1e39", "1e39x"));
        // Past f32's range: Python's struct.pack raises, so they disagree.
        assert!(!words_agree("1e39", "1.0e39"));
        assert!(words_agree("inf", "Infinity"));
    }
}
