//! PDFium builds from pdfium-binaries' releases: fetched into a cache,
//! verified (the archive's SHA-256, its attestation where gh can, its
//! args.gn, and the compatibility check), and found again there.
//!
//! A build's folder, `<cache>/pdfium-<N>/`, is the archive unpacked and a
//! `.verified` record: what was checked and how, the library's SHA-256,
//! which every use checks again, and the compatibility check's result for
//! the baseline it was run against.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::compat;
use crate::config::{LINUX_X64, Lock, REPOSITORY};

/// The record beside a fetched build.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Verified {
    pub build: String,
    pub repository: String,
    pub archive: String,
    /// The archive's SHA-256, as fetched.
    pub archive_sha256: String,
    /// What the SHA-256 was held to: the lock, the release's asset digest,
    /// or nothing (`--allow-unverified`).
    pub checked_against: String,
    /// The attestation: `verified`, or why it wasn't checked.
    pub attestation: String,
    /// The library's SHA-256, checked at every use.
    pub library_sha256: String,
    pub compat: Option<CompatRecord>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CompatRecord {
    /// The baseline the build was checked against (`compat::baseline_id`).
    pub baseline: String,
    pub passed: bool,
    pub symbols: usize,
    pub declarations: usize,
    /// What's missing or changed, where it didn't pass.
    #[serde(default)]
    pub wrong: Vec<String>,
}

/// Where builds are fetched to, and the build a lock names.
pub struct Cache<'a> {
    pub root: PathBuf,
    pub lock: Option<&'a Lock>,
}

/// A release of pdfium-binaries, as its API gives it.
#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    #[serde(default)]
    digest: Option<String>,
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let mut h = Sha256::new();
    std::io::copy(&mut file, &mut h)?;
    Ok(compat::hex(&h.finalize()))
}

fn check_build(build: &str) -> Result<()> {
    if build.is_empty() || !build.bytes().all(|b| b.is_ascii_digit()) {
        bail!("chromium/{build:?}: a build is a number");
    }
    Ok(())
}

/// What the GitHub API answers at `path`, unauthenticated.
fn api(path: &str) -> Result<Vec<u8>> {
    let url = format!("https://api.github.com/{path}");
    let out = Command::new("curl")
        .args(["-fsSL", "--retry", "3", "-H", "Accept: application/vnd.github+json"])
        .args(["-H", "X-GitHub-Api-Version: 2022-11-28", &url])
        .stderr(Stdio::inherit())
        .output()
        .context("running curl")?;
    if !out.status.success() {
        bail!("curl {url}: {}", out.status);
    }
    Ok(out.stdout)
}

impl Cache<'_> {
    fn repository(&self) -> &str {
        self.lock.map_or(REPOSITORY, |l| &l.repository)
    }

    fn archive_name(&self) -> &str {
        self.lock.map_or(LINUX_X64, |l| &l.archive.linux_x64.name)
    }

    pub fn dir(&self, build: &str) -> PathBuf {
        self.root.join(format!("pdfium-{build}"))
    }

    pub fn library(&self, build: &str) -> PathBuf {
        self.dir(build).join("lib").join("libpdfium.so")
    }

    /// The newest release's build.
    pub fn latest(&self) -> Result<String> {
        let release: Release = serde_json::from_slice(&api(&format!("repos/{}/releases/latest", self.repository()))?)
            .context("reading the latest release")?;
        let Some(build) = release.tag_name.strip_prefix("chromium/") else {
            bail!("the latest release's tag, {:?}, isn't chromium/N", release.tag_name);
        };
        check_build(build)?;
        Ok(build.to_string())
    }

    /// The record beside a fetched build, if there is one.
    pub fn verified(&self, build: &str) -> Result<Option<Verified>> {
        let path = self.dir(build).join(".verified");
        if !path.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        Ok(Some(toml::from_str(&text).with_context(|| format!("reading {}", path.display()))?))
    }

    fn write_verified(&self, dir: &Path, v: &Verified) -> Result<()> {
        std::fs::write(dir.join(".verified"), toml::to_string(v)?).with_context(|| format!("writing {}", dir.display()))
    }

    /// The build fetched if it isn't, its library checked against its
    /// record and the compatibility check run if the record has no result
    /// for this tool's baseline: its library's path, and the record. A
    /// build that fails the check is refused.
    pub fn ensure(&self, build: &str, allow_unverified: bool) -> Result<(PathBuf, Verified)> {
        check_build(build)?;
        let verified = match self.verified(build)? {
            Some(v) => v,
            None => self.fetch(build, allow_unverified)?,
        };
        let lib = self.library(build);
        let sha = sha256_file(&lib)?;
        if sha != verified.library_sha256 {
            bail!(
                "{}: its SHA-256 is {sha}, not the {} recorded when it was verified: remove {} to fetch it again",
                lib.display(),
                verified.library_sha256,
                self.dir(build).display()
            );
        }
        let mut verified = verified;
        if verified.compat.as_ref().is_none_or(|c| c.baseline != compat::baseline_id()) {
            verified.compat = Some(self.compat(&self.dir(build))?);
            self.write_verified(&self.dir(build), &verified)?;
        }
        refuse(build, verified.compat.as_ref())?;
        Ok((lib, verified))
    }

    fn compat(&self, dir: &Path) -> Result<CompatRecord> {
        let report = compat::check(&dir.join("lib").join("libpdfium.so"), Some(&dir.join("include")))?;
        Ok(CompatRecord {
            baseline: compat::baseline_id(),
            passed: report.passed(),
            symbols: report.symbols,
            declarations: report.declarations,
            wrong: report.wrong,
        })
    }

    /// The build downloaded, verified and unpacked into its folder, in
    /// place of what's there.
    pub fn fetch(&self, build: &str, allow_unverified: bool) -> Result<Verified> {
        check_build(build)?;
        if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            bail!("pdfium-oracle fetches PDFium's Linux x64 build alone: name another library with --lib");
        }
        let repository = self.repository().to_string();
        let archive = self.archive_name().to_string();
        let locked = self.lock.filter(|l| l.build == build);
        let (expected, against) = match locked {
            Some(lock) => (Some(lock.archive.linux_x64.sha256.to_ascii_lowercase()), "the lock's SHA-256".to_string()),
            None => {
                let release: Release =
                    serde_json::from_slice(&api(&format!("repos/{repository}/releases/tags/chromium/{build}"))?)
                        .with_context(|| format!("reading chromium/{build}'s release"))?;
                let digest = release
                    .assets
                    .iter()
                    .find(|a| a.name == archive)
                    .with_context(|| format!("chromium/{build}'s release has no {archive}"))?
                    .digest
                    .as_deref()
                    .and_then(|d| d.strip_prefix("sha256:"))
                    .map(str::to_ascii_lowercase);
                match digest {
                    Some(d) => (Some(d), "the release's asset digest".to_string()),
                    None if allow_unverified => {
                        eprintln!(
                            "chromium/{build}'s release gives no SHA-256 digest for {archive}: fetched unverified"
                        );
                        (None, "nothing: the release gives no digest (--allow-unverified)".to_string())
                    }
                    None => bail!(
                        "chromium/{build}'s release gives no SHA-256 digest for {archive}: not fetched \
                         (--allow-unverified fetches it all the same)"
                    ),
                }
            }
        };
        std::fs::create_dir_all(&self.root).with_context(|| format!("making {}", self.root.display()))?;
        let stage = tempfile::Builder::new()
            .prefix("pdfium-fetch.")
            .tempdir_in(&self.root)
            .with_context(|| format!("making a folder in {}", self.root.display()))?;
        let tgz = stage.path().join(&archive);
        let url = format!("https://github.com/{repository}/releases/download/chromium/{build}/{archive}");
        eprintln!("fetching {url}");
        let status = Command::new("curl")
            .args(["-fsSL", "--retry", "3", "-o"])
            .arg(&tgz)
            .arg(&url)
            .status()
            .context("running curl")?;
        if !status.success() {
            bail!("curl {url}: {status}");
        }
        let sha = sha256_file(&tgz)?;
        if let Some(expected) = &expected
            && &sha != expected
        {
            bail!("{archive} of chromium/{build}: SHA-256 {sha}, where {against} is {expected}");
        }
        let attestation = attest(&tgz, &repository, build)?;
        let out = stage.path().join("pdfium");
        std::fs::create_dir(&out)?;
        let status = Command::new("tar").arg("-xzf").arg(&tgz).arg("-C").arg(&out).status().context("running tar")?;
        if !status.success() {
            bail!("tar -xzf {archive}: {status}");
        }
        args_gn(&out.join("args.gn"), build)?;
        let lib = out.join("lib").join("libpdfium.so");
        let library_sha256 = sha256_file(&lib)?;
        let compat = self.compat(&out)?;
        let verified = Verified {
            build: build.to_string(),
            repository,
            archive,
            archive_sha256: sha,
            checked_against: against,
            attestation,
            library_sha256,
            compat: Some(compat),
        };
        self.write_verified(&out, &verified)?;
        let dir = self.dir(build);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
        }
        std::fs::rename(&out, &dir).with_context(|| format!("moving the build to {}", dir.display()))?;
        Ok(verified)
    }

    /// Recent releases, newest first, each marked where it's the lock's,
    /// where it's fetched, and how its compatibility check went.
    pub fn list(&self, count: usize) -> Result<Vec<String>> {
        let releases: Vec<Release> =
            serde_json::from_slice(&api(&format!("repos/{}/releases?per_page={count}", self.repository()))?)
                .context("reading the releases")?;
        let mut out = Vec::new();
        for release in releases {
            let Some(build) = release.tag_name.strip_prefix("chromium/") else { continue };
            let mut marks = Vec::new();
            if self.lock.is_some_and(|l| l.build == build) {
                marks.push("locked".to_string());
            }
            if let Ok(Some(v)) = self.verified(build) {
                marks.push(match &v.compat {
                    Some(c) if c.baseline != compat::baseline_id() => "fetched, not checked by this baseline".into(),
                    Some(c) if c.passed => "fetched, compatible".into(),
                    Some(_) => "fetched, refused: incompatible".into(),
                    None => "fetched, not checked".into(),
                });
            }
            let date = release.published_at.as_deref().and_then(|d| d.get(..10)).unwrap_or("");
            out.push(format!(
                "chromium/{build}  {date}{}",
                marks.iter().map(|m| format!("  [{m}]")).collect::<String>()
            ));
        }
        Ok(out)
    }
}

/// A build that failed the compatibility check, refused, with each reason.
pub fn refuse(build: &str, compat: Option<&CompatRecord>) -> Result<()> {
    if let Some(c) = compat
        && !c.passed
    {
        bail!(
            "chromium/{build} is refused: it isn't the PDFium pdfium-render's pdfium_8125 bindings and this tool \
             were made for, and binding it would call it with the wrong ABI.\n{}",
            c.wrong.join("\n")
        );
    }
    Ok(())
}

/// The archive's build provenance, where gh can check it: as the justfile
/// did, gh must have `attestation verify` and a token or a login.
fn attest(tgz: &Path, repository: &str, build: &str) -> Result<String> {
    let has = Command::new("gh")
        .args(["attestation", "verify", "--help"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let authed = std::env::var_os("GH_TOKEN").is_some_and(|t| !t.is_empty())
        || Command::new("gh")
            .args(["auth", "status"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
    if !(has && authed) {
        let why = if has { "gh has no login or token" } else { "gh can't verify attestations" };
        eprintln!("no gh to verify its attestation: chromium/{build} checked by its SHA-256 alone ({why})");
        return Ok(format!("not checked: {why}"));
    }
    let status = Command::new("gh")
        .args(["attestation", "verify"])
        .arg(tgz)
        .args(["--repo", repository])
        .stdout(Stdio::null())
        .status()
        .context("running gh")?;
    if !status.success() {
        bail!("gh attestation verify: chromium/{build}'s archive isn't attested by {repository}");
    }
    Ok("verified".into())
}

/// The build's args.gn: one with PDFium's Rust JPEG decoder is refused, as
/// the oracle is held to libjpeg-turbo's decoding.
fn args_gn(path: &Path, build: &str) -> Result<()> {
    let text = std::fs::read_to_string(path).with_context(|| format!("chromium/{build}'s archive has no args.gn"))?;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        if let Some((key, value)) = line.split_once('=')
            && key.trim() == "pdf_enable_rust_jpeg"
            && value.trim() == "true"
        {
            bail!("chromium/{build} is built with pdf_enable_rust_jpeg: the oracle is held to libjpeg-turbo's builds");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_gn_refuses_rust_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("args.gn");
        std::fs::write(&path, "is_debug = false\npdf_enable_v8 = false\n").unwrap();
        assert!(args_gn(&path, "1").is_ok());
        std::fs::write(&path, "pdf_enable_rust_jpeg = false\n").unwrap();
        assert!(args_gn(&path, "1").is_ok());
        std::fs::write(&path, "pdf_enable_rust_jpeg   =  true  # yes\n").unwrap();
        assert!(args_gn(&path, "1").is_err());
        assert!(args_gn(&dir.path().join("none"), "1").is_err());
    }

    #[test]
    fn a_record_reads_back() {
        let v = Verified {
            build: "8152".into(),
            repository: REPOSITORY.into(),
            archive: LINUX_X64.into(),
            archive_sha256: "ab".into(),
            checked_against: "the lock's SHA-256".into(),
            attestation: "verified".into(),
            library_sha256: "cd".into(),
            compat: Some(CompatRecord {
                baseline: "x".into(),
                passed: false,
                symbols: 1,
                declarations: 2,
                wrong: vec!["a: b".into()],
            }),
        };
        let back: Verified = toml::from_str(&toml::to_string(&v).unwrap()).unwrap();
        assert_eq!(back.compat.unwrap().wrong, ["a: b"]);
        assert!(refuse("1", v.compat.as_ref()).is_err());
    }
}
