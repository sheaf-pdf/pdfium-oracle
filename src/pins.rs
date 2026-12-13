//! The pin check: every `as of chromium/N` in the files a config names
//! held to the locked build, the files each `named` group matches naming
//! it at least once, and each set's answers recorded at it. pdfium.py's
//! `pin_named` and `extra_crate_pins`, as a config says which files.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use glob::{MatchOptions, Pattern};
use regex::Regex;

use crate::config::Loaded;
use crate::set::{Set, recorded_build};

/// Folders a walk never enters, whatever the config says: builds' output
/// and git's store.
const NEVER: &[&str] = &["target", ".git"];

/// How a glob matches a path from the root: `*` within a component, `**`
/// across them, a leading dot like any other character.
const MATCHING: MatchOptions =
    MatchOptions { case_sensitive: true, require_literal_separator: true, require_literal_leading_dot: false };

/// The files a glob matches from the config's root, sorted. A glob with no
/// wildcard names its file; one with a wildcard is matched by walking from
/// its literal folders, never into a folder named `target` or `.git`, nor
/// one `exclude` matches, nor through a link. A file `exclude` matches is
/// left out.
fn matched(root: &Path, pattern: &str, exclude: &[Pattern]) -> Result<Vec<PathBuf>> {
    let excluded = |rel: &Path| exclude.iter().any(|e| e.matches_path_with(rel, MATCHING));
    let wild = |c: &str| c.contains(['*', '?', '[']);
    let parts: Vec<&str> = pattern.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    let literal = parts.iter().take_while(|c| !wild(c)).count();
    let mut out = Vec::new();
    if literal == parts.len() {
        let rel: PathBuf = parts.iter().collect();
        if std::fs::symlink_metadata(root.join(&rel)).is_ok_and(|m| m.is_file()) && !excluded(&rel) {
            out.push(root.join(rel));
        }
        return Ok(out);
    }
    let glob = Pattern::new(&parts.join("/")).with_context(|| format!("the glob {pattern}"))?;
    let start: PathBuf = parts[..literal].iter().collect();
    if !std::fs::symlink_metadata(root.join(&start)).is_ok_and(|m| m.is_dir()) {
        return Ok(out);
    }
    let mut folders = vec![start];
    while let Some(folder) = folders.pop() {
        let at = root.join(&folder);
        for entry in std::fs::read_dir(&at).with_context(|| format!("reading {}", at.display()))? {
            let entry = entry?;
            let rel = folder.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                let name = entry.file_name();
                if !NEVER.iter().any(|n| name == *n) && !excluded(&rel) {
                    folders.push(rel);
                }
            } else if kind.is_file() && glob.matches_path_with(&rel, MATCHING) && !excluded(&rel) {
                out.push(root.join(rel));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// A path as the report writes it: from the config's root.
fn shown(loaded: &Loaded, path: &Path) -> String {
    path.strip_prefix(&loaded.root).unwrap_or(path).display().to_string()
}

/// Each build a file says it reads as of: comments' markers taken out, so
/// that a claim across two lines reads as one.
fn claims(text: &str) -> Vec<String> {
    let joined = Regex::new(r"\s*\n\s*(//[/!]?)?\s*").expect("a regex");
    let claim = Regex::new(r"\bas of chromium/(\d+)").expect("a regex");
    let words = joined.replace_all(text, " ");
    claim.captures_iter(&words).map(|c| c[1].to_string()).collect()
}

/// What's wrong, each a line, nothing where every pin agrees with `build`;
/// and how many files were read.
pub fn check(loaded: &Loaded, sets: &[Set], build: &str) -> Result<(Vec<String>, usize)> {
    let config = loaded.config()?;
    let exclude = config
        .pins
        .exclude
        .iter()
        .map(|e| Pattern::new(e.trim_end_matches('/')).with_context(|| format!("the glob {e}")))
        .collect::<Result<Vec<_>>>()?;
    let matched = |_: &Loaded, pattern: &str| matched(&loaded.root, pattern, &exclude);
    let mut wrong = Vec::new();
    for set in sets {
        let at = recorded_build(set)?;
        if at != build {
            wrong.push(format!("{}: answers recorded at chromium/{at}, where the pin is chromium/{build}", set.name));
        }
    }
    let mut files = BTreeSet::new();
    for pattern in &config.pins.check {
        files.extend(matched(loaded, pattern)?);
    }
    for group in &config.pins.named {
        for pattern in group {
            files.extend(matched(loaded, pattern)?);
        }
    }
    let mut naming = BTreeSet::new();
    for path in &files {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        for n in claims(&text) {
            if n == build {
                naming.insert(path.clone());
            } else {
                wrong.push(format!("{} names chromium/{n}, where the pin is chromium/{build}", shown(loaded, path)));
            }
        }
    }
    for group in &config.pins.named {
        let mut members = Vec::new();
        for pattern in group {
            members.extend(matched(loaded, pattern)?);
        }
        if !members.iter().any(|p| naming.contains(p)) {
            let what = group.join(", ");
            if members.is_empty() {
                wrong.push(format!("{what}: no file, where one must say it reads as of chromium/{build}"));
            } else {
                wrong.push(format!("{what}: doesn't say it reads as of chromium/{build}"));
            }
        }
    }
    Ok((wrong, files.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claim_reads_across_comment_lines() {
        // Written in pieces, so that this file makes no claim itself.
        let c = "chromium/";
        assert_eq!(claims(&format!("PDFium as of {c}8152.")), ["8152"]);
        assert_eq!(claims(&format!("// PDFium as of\n    // {c}8000")), ["8000"]);
        assert_eq!(claims(&format!("//! as\n//! of {c}1 and as of {c}2")), ["1", "2"]);
        assert!(claims(&format!("has of {c}1")).is_empty());
    }

    #[test]
    fn a_walk_skips_builds_git_and_what_is_excluded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for file in [
            "README.md",
            "src/lib.rs",
            "src/a/b.rs",
            "target/x.rs",
            "src/target/y.rs",
            ".git/z.rs",
            "vendor/v.rs",
            "src/gen/g.rs",
            "CHANGELOG.md",
            ".hidden/h.rs",
        ] {
            std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
            std::fs::write(root.join(file), "").unwrap();
        }
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("o.rs"), "").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("src/linked")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("o.rs"), root.join("src/l.rs")).unwrap();
        let rel = |found: Vec<PathBuf>| -> Vec<String> {
            found.iter().map(|p| p.strip_prefix(root).unwrap().display().to_string()).collect()
        };
        let none: Vec<Pattern> = Vec::new();
        assert_eq!(
            rel(matched(root, "**/*.rs", &none).unwrap()),
            [".hidden/h.rs", "src/a/b.rs", "src/gen/g.rs", "src/lib.rs", "vendor/v.rs"]
        );
        let exclude = vec![
            Pattern::new("vendor").unwrap(),
            Pattern::new("src/gen").unwrap(),
            Pattern::new("CHANGELOG.md").unwrap(),
        ];
        assert_eq!(rel(matched(root, "**/*.rs", &exclude).unwrap()), [".hidden/h.rs", "src/a/b.rs", "src/lib.rs"]);
        assert_eq!(rel(matched(root, "src/*.rs", &none).unwrap()), ["src/lib.rs"]);
        assert_eq!(rel(matched(root, "*.md", &exclude).unwrap()), ["README.md"]);
        assert_eq!(rel(matched(root, "README.md", &none).unwrap()), ["README.md"]);
        assert!(matched(root, "CHANGELOG.md", &exclude).unwrap().is_empty());
        // A literal name into a folder a walk skips is still the file named.
        assert_eq!(rel(matched(root, "target/x.rs", &none).unwrap()), ["target/x.rs"]);
    }
}
