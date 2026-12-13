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
    /// Globs, from the root, of files the others leave out and folders
    /// they don't walk (target/ and .git/ are never walked).
    #[serde(default)]
    pub exclude: Vec<String>,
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
    /// The pdfium-oracle version whose answers the consumer's records are,
    /// `X.Y.Z`: `record` refuses another version, `check` and `run` warn,
    /// and the release action installs it.
    #[serde(default)]
    pub tool: Option<String>,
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
    /// The release asset's name, a plain file name.
    pub name: String,
    /// Its SHA-256, in hex.
    pub sha256: String,
    /// The SHA-256 of the library it holds (lib/libpdfium.so), in hex: the
    /// locked build's library is held to it at every use. A lock without it
    /// can fetch the build, which then names it, but binds nothing.
    #[serde(default)]
    pub library_sha256: Option<String>,
}

/// Whether a name is a version as the tool's releases are named: `X.Y.Z`,
/// each a number, with an optional pre-release `-` and letters, digits and
/// dots.
fn version_name(v: &str) -> bool {
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && pre.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'))
}

/// The repository pdfium-binaries' builds come from where no lock names one.
pub const REPOSITORY: &str = "bblanchon/pdfium-binaries";
/// The Linux x64 archive's name where no lock names one.
pub const LINUX_X64: &str = "pdfium-linux-x64.tgz";

/// A SHA-256 as the lock writes it: 64 hex digits, read in lower case.
fn sha256_hex(what: &str, value: &str) -> Result<String> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("{what} {value:?} isn't a SHA-256 (64 hex digits)");
    }
    Ok(value.to_ascii_lowercase())
}

/// A lock's archive name: a plain file name, no folder and no `..`.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.bytes().any(|b| b == b'/' || b == b'\\' || b == 0 || b.is_ascii_control())
}

/// A lock's repository: `OWNER/NAME`, each of letters, digits, `-`, `_`
/// and `.`, as GitHub's are.
fn repository_name(repository: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty() && p != "." && p != ".." && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    matches!(repository.split('/').collect::<Vec<_>>()[..], [owner, name] if part(owner) && part(name))
}

/// A path the config names from its root: relative, with no `..`, so that
/// it stays under the root.
pub fn confined(what: &str, path: &Path) -> Result<()> {
    use std::path::Component;
    if path.as_os_str().is_empty() {
        bail!("{what}: an empty path");
    }
    for c in path.components() {
        match c {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir => {
                bail!("{what} {}: a path with `..`, where it must stay under the root", path.display())
            }
            Component::RootDir | Component::Prefix(_) => {
                bail!("{what} {}: an absolute path, where it must be from the root", path.display())
            }
        }
    }
    Ok(())
}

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

impl Config {
    /// Every path it names from the root confined to the root.
    fn validate(&self) -> Result<()> {
        for set in &self.sets {
            confined("a set's path", &set.path)?;
        }
        if let Some(c) = &self.cmyk_lut {
            confined("[cmyk-lut] table", &c.table)?;
        }
        let globs = self.pins.check.iter().chain(self.pins.named.iter().flatten()).chain(&self.pins.exclude);
        for glob in globs {
            confined("[pins] glob", Path::new(glob))?;
            glob::Pattern::new(glob).with_context(|| format!("[pins] glob {glob:?}"))?;
        }
        Ok(())
    }
}

impl Lock {
    /// Its build a number, its repository and archive plain names, its
    /// SHA-256s hex (written back in lower case).
    fn validate(&mut self) -> Result<()> {
        if self.build.is_empty() || !self.build.bytes().all(|b| b.is_ascii_digit()) {
            bail!("build {:?} isn't a chromium/N number", self.build);
        }
        if !repository_name(&self.repository) {
            bail!("repository {:?} isn't a GitHub repository's OWNER/NAME", self.repository);
        }
        let archive = &mut self.archive.linux_x64;
        if !plain_name(&archive.name) {
            bail!("[archive.linux-x64] name {:?} isn't a plain file name", archive.name);
        }
        archive.sha256 = sha256_hex("[archive.linux-x64] sha256", &archive.sha256)?;
        if let Some(l) = &archive.library_sha256 {
            archive.library_sha256 = Some(sha256_hex("[archive.linux-x64] library_sha256", l)?);
        }
        if let Some(tool) = &self.tool
            && !version_name(tool)
        {
            bail!("tool {tool:?} isn't a pdfium-oracle version, X.Y.Z");
        }
        Ok(())
    }
}

impl Loaded {
    pub fn load(path: &Path) -> Result<Loaded> {
        let dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let config: Option<Config> = if path.exists() {
            let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
            let config: Config = toml::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
            config.validate().with_context(|| format!("reading {}", path.display()))?;
            Some(config)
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
            let mut lock: Lock = toml::from_str(&text).with_context(|| format!("reading {}", lock_path.display()))?;
            lock.validate().with_context(|| format!("reading {}", lock_path.display()))?;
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

    /// A path the config names, from the root (where `validate` held it).
    pub fn at(&self, path: &Path) -> PathBuf {
        self.root.join(path)
    }

    /// A config's folder, from the root, as it is on disk: refused where a
    /// link takes it out from under the root.
    pub fn under_root(&self, what: &str, path: &Path) -> Result<PathBuf> {
        let at = self.at(path);
        if at.exists() {
            let root = std::fs::canonicalize(&self.root).with_context(|| format!("reading {}", self.root.display()))?;
            let real = std::fs::canonicalize(&at).with_context(|| format!("reading {}", at.display()))?;
            if !real.starts_with(&root) {
                bail!("{what} {}: it is {}, outside the root {}", path.display(), real.display(), root.display());
            }
        }
        Ok(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_version_is_x_y_z() {
        for good in ["0.1.0", "12.0.3", "1.0.0-rc.1"] {
            assert!(version_name(good), "{good}");
        }
        for bad in ["", "0.1", "v0.1.0", "0.1.0.1", "0..1", "0.1.x", "0.1.0-", "0.1.0-a/b", "0.1.0+build"] {
            assert!(!version_name(bad), "{bad}");
        }
    }

    #[test]
    fn the_repositorys_own_lock_names_this_version() {
        let loaded = Loaded::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("pdfium-oracle.toml")).unwrap();
        assert_eq!(loaded.lock().unwrap().tool.as_deref(), Some(env!("CARGO_PKG_VERSION")));
        for dir in ["examples/pdf-lint", "examples/ccitt"] {
            let loaded =
                Loaded::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(dir).join("pdfium-oracle.toml")).unwrap();
            assert_eq!(loaded.lock().unwrap().tool.as_deref(), Some(env!("CARGO_PKG_VERSION")), "{dir}");
        }
    }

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
    fn a_lock_is_held_to_plain_names_and_hex() {
        let lock = |archive: &str| {
            let text = format!("build = \"1\"\nrepository = \"a/b\"\n[archive.linux-x64]\n{archive}");
            toml::from_str::<Lock>(&text).unwrap().validate()
        };
        let sha = "A".repeat(64);
        assert!(lock(&format!("name = \"x.tgz\"\nsha256 = \"{sha}\"")).is_ok());
        assert!(lock(&format!("name = \"x.tgz\"\nsha256 = \"{sha}\"\nlibrary_sha256 = \"{sha}\"")).is_ok());
        for name in ["../x.tgz", "a/x.tgz", "/x.tgz", "..", "", "x\\\\y"] {
            let e = lock(&format!("name = \"{name}\"\nsha256 = \"{sha}\"")).unwrap_err();
            assert!(e.to_string().contains("isn't a plain file name"), "{name}: {e}");
        }
        assert!(lock(&format!("name = \"x\"\nsha256 = \"{sha}\"\nlibrary_sha256 = \"abc\"")).is_err());
        let mut l: Lock = toml::from_str(&format!(
            "build = \"1\"\nrepository = \"a/../b\"\n[archive.linux-x64]\nname = \"x\"\nsha256 = \"{sha}\""
        ))
        .unwrap();
        assert!(l.validate().is_err());
    }

    #[test]
    fn a_configs_paths_stay_under_its_root() {
        let config = |text: &str| toml::from_str::<Config>(text).unwrap().validate();
        assert!(config("[[set]]\npath = \"a/b\"").is_ok());
        assert!(config("[[set]]\npath = \"../elsewhere\"").unwrap_err().to_string().contains("`..`"));
        assert!(config("[[set]]\npath = \"a/../../b\"").is_err());
        assert!(config("[[set]]\npath = \"/abs\"").unwrap_err().to_string().contains("absolute"));
        assert!(config("[cmyk-lut]\ntable = \"../t.rs\"").is_err());
        assert!(config("[pins]\ncheck = [\"../*.md\"]").is_err());
        assert!(config("[pins]\nexclude = [\"/x\"]").is_err());
        assert!(config("[pins]\ncheck = [\"**/*.rs\"]\nexclude = [\"fuzz/corpus\"]").is_ok());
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
