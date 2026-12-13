//! A consumer's `pdfium-oracle.toml` (its sets, their generators, the pin
//! check's files) and `pdfium-oracle.lock` (the PDFium build it's held to).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// `pdfium-oracle.toml`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The folder the sets' paths and the pin check's globs are from, from
    /// the config's: the config's own folder by default.
    #[serde(default)]
    pub root: Option<PathBuf>,
    /// The sets, each a folder of cases.
    #[serde(default, rename = "set")]
    pub sets: Vec<SetConfig>,
    /// The pin check.
    #[serde(default)]
    pub pins: Pins,
    /// The CMYK check's table.
    #[serde(default, rename = "cmyk-lut")]
    pub cmyk_lut: Option<CmykLut>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetConfig {
    /// The set's folder, from the root.
    pub path: PathBuf,
    /// How its cases are written: `"python"` (the default), its `cases.py`
    /// through the shim, run from the root; a command, run in the set's
    /// folder with the folder to write into as its last argument; or
    /// `"none"`, a set kept as it is.
    #[serde(default)]
    pub generator: Generator,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(untagged)]
pub enum Generator {
    #[default]
    #[serde(skip)]
    Python,
    Named(String),
    Command(Vec<String>),
}

/// How a set's cases are written.
pub enum How<'a> {
    /// Its cases.py, through the shim.
    Shim,
    /// A command.
    Command(&'a [String]),
    /// None: the set is kept as it is.
    Kept,
}

impl Generator {
    pub fn how(&self) -> Result<How<'_>> {
        match self {
            Generator::Python => Ok(How::Shim),
            Generator::Named(n) if n == "python" => Ok(How::Shim),
            Generator::Named(n) if n == "none" => Ok(How::Kept),
            Generator::Named(n) => bail!("a set's generator is \"python\", \"none\" or a command, not {n:?}"),
            Generator::Command(c) if c.is_empty() => bail!("a set's generator command is empty"),
            Generator::Command(c) => Ok(How::Command(c)),
        }
    }
}

/// The pin check: which files' `as of chromium/N` must name the locked
/// build, and which must name it at all.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pins {
    /// Globs, from the root: every `as of chromium/N` in the
    /// files they match names the locked build.
    #[serde(default)]
    pub check: Vec<String>,
    /// Groups of globs: the files each group matches name the locked build
    /// at least once between them (and are checked as `check`'s are).
    #[serde(default)]
    pub named: Vec<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CmykLut {
    /// The Rust table of PDFium's 9x9x9x9 DeviceCMYK grid, from the
    /// root.
    pub table: PathBuf,
}

/// `pdfium-oracle.lock`: the PDFium build a consumer is held to.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    /// The build, chromium/N's N.
    pub build: String,
    /// The GitHub repository whose releases hold the build and whose
    /// attestations sign it.
    pub repository: String,
    /// Each platform's archive.
    pub archive: Archives,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archives {
    #[serde(rename = "linux-x64")]
    pub linux_x64: Archive,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archive {
    /// The release asset's name.
    pub name: String,
    /// Its SHA-256, in hex.
    pub sha256: String,
}

/// The repository pdfium-binaries' builds come from where no lock names one.
pub const REPOSITORY: &str = "bblanchon/pdfium-binaries";
/// The Linux x64 archive's name where no lock names one.
pub const LINUX_X64: &str = "pdfium-linux-x64.tgz";

/// A config, its lock, and the folder its paths are from. Both files are
/// optional: a command that needs what's missing says so.
pub struct Loaded {
    /// The folder the config's paths are from.
    pub root: PathBuf,
    /// The folder the config and its lock are in.
    pub dir: PathBuf,
    pub path: PathBuf,
    pub config: Option<Config>,
    pub lock: Option<Lock>,
}

impl Loaded {
    pub fn load(path: &Path) -> Result<Loaded> {
        let dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let config: Option<Config> = if path.exists() {
            let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
            Some(toml::from_str(&text).with_context(|| format!("reading {}", path.display()))?)
        } else {
            None
        };
        let root = match config.as_ref().and_then(|c| c.root.as_ref()) {
            Some(r) => dir.join(r),
            None => dir.clone(),
        };
        let lock_path = dir.join("pdfium-oracle.lock");
        let lock = if lock_path.exists() {
            let text =
                std::fs::read_to_string(&lock_path).with_context(|| format!("reading {}", lock_path.display()))?;
            let lock: Lock = toml::from_str(&text).with_context(|| format!("reading {}", lock_path.display()))?;
            if !lock.build.bytes().all(|b| b.is_ascii_digit()) || lock.build.is_empty() {
                bail!("{}: build {:?} isn't a chromium/N number", lock_path.display(), lock.build);
            }
            Some(lock)
        } else {
            None
        };
        Ok(Loaded { root, dir, path: path.to_path_buf(), config, lock })
    }

    pub fn config(&self) -> Result<&Config> {
        self.config.as_ref().with_context(|| format!("no config at {}", self.path.display()))
    }

    pub fn lock(&self) -> Result<&Lock> {
        self.lock.as_ref().with_context(|| format!("no lock at {}", self.dir.join("pdfium-oracle.lock").display()))
    }

    /// A path from the root.
    pub fn at(&self, path: &Path) -> PathBuf {
        if path.is_absolute() { path.to_path_buf() } else { self.root.join(path) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_examples_read() {
        for dir in ["examples/pdf-lint", "examples/ccitt"] {
            let loaded = Loaded::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(dir).join("pdfium-oracle.toml"))
                .unwrap_or_else(|e| panic!("{dir}: {e:#}"));
            let config = loaded.config().unwrap();
            assert!(!config.sets.is_empty(), "{dir}");
            for set in &config.sets {
                assert!(matches!(set.generator.how().unwrap(), How::Shim), "{dir}");
            }
            assert_eq!(loaded.lock().unwrap().build, "8152", "{dir}");
        }
    }

    #[test]
    fn a_generator_is_python_or_a_command() {
        let c: Config = toml::from_str(
            "[[set]]\npath = \"a\"\n[[set]]\npath = \"b\"\ngenerator = \"python\"\n[[set]]\npath = \"c\"\n\
             generator = [\"./gen\", \"x\"]\n[[set]]\npath = \"d\"\ngenerator = \"none\"",
        )
        .unwrap();
        assert!(matches!(c.sets[0].generator.how().unwrap(), How::Shim));
        assert!(matches!(c.sets[1].generator.how().unwrap(), How::Shim));
        assert!(matches!(c.sets[2].generator.how().unwrap(), How::Command(c) if c == ["./gen", "x"]));
        assert!(matches!(c.sets[3].generator.how().unwrap(), How::Kept));
        let bad: Config = toml::from_str("[[set]]\npath = \"a\"\ngenerator = \"ruby\"").unwrap();
        assert!(bad.sets[0].generator.how().is_err());
    }
}
