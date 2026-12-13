//! The pin check: every `as of chromium/N` in the files a config names
//! held to the locked build, the files each `named` group matches naming
//! it at least once, and each set's answers recorded at it. pdfium.py's
//! `pin_named` and `extra_crate_pins`, as a config says which files.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use regex::Regex;

use crate::config::Loaded;
use crate::set::{Set, recorded_build};

/// The files a glob matches from the config's root, sorted.
fn matched(loaded: &Loaded, pattern: &str) -> Result<Vec<PathBuf>> {
    let root = loaded.root.to_str().with_context(|| format!("{}: not UTF-8", loaded.root.display()))?;
    let full = format!("{}/{pattern}", glob::Pattern::escape(root));
    let mut out = Vec::new();
    for entry in glob::glob(&full).with_context(|| format!("the glob {pattern}"))? {
        let path = entry?;
        if path.is_file() {
            out.push(path);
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
}
