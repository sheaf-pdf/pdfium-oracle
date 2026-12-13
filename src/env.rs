//! The environment the process that binds PDFium, and every generator,
//! runs with: an allowlist, so that no token, credential or loader setting
//! the caller holds (`GH_TOKEN`, `GH_ENTERPRISE_TOKEN`, `AWS_*`,
//! `LD_PRELOAD`, ...) reaches code the tool doesn't own.
//!
//! - `PATH`: to find `python3` and a command generator's program.
//! - `HOME`, `TMPDIR`: where a generator may keep its scratch (Python's
//!   `tempfile` reads `TMPDIR`).
//! - `LANG`, `LC_*`: the locale, which sets Python's encodings for a
//!   generator's file names and output.
//! - `TERM`: how a generator's own messages are shown.
//! - `PDFIUM_ORACLE_*`: the tool's own settings.
//!
//! Nothing else proved necessary: PDFium reads no environment, and is
//! loaded by its absolute path. `fetch`'s `curl` and `gh` run in the
//! caller's process with its whole environment, as gh may need a token.

use std::ffi::{OsStr, OsString};

/// Whether a variable is one the allowlist keeps.
pub fn allowed(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else { return false };
    matches!(name, "PATH" | "HOME" | "TMPDIR" | "LANG" | "TERM")
        || name.starts_with("LC_")
        || name.starts_with("PDFIUM_ORACLE_")
}

/// The caller's environment, the allowlist's variables alone.
pub fn clean() -> Vec<(OsString, OsString)> {
    std::env::vars_os().filter(|(k, _)| allowed(k)).collect()
}

/// Whether this process's environment holds the allowlist's variables
/// alone.
pub fn is_clean() -> bool {
    std::env::vars_os().all(|(k, _)| allowed(&k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allowlist_keeps_what_it_names_alone() {
        for kept in ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL", "LC_CTYPE", "TERM", "PDFIUM_ORACLE_LIB"] {
            assert!(allowed(OsStr::new(kept)), "{kept}");
        }
        for dropped in [
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "PYTHONPATH",
            "path",
            "XPATH",
            "LCX",
        ] {
            assert!(!allowed(OsStr::new(dropped)), "{dropped}");
        }
    }
}
