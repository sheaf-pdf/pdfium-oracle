//! PDFium builds from pdfium-binaries' releases: fetched into a cache,
//! verified (the archive's SHA-256, its attestation where gh can, its
//! args.gn, and the compatibility check), and found again there.
//!
//! A build's folder, `<cache>/pdfium-<N>/`, is the archive unpacked and a
//! `.verified` record of what was checked and how. The record is the
//! cache's, and the cache is anyone's to write, so it is held to something
//! outside it at every use:
//!
//! - **The locked build** to the lock, reviewed with the repository: its
//!   library must hash to the lock's `library_sha256`, whatever the record
//!   says. A folder with no record (or an older tool's) whose library does is
//!   adopted, its record written; one whose library doesn't is refused.
//! - **Any other build** to its record and its release: the record must be
//!   this tool's, name the build, repository and archive asked for, and give
//!   the archive SHA-256 the release's asset digest gives now; the library
//!   must hash as the record says; and the record must say the digest and
//!   the attestation were verified, unless `--allow-unverified` is given.
//!
//! The tool never removes a folder it didn't make: a fetch unpacks into a
//! fresh folder in the cache, verifies it there, and renames it into place.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::compat;
use crate::config::{LINUX_X64, Lock, REPOSITORY};

/// The record's file in a build's folder.
pub const RECORD: &str = ".verified";
/// The record's format: 2 since the record is held to the lock. An older
/// record is read as none.
const FORMAT: u32 = 2;
/// The most a release archive may be, as curl fetches it.
const MAX_ARCHIVE: u64 = 256 << 20;
/// The most an archive may unpack to, and the most entries it may hold.
const MAX_UNPACKED: u64 = 1 << 30;
const MAX_ENTRIES: usize = 10_000;

/// What a build's archive SHA-256 was held to.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Digest {
    /// The lock's `sha256`.
    Lock,
    /// The release asset's digest, from GitHub's API.
    Release,
    /// Nothing: the release gave none (`--allow-unverified`).
    None,
    /// No archive was seen: the folder was adopted, its library held to the
    /// lock's `library_sha256`.
    Adopted,
}

/// The record beside a fetched build.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Verified {
    /// The record's format, [`FORMAT`].
    pub format: u32,
    pub build: String,
    pub repository: String,
    pub archive: String,
    /// The archive's SHA-256, as fetched: none where the folder was adopted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_sha256: Option<String>,
    /// What the archive's SHA-256 was held to.
    pub digest: Digest,
    /// The library's SHA-256, checked at every use.
    pub library_sha256: String,
    /// Whether gh verified the archive's attestation.
    pub attested: bool,
    /// Whether `--allow-unverified` let it past a check that didn't pass.
    pub allowed_unverified: bool,
    /// What was checked and what wasn't, a line each.
    pub checked: Vec<String>,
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

impl Verified {
    /// Whether it records `build` of `repository`, from `archive`.
    fn names(&self, build: &str, repository: &str, archive: &str) -> bool {
        self.build == build && self.repository == repository && self.archive == archive
    }

    /// What it names, as a refusal says it.
    fn named(&self) -> String {
        format!("chromium/{} of {} ({})", self.build, self.repository, self.archive)
    }
}

/// A build's record as found: none, one this version can't read (with
/// why), or one it reads.
enum Found {
    Absent,
    Unreadable(String),
    Read(Verified),
}

/// A build found or fetched, checked: its folder, its library's path and
/// SHA-256 as hashed, its headers, and its record.
pub struct Ensured {
    pub lib: PathBuf,
    pub sha256: String,
    pub headers: PathBuf,
    pub verified: Verified,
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

pub fn sha256_bytes(bytes: &[u8]) -> String {
    compat::hex(&Sha256::digest(bytes))
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let mut h = Sha256::new();
    std::io::copy(&mut file, &mut h).with_context(|| format!("reading {}", path.display()))?;
    Ok(compat::hex(&h.finalize()))
}

/// A file in a build's folder that must be a regular file, not a link: its
/// SHA-256.
fn regular_sha256(path: &Path) -> Result<String> {
    let meta = std::fs::symlink_metadata(path).with_context(|| format!("reading {}", path.display()))?;
    if !meta.is_file() {
        bail!("{}: a link or other than a file, where a build holds its library", path.display());
    }
    sha256_file(path)
}

fn check_build(build: &str) -> Result<()> {
    if build.is_empty() || !build.bytes().all(|b| b.is_ascii_digit()) {
        bail!("chromium/{build:?}: a build is a number");
    }
    Ok(())
}

/// curl, HTTPS alone, redirects included.
fn curl() -> Command {
    let mut c = Command::new("curl");
    c.args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--retry", "3"]);
    c
}

/// What the GitHub API answers at `path`, unauthenticated.
fn api(path: &str) -> Result<Vec<u8>> {
    let url = format!("https://api.github.com/{path}");
    let out = curl()
        .args(["-H", "Accept: application/vnd.github+json", "-H", "X-GitHub-Api-Version: 2022-11-28", &url])
        .stderr(Stdio::inherit())
        .output()
        .context("running curl")?;
    if !out.status.success() {
        bail!("curl {url}: {}", out.status);
    }
    Ok(out.stdout)
}

/// The SHA-256 digest chromium/`build`'s release gives `archive`, if it
/// gives one; an error where there is no such release or asset.
fn release_digest(repository: &str, build: &str, archive: &str) -> Result<Option<String>> {
    let release: Release = serde_json::from_slice(&api(&format!("repos/{repository}/releases/tags/chromium/{build}"))?)
        .with_context(|| format!("reading chromium/{build}'s release"))?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == archive)
        .with_context(|| format!("chromium/{build}'s release has no {archive}"))?;
    Ok(asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase))
}

/// A build's record, read without following a link.
fn read_record(dir: &Path) -> Result<Found> {
    let path = dir.join(RECORD);
    let meta = match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Found::Absent),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        Ok(m) => m,
    };
    if !meta.is_file() {
        return Ok(Found::Unreadable("is a link or other than a file".into()));
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    match toml::from_str::<Verified>(&text) {
        Ok(v) if v.format == FORMAT => Ok(Found::Read(v)),
        Ok(v) => Ok(Found::Unreadable(format!("is of format {}, not {FORMAT}", v.format))),
        Err(_) => Ok(Found::Unreadable("isn't a record this version reads (an older pdfium-oracle's?)".into())),
    }
}

/// A record written into a build's folder as a new file, never through a
/// link: a fresh file beside it (`create_new`, which a link refuses),
/// renamed over the name, which replaces a link rather than following it.
fn write_record(dir: &Path, v: &Verified) -> Result<()> {
    let text = toml::to_string(v)?;
    let tmp = dir.join(format!("{RECORD}.{}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .with_context(|| format!("writing {}", tmp.display()))?;
    file.write_all(text.as_bytes()).with_context(|| format!("writing {}", tmp.display()))?;
    drop(file);
    std::fs::rename(&tmp, dir.join(RECORD)).with_context(|| format!("writing {}", dir.join(RECORD).display()))
}

/// A path in an archive as plain relative components: `.` skipped, and
/// anything else but a name (`..`, a root, a prefix) refused.
fn plain_relative(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// The archive `tgz` unpacked into `out`, a folder it makes: each entry a
/// regular file or a folder at a plain relative path, each file new. A
/// link, a device, a path with `..` or from the root, a file twice, or
/// more than MAX_UNPACKED bytes or MAX_ENTRIES entries refuses the archive.
pub fn extract(tgz: &Path, out: &Path) -> Result<()> {
    use tar::EntryType;
    let name = tgz.file_name().unwrap_or_default().to_string_lossy().into_owned();
    std::fs::create_dir(out).with_context(|| format!("making {}", out.display()))?;
    let file = std::fs::File::open(tgz).with_context(|| format!("reading {}", tgz.display()))?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let (mut total, mut count) = (0u64, 0usize);
    for entry in archive.entries().with_context(|| format!("reading {name}"))? {
        let mut entry = entry.with_context(|| format!("reading {name}"))?;
        count += 1;
        if count > MAX_ENTRIES {
            bail!("{name}: more than {MAX_ENTRIES} entries");
        }
        let kind = entry.header().entry_type();
        let path = entry.path().with_context(|| format!("reading {name}"))?.into_owned();
        // A pax global header is metadata alone, no file.
        if kind == EntryType::XGlobalHeader {
            continue;
        }
        let Some(rel) = plain_relative(&path) else {
            bail!("{name}: {}: a path that isn't plain relative components (`..`, or from the root)", path.display());
        };
        match kind {
            EntryType::Directory => {
                // Every folder in `out` is one this made: none is a link.
                std::fs::create_dir_all(out.join(&rel)).with_context(|| format!("unpacking {}", path.display()))?;
            }
            EntryType::Regular if !rel.as_os_str().is_empty() => {
                let size = entry.header().size().with_context(|| format!("reading {name}"))?;
                total = total.saturating_add(size);
                if total > MAX_UNPACKED {
                    bail!("{name}: unpacks to more than {MAX_UNPACKED} bytes");
                }
                let at = out.join(&rel);
                if let Some(parent) = at.parent() {
                    std::fs::create_dir_all(parent).with_context(|| format!("unpacking {}", path.display()))?;
                }
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&at)
                    .with_context(|| format!("{name}: {}: written twice, or over what's there", path.display()))?;
                let copied = std::io::copy(&mut (&mut entry).take(size), &mut file)
                    .with_context(|| format!("unpacking {}", path.display()))?;
                if copied != size {
                    bail!("{name}: {}: {copied} bytes, where its header says {size}", path.display());
                }
            }
            other => bail!(
                "{name}: {}: a {other:?} entry, where a build holds regular files and folders alone",
                path.display()
            ),
        }
    }
    Ok(())
}

/// What gh said of an archive's attestation.
#[derive(Debug)]
pub enum Attestation {
    /// Verified, by the gh named.
    Verified(String),
    /// Not checked: why gh couldn't.
    CantCheck(String),
    /// `gh attestation verify` failed: what kind of failure, its exit code,
    /// and its stderr.
    Failed { kind: &'static str, code: Option<i32>, stderr: String },
}

impl Attestation {
    fn line(&self, repository: &str) -> String {
        match self {
            Attestation::Verified(by) => format!("attestation: verified by {by}"),
            Attestation::CantCheck(why) => format!("attestation: not checked: {why}"),
            Attestation::Failed { kind, code, .. } => {
                let code = code.map_or("a signal".to_string(), |c| format!("exit code {c}"));
                let kind =
                    if *kind == NOT_ATTESTED { format!("not attested by {repository}") } else { kind.to_string() };
                format!("attestation: gh attestation verify failed ({code}): {kind}")
            }
        }
    }

    /// Why it leaves the archive unverified, as a refusal says it.
    fn unverified(&self, repository: &str) -> String {
        match self {
            Attestation::Verified(_) => String::new(),
            Attestation::CantCheck(why) => format!("its attestation wasn't checked ({why})"),
            Attestation::Failed { .. } => {
                let report = self.report(repository);
                format!("its attestation didn't verify: {}", report.strip_prefix("attestation: ").unwrap_or(&report))
            }
        }
    }

    /// The line, and gh's stderr under it where it failed.
    fn report(&self, repository: &str) -> String {
        let mut out = self.line(repository);
        if let Attestation::Failed { stderr, .. } = self {
            for l in stderr.lines().filter(|l| !l.trim().is_empty()) {
                out += &format!("\n    gh: {l}");
            }
        }
        out
    }
}

const NOT_ATTESTED: &str = "not attested";

/// gh's version, `X.Y.Z`, from `gh --version`; None where there's no gh.
fn gh_version() -> Option<String> {
    let out = Command::new("gh").arg("--version").stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let word = text.split_whitespace().skip_while(|w| *w != "version").nth(1)?;
    Some(word.to_string())
}

/// Whether gh `version` has `attestation verify` (2.49 and later): None
/// where the version doesn't read as one.
fn gh_can_verify(version: &str) -> Option<bool> {
    let mut parts = version.split('.').map(|p| p.parse::<u32>());
    let (Some(Ok(major)), Some(Ok(minor))) = (parts.next(), parts.next()) else { return None };
    Some((major, minor) >= (2, 49))
}

/// What kind of failure gh's stderr says.
fn classify(stderr: &str) -> &'static str {
    let s = stderr.to_ascii_lowercase();
    let any = |marks: &[&str]| marks.iter().any(|m| s.contains(m));
    if any(&["no attestations found", "no attestation found", "no attestations were found"]) {
        NOT_ATTESTED
    } else if any(&[
        "http 401",
        "http 403",
        "bad credentials",
        "gh auth login",
        "authentication required",
        "requires authentication",
        "not logged in",
    ]) {
        "an authentication error"
    } else if any(&[
        "dial tcp",
        "connection refused",
        "connection reset",
        "no such host",
        "i/o timeout",
        "timeout",
        "tls handshake",
        "network is unreachable",
        "could not resolve",
        "temporary failure in name resolution",
    ]) {
        "a network error"
    } else if any(&["http 404", "verification failed", "failed to verify", "does not match", "signature"]) {
        NOT_ATTESTED
    } else {
        "an error gh didn't say more of"
    }
}

/// The archive's build provenance, as gh verifies it: gh must have
/// `attestation verify` (2.49 or later) and a token or a login.
fn attest(tgz: &Path, repository: &str) -> Attestation {
    let Some(version) = gh_version() else { return Attestation::CantCheck("no gh on PATH".into()) };
    match gh_can_verify(&version) {
        Some(true) => {}
        Some(false) => {
            let short: Vec<&str> = version.split('.').take(2).collect();
            return Attestation::CantCheck(format!(
                "gh {} can't verify attestations (2.49 or later can)",
                short.join(".")
            ));
        }
        None => return Attestation::CantCheck(format!("gh's version, {version:?}, doesn't read as one")),
    }
    let token = ["GH_TOKEN", "GITHUB_TOKEN"].iter().any(|t| std::env::var_os(t).is_some_and(|v| !v.is_empty()));
    let login = || {
        Command::new("gh")
            .args(["auth", "status"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    if !token && !login() {
        return Attestation::CantCheck("gh has no login or token (GH_TOKEN)".into());
    }
    let out = match Command::new("gh")
        .args(["attestation", "verify"])
        .arg(tgz)
        .args(["--repo", repository])
        .stdout(Stdio::null())
        .output()
    {
        Ok(out) => out,
        Err(e) => return Attestation::CantCheck(format!("running gh: {e}")),
    };
    if out.status.success() {
        return Attestation::Verified(format!("gh {version}"));
    }
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    Attestation::Failed { kind: classify(&stderr), code: out.status.code(), stderr }
}

impl Cache<'_> {
    fn repository(&self) -> &str {
        self.lock.map_or(REPOSITORY, |l| &l.repository)
    }

    fn archive_name(&self) -> &str {
        self.lock.map_or(LINUX_X64, |l| &l.archive.linux_x64.name)
    }

    /// The lock, where it locks `build`.
    fn locked(&self, build: &str) -> Option<&Lock> {
        self.lock.filter(|l| l.build == build)
    }

    pub fn dir(&self, build: &str) -> PathBuf {
        self.root.join(format!("pdfium-{build}"))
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

    /// The locked build's library SHA-256, which the lock must give.
    fn lock_library<'l>(&self, lock: &'l Lock, found: Option<&str>) -> Result<&'l str> {
        match &lock.archive.linux_x64.library_sha256 {
            Some(sha) => Ok(sha),
            None => {
                let found = found.map_or(String::new(), |sha| format!(" The library fetched hashes to {sha}."));
                bail!(
                    "pdfium-oracle.lock gives no library_sha256 for chromium/{}, which its library is held to at \
                     every use: add `library_sha256 = \"<SHA-256 of lib/libpdfium.so>\"` under [archive.linux-x64].{found}",
                    lock.build
                )
            }
        }
    }

    /// The build fetched if its folder isn't there, adopted or held to its
    /// record and release if it is, and its compatibility checked: its
    /// library's path and SHA-256, its headers, and its record. A build
    /// that fails a check, or the compatibility check, is refused.
    pub fn ensure(&self, build: &str, allow_unverified: bool) -> Result<Ensured> {
        check_build(build)?;
        let dir = self.dir(build);
        let mut verified = match std::fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.fetch(build, allow_unverified)?,
            Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
            Ok(m) if !m.is_dir() => bail!(
                "{} is a link or a file, where pdfium-oracle keeps chromium/{build}'s folder: move it aside \
                 (mv {0} {0}.old) and fetch it again",
                dir.display()
            ),
            Ok(_) => self.existing(build, &dir, allow_unverified)?,
        };
        let lib = dir.join("lib").join("libpdfium.so");
        let sha256 = regular_sha256(&lib)?;
        if sha256 != verified.library_sha256 {
            bail!("{}: its SHA-256 changed as it was checked", lib.display());
        }
        let headers = dir.join("include");
        if !std::fs::symlink_metadata(&headers).is_ok_and(|m| m.is_dir()) {
            bail!(
                "{} has no include/ of its own: its ABI can't be checked, so it isn't bound. Move it aside \
                 (mv {0} {0}.old) and fetch it again",
                dir.display()
            );
        }
        if verified.compat.as_ref().is_none_or(|c| c.baseline != compat::baseline_id()) {
            verified.compat = Some(compat_record(&lib, &headers)?);
            write_record(&dir, &verified)?;
        }
        refuse(build, verified.compat.as_ref())?;
        let lib = std::fs::canonicalize(&lib).with_context(|| format!("reading {}", lib.display()))?;
        let headers = std::fs::canonicalize(&headers).with_context(|| format!("reading {}", headers.display()))?;
        Ok(Ensured { lib, sha256, headers, verified })
    }

    /// A build's folder that is there, held to the lock (the locked build,
    /// adopted where its record is missing or another's) or to its record
    /// and its release (any other).
    fn existing(&self, build: &str, dir: &Path, allow_unverified: bool) -> Result<Verified> {
        let (repository, archive) = (self.repository().to_string(), self.archive_name().to_string());
        let lib = dir.join("lib").join("libpdfium.so");
        let found = read_record(dir)?;
        let aside = format!("move it aside (mv {0} {0}.old) and fetch it again", dir.display());
        if let Some(lock) = self.locked(build) {
            let sha = regular_sha256(&lib)?;
            let want = self.lock_library(lock, None)?;
            if sha != want {
                bail!(
                    "{} isn't the locked build: its library's SHA-256 is {sha}, where the lock's library_sha256 is \
                     {want}. It isn't used or changed: {aside}",
                    dir.display()
                );
            }
            let why = match found {
                Found::Read(v) if v.names(build, &repository, &archive) && v.library_sha256 == sha => return Ok(v),
                Found::Read(v) if v.names(build, &repository, &archive) => "its record gave another library".into(),
                Found::Read(v) => format!("its record named {}", v.named()),
                Found::Absent => "it had no record".to_string(),
                Found::Unreadable(why) => format!("its record {why}"),
            };
            let v = Verified {
                format: FORMAT,
                build: build.to_string(),
                repository,
                archive,
                archive_sha256: None,
                digest: Digest::Adopted,
                library_sha256: sha.clone(),
                attested: false,
                allowed_unverified: false,
                checked: vec![
                    format!("archive: not seen: the folder was adopted ({why})"),
                    format!("library SHA-256 {sha}: the lock's library_sha256"),
                ],
                compat: None,
            };
            write_record(dir, &v)?;
            eprintln!("{}: adopted as chromium/{build}: its library is the lock's ({why})", dir.display());
            return Ok(v);
        }
        let v = match found {
            Found::Read(v) => v,
            Found::Absent => bail!("{} has no record of its verification ({RECORD}): {aside}", dir.display()),
            Found::Unreadable(why) => bail!("{}'s record {why}: {aside}", dir.display()),
        };
        if !v.names(build, &repository, &archive) {
            bail!(
                "{}'s record names {}, where chromium/{build} of {repository} ({archive}) is asked for: {aside}",
                dir.display(),
                v.named()
            );
        }
        let sha = regular_sha256(&lib)?;
        if sha != v.library_sha256 {
            bail!("{}: its SHA-256 is {sha}, not the {} its record gives: {aside}", lib.display(), v.library_sha256);
        }
        // The record held to the release, as it gives the archive now.
        let mut unchecked = Vec::new();
        match release_digest(&repository, build, &archive) {
            Ok(Some(d)) if v.archive_sha256.as_deref() == Some(d.as_str()) => {}
            Ok(Some(d)) if v.archive_sha256.is_some() => bail!(
                "{}'s record gives the archive SHA-256 {}, where chromium/{build}'s release gives {d}: {aside}",
                dir.display(),
                v.archive_sha256.as_deref().unwrap_or_default()
            ),
            Ok(Some(_)) => unchecked.push("its archive's SHA-256 wasn't recorded".to_string()),
            Ok(None) => unchecked.push("its release gives no digest to hold the record to".to_string()),
            Err(e) => unchecked.push(format!("its release couldn't be read ({e:#})")),
        }
        if !v.attested {
            unchecked.push("its attestation wasn't verified".into());
        }
        if !unchecked.is_empty() {
            if !allow_unverified {
                bail!(
                    "chromium/{build} is refused, as {}: --allow-unverified binds it all the same",
                    unchecked.join(", and ")
                );
            }
            eprintln!("chromium/{build}: bound though {} (--allow-unverified)", unchecked.join(", and "));
        }
        Ok(v)
    }

    /// The build downloaded, verified and unpacked into a fresh folder in
    /// the cache, then renamed into place. Its folder mustn't be there.
    fn fetch(&self, build: &str, allow_unverified: bool) -> Result<Verified> {
        check_build(build)?;
        if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            bail!("pdfium-oracle fetches PDFium's Linux x64 build alone: name another library with --lib");
        }
        let repository = self.repository().to_string();
        let archive = self.archive_name().to_string();
        let locked = self.locked(build);
        let (expected, digest) = match locked {
            Some(lock) => (Some(lock.archive.linux_x64.sha256.clone()), Digest::Lock),
            None => match release_digest(&repository, build, &archive)? {
                Some(d) => (Some(d), Digest::Release),
                None => (None, Digest::None),
            },
        };
        if expected.is_none() && !allow_unverified {
            bail!(
                "chromium/{build}'s release gives no SHA-256 digest for {archive}: not fetched \
                 (--allow-unverified fetches it all the same)"
            );
        }
        std::fs::create_dir_all(&self.root).with_context(|| format!("making {}", self.root.display()))?;
        let stage = tempfile::Builder::new()
            .prefix("pdfium-fetch.")
            .tempdir_in(&self.root)
            .with_context(|| format!("making a folder in {}", self.root.display()))?;
        let tgz = stage.path().join(&archive);
        let url = format!("https://github.com/{repository}/releases/download/chromium/{build}/{archive}");
        eprintln!("fetching {url}");
        let status = curl()
            .args(["--max-filesize", &MAX_ARCHIVE.to_string(), "-o"])
            .arg(&tgz)
            .arg(&url)
            .status()
            .context("running curl")?;
        if !status.success() {
            bail!("curl {url}: {status}");
        }
        let sha = sha256_file(&tgz)?;
        let mut checked = Vec::new();
        let mut unchecked = Vec::new();
        match (&expected, digest) {
            (Some(e), _) if *e != sha => {
                let against = if digest == Digest::Lock { "the lock's sha256" } else { "the release's digest" };
                bail!("{archive} of chromium/{build}: SHA-256 {sha}, where {against} is {e}")
            }
            (Some(_), Digest::Lock) => checked.push(format!("archive SHA-256 {sha}: the lock's sha256")),
            (Some(_), _) => checked.push(format!("archive SHA-256 {sha}: the release's asset digest")),
            (None, _) => {
                unchecked.push("its release gives no digest".to_string());
                checked.push(format!("archive SHA-256 {sha}: not checked, as the release gives no digest"));
            }
        }
        let attestation = attest(&tgz, &repository);
        let attested = matches!(attestation, Attestation::Verified(_));
        checked.push(attestation.line(&repository));
        if !attested {
            let report = attestation.report(&repository);
            if locked.is_some() {
                eprintln!("chromium/{build}: {report}\n  (the locked build is held to the lock's SHA-256s alone)");
            } else {
                unchecked.push(attestation.unverified(&repository));
            }
        }
        if !unchecked.is_empty() {
            if !allow_unverified {
                bail!(
                    "chromium/{build} is refused, as {}: --allow-unverified fetches it all the same",
                    unchecked.join("; and ")
                );
            }
            eprintln!("chromium/{build}: fetched though {} (--allow-unverified)", unchecked.join("; and "));
        }
        let out = stage.path().join("pdfium");
        extract(&tgz, &out)?;
        args_gn(&out.join("args.gn"), build)?;
        checked.push("args.gn: no pdf_enable_rust_jpeg".into());
        let lib = out.join("lib").join("libpdfium.so");
        let library_sha256 = regular_sha256(&lib)?;
        let mut missing_lock_library = false;
        match locked.map(|l| &l.archive.linux_x64.library_sha256) {
            Some(Some(want)) if *want != library_sha256 => bail!(
                "chromium/{build}'s archive matches the lock's sha256, but its library hashes to {library_sha256}, \
                 where the lock's library_sha256 is {want}: the lock is wrong"
            ),
            Some(Some(_)) => checked.push(format!("library SHA-256 {library_sha256}: the lock's library_sha256")),
            Some(None) => missing_lock_library = true,
            None => checked.push(format!("library SHA-256 {library_sha256}: from the archive")),
        }
        let headers = out.join("include");
        let compat = compat_record(&lib, &headers)?;
        let verified = Verified {
            format: FORMAT,
            build: build.to_string(),
            repository,
            archive,
            archive_sha256: Some(sha),
            digest,
            library_sha256,
            attested,
            allowed_unverified: !unchecked.is_empty(),
            checked,
            compat: Some(compat),
        };
        // A new file in the fresh folder: nothing in it is a link.
        let text = toml::to_string(&verified)?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(out.join(RECORD))
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .with_context(|| format!("writing {}", out.join(RECORD).display()))?;
        let dir = self.dir(build);
        std::fs::rename(&out, &dir).with_context(|| format!("moving the build to {}", dir.display()))?;
        if missing_lock_library {
            self.lock_library(locked.expect("locked"), Some(&verified.library_sha256))?;
        }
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
            if check_build(build).is_err() {
                continue;
            }
            let mut marks = Vec::new();
            if self.lock.is_some_and(|l| l.build == build) {
                marks.push("locked".to_string());
            }
            if std::fs::symlink_metadata(self.dir(build)).is_ok_and(|m| m.is_dir()) {
                marks.push(match read_record(&self.dir(build)) {
                    Ok(Found::Read(v)) => match &v.compat {
                        Some(c) if c.baseline != compat::baseline_id() => {
                            "fetched, not checked by this baseline".into()
                        }
                        Some(c) if c.passed => "fetched, compatible".into(),
                        Some(_) => "fetched, refused: incompatible".into(),
                        None => "fetched, not checked".into(),
                    },
                    _ => "there, with no record this version reads".into(),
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

    /// The cached build whose library hashes to `sha256`, checked as
    /// `ensure` checks it, if there is one: the locked build first, then
    /// each other folder whose record names that library.
    pub fn find_library(&self, sha256: &str, allow_unverified: bool) -> Result<Option<Ensured>> {
        if let Some(lock) = self.lock
            && lock.archive.linux_x64.library_sha256.as_deref() == Some(sha256)
            && std::fs::symlink_metadata(self.dir(&lock.build)).is_ok_and(|m| m.is_dir())
        {
            return self.ensure(&lock.build, allow_unverified).map(Some);
        }
        let Ok(entries) = std::fs::read_dir(&self.root) else { return Ok(None) };
        let mut builds: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_prefix("pdfium-")).map(String::from))
            .filter(|b| check_build(b).is_ok())
            .collect();
        builds.sort();
        for build in builds {
            if self.locked(&build).is_some() || !std::fs::symlink_metadata(self.dir(&build)).is_ok_and(|m| m.is_dir()) {
                continue;
            }
            if let Ok(Found::Read(v)) = read_record(&self.dir(&build))
                && v.library_sha256 == sha256
            {
                return self.ensure(&build, allow_unverified).map(Some);
            }
        }
        Ok(None)
    }
}

/// The compatibility check of a build's library and headers, as a record
/// keeps it.
fn compat_record(lib: &Path, headers: &Path) -> Result<CompatRecord> {
    let report = compat::check(lib, Some(headers))?;
    Ok(CompatRecord {
        baseline: compat::baseline_id(),
        passed: report.passed(),
        symbols: report.symbols,
        declarations: report.declarations,
        wrong: report.wrong,
    })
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
    use crate::config::{Archive, Archives};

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

    fn record(build: &str, library: &str) -> Verified {
        Verified {
            format: FORMAT,
            build: build.into(),
            repository: REPOSITORY.into(),
            archive: LINUX_X64.into(),
            archive_sha256: Some("ab".into()),
            digest: Digest::Release,
            library_sha256: library.into(),
            attested: true,
            allowed_unverified: false,
            checked: vec!["x".into()],
            compat: Some(CompatRecord {
                baseline: "x".into(),
                passed: false,
                symbols: 1,
                declarations: 2,
                wrong: vec!["a: b".into()],
            }),
        }
    }

    #[test]
    fn a_record_reads_back() {
        let v = record("8152", "cd");
        let back: Verified = toml::from_str(&toml::to_string(&v).unwrap()).unwrap();
        assert_eq!(back.compat.unwrap().wrong, ["a: b"]);
        assert_eq!(back.digest, Digest::Release);
        assert!(refuse("1", v.compat.as_ref()).is_err());
    }

    /// An archive of the entries given: (path, contents) a file, (path,
    /// None) a folder.
    fn tgz(dir: &Path, entries: &[(&str, Option<&[u8]>)], extra: impl Fn(&mut tar::Builder<Vec<u8>>)) -> PathBuf {
        let mut b = tar::Builder::new(Vec::new());
        for (path, data) in entries {
            let mut h = tar::Header::new_gnu();
            match data {
                Some(d) => {
                    h.set_entry_type(tar::EntryType::Regular);
                    h.set_size(d.len() as u64);
                    h.set_mode(0o644);
                    b.append_data(&mut h, path, *d).unwrap();
                }
                None => {
                    h.set_entry_type(tar::EntryType::Directory);
                    h.set_size(0);
                    h.set_mode(0o755);
                    b.append_data(&mut h, path, &[][..]).unwrap();
                }
            }
        }
        extra(&mut b);
        let raw = b.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&raw).unwrap();
        let path = dir.join("a.tgz");
        std::fs::write(&path, gz.finish().unwrap()).unwrap();
        path
    }

    /// A raw header written as it is, so that a name tar::Builder refuses
    /// (`..`, a root) can be made.
    fn raw_entry(b: &mut tar::Builder<Vec<u8>>, name: &[u8], kind: tar::EntryType, link: &[u8], data: &[u8]) {
        let mut h = tar::Header::new_old();
        h.as_old_mut().name[..name.len()].copy_from_slice(name);
        h.as_old_mut().linkname[..link.len()].copy_from_slice(link);
        h.set_entry_type(kind);
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append(&h, data).unwrap();
    }

    #[test]
    fn an_archive_of_files_and_folders_unpacks() {
        let dir = tempfile::tempdir().unwrap();
        let a =
            tgz(dir.path(), &[("lib/", None), ("lib/libpdfium.so", Some(b"elf")), ("./args.gn", Some(b"x"))], |_| {});
        let out = dir.path().join("out");
        extract(&a, &out).unwrap();
        assert_eq!(std::fs::read(out.join("lib/libpdfium.so")).unwrap(), b"elf");
        assert_eq!(std::fs::read(out.join("args.gn")).unwrap(), b"x");
    }

    #[test]
    fn an_archive_with_a_link_or_an_escape_is_refused() {
        use tar::EntryType::{Block, Char, Fifo, Link, Symlink};
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let o = outside.to_str().unwrap().as_bytes().to_vec();
        type Extra<'a> = Box<dyn Fn(&mut tar::Builder<Vec<u8>>) + 'a>;
        let cases: Vec<(&str, Extra)> = vec![
            ("symlink", Box::new(|b| raw_entry(b, b"link", Symlink, &o, b""))),
            ("symlinked record", Box::new(|b| raw_entry(b, b".verified", Symlink, &o, b""))),
            ("hard link", Box::new(|b| raw_entry(b, b"hl", Link, b"/etc/passwd", b""))),
            ("..", Box::new(|b| raw_entry(b, b"../escape", tar::EntryType::Regular, b"", b"x"))),
            ("inner ..", Box::new(|b| raw_entry(b, b"a/../../escape", tar::EntryType::Regular, b"", b"x"))),
            ("absolute", Box::new(|b| raw_entry(b, b"/tmp/escape", tar::EntryType::Regular, b"", b"x"))),
            ("fifo", Box::new(|b| raw_entry(b, b"fifo", Fifo, b"", b""))),
            ("char device", Box::new(|b| raw_entry(b, b"tty", Char, b"", b""))),
            ("block device", Box::new(|b| raw_entry(b, b"sda", Block, b"", b""))),
            (
                "a file twice",
                Box::new(|b| {
                    raw_entry(b, b"args.gn", tar::EntryType::Regular, b"", b"y");
                }),
            ),
        ];
        for (n, (what, extra)) in cases.into_iter().enumerate() {
            let at = dir.path().join(format!("case-{n}"));
            std::fs::create_dir(&at).unwrap();
            let a = tgz(&at, &[("args.gn", Some(b"x"))], extra);
            let out = at.join("out");
            assert!(extract(&a, &out).is_err(), "{what} unpacked");
            // Nothing was written through a link or outside `out`.
            assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "{what}");
            assert!(!out.join("link").exists() && !out.join(".verified").exists(), "{what}");
        }
        assert!(!dir.path().join("escape").exists());
    }

    /// A cache with chromium/`build`'s folder holding `library` and an
    /// include/, and a lock at `locked` whose library_sha256 is `lock_sha`.
    fn cache_with(library: &[u8], lock_sha: Option<String>) -> (tempfile::TempDir, Lock) {
        let dir = tempfile::tempdir().unwrap();
        let build = dir.path().join("pdfium-8152");
        std::fs::create_dir_all(build.join("lib")).unwrap();
        std::fs::create_dir_all(build.join("include")).unwrap();
        std::fs::write(build.join("lib/libpdfium.so"), library).unwrap();
        let lock = Lock {
            build: "8152".into(),
            repository: REPOSITORY.into(),
            tool: None,
            archive: Archives {
                linux_x64: Archive { name: LINUX_X64.into(), sha256: "0".repeat(64), library_sha256: lock_sha },
            },
        };
        (dir, lock)
    }

    #[test]
    fn the_locked_build_is_held_to_the_lock_whatever_its_record_says() {
        let (dir, lock) = cache_with(b"the library", Some(sha256_bytes(b"the library")));
        let cache = Cache { root: dir.path().to_path_buf(), lock: Some(&lock) };
        let build = cache.dir("8152");
        // No record: adopted, its record written, nothing else touched.
        let v = cache.existing("8152", &build, false).unwrap();
        assert_eq!(v.digest, Digest::Adopted);
        assert!(
            matches!(read_record(&build).unwrap(), Found::Read(r) if r.library_sha256 == sha256_bytes(b"the library"))
        );
        assert_eq!(std::fs::read(build.join("lib/libpdfium.so")).unwrap(), b"the library");
        // A record naming another build and repository: the lock decides,
        // and the record is written again.
        let mut other = record("9999", &sha256_bytes(b"the library"));
        other.repository = "someone/else".into();
        std::fs::write(build.join(RECORD), toml::to_string(&other).unwrap()).unwrap();
        assert_eq!(cache.existing("8152", &build, false).unwrap().build, "8152");
        // A library that isn't the lock's is refused, and left as it is.
        std::fs::write(build.join("lib/libpdfium.so"), b"another").unwrap();
        let e = cache.existing("8152", &build, false).unwrap_err().to_string();
        assert!(e.contains("isn't the locked build") && e.contains("move it aside"), "{e}");
        assert_eq!(std::fs::read(build.join("lib/libpdfium.so")).unwrap(), b"another");
        // A lock with no library_sha256 binds nothing.
        let (dir, lock) = cache_with(b"the library", None);
        let cache = Cache { root: dir.path().to_path_buf(), lock: Some(&lock) };
        let e = cache.existing("8152", &cache.dir("8152"), false).unwrap_err().to_string();
        assert!(e.contains("gives no library_sha256"), "{e}");
    }

    #[test]
    fn a_record_is_written_through_no_link() {
        let (dir, lock) = cache_with(b"the library", Some(sha256_bytes(b"the library")));
        let cache = Cache { root: dir.path().to_path_buf(), lock: Some(&lock) };
        let build = cache.dir("8152");
        let victim = dir.path().join("victim.txt");
        std::fs::write(&victim, "kept").unwrap();
        std::os::unix::fs::symlink(&victim, build.join(RECORD)).unwrap();
        cache.existing("8152", &build, false).unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "kept");
        assert!(!std::fs::symlink_metadata(build.join(RECORD)).unwrap().is_symlink());
    }

    #[test]
    fn another_builds_record_must_name_what_is_asked() {
        let (dir, lock) = cache_with(b"lib", Some(sha256_bytes(b"lib")));
        // A cache whose lock is at another build: 8152 isn't locked.
        let lock = Lock { build: "1".into(), ..lock };
        let cache = Cache { root: dir.path().to_path_buf(), lock: Some(&lock) };
        let build = cache.dir("8152");
        let e = cache.existing("8152", &build, false).unwrap_err().to_string();
        assert!(e.contains("has no record of its verification"), "{e}");
        std::fs::write(build.join(RECORD), "build = \"8152\"\n").unwrap();
        let e = cache.existing("8152", &build, false).unwrap_err().to_string();
        assert!(e.contains("isn't a record this version reads"), "{e}");
        let mut other = record("9999", &sha256_bytes(b"lib"));
        other.repository = "someone-else/not-pdfium-binaries".into();
        std::fs::write(build.join(RECORD), toml::to_string(&other).unwrap()).unwrap();
        let e = cache.existing("8152", &build, false).unwrap_err().to_string();
        assert!(e.contains("names chromium/9999 of someone-else/not-pdfium-binaries"), "{e}");
        std::fs::write(build.join(RECORD), toml::to_string(&record("8152", &sha256_bytes(b"x"))).unwrap()).unwrap();
        let e = cache.existing("8152", &build, true).unwrap_err().to_string();
        assert!(e.contains("not the") && e.contains("its record gives"), "{e}");
        // A folder that is a link is refused before anything is read.
        let (dir2, lock2) = cache_with(b"lib", Some(sha256_bytes(b"lib")));
        let cache2 = Cache { root: dir2.path().to_path_buf(), lock: Some(&lock2) };
        std::fs::rename(cache2.dir("8152"), dir2.path().join("real")).unwrap();
        std::os::unix::fs::symlink(dir2.path().join("real"), cache2.dir("8152")).unwrap();
        let e = cache2.ensure("8152", false).err().unwrap().to_string();
        assert!(e.contains("is a link or a file"), "{e}");
    }

    #[test]
    fn gh_is_read_by_version_and_by_what_it_says() {
        assert_eq!(gh_can_verify("2.46.0"), Some(false));
        assert_eq!(gh_can_verify("2.49.0"), Some(true));
        assert_eq!(gh_can_verify("3.0"), Some(true));
        assert_eq!(gh_can_verify("x"), None);
        assert_eq!(classify("Error: no attestations found for subject"), NOT_ATTESTED);
        assert_eq!(classify("failed to fetch attestations: HTTP 404: Not Found"), NOT_ATTESTED);
        assert_eq!(classify("HTTP 401: Bad credentials"), "an authentication error");
        assert_eq!(classify("To get started with GitHub CLI, please run:  gh auth login"), "an authentication error");
        assert_eq!(
            classify("Get \"https://api.github.com\": dial tcp: lookup api.github.com: no such host"),
            "a network error"
        );
        assert_eq!(classify("something else"), "an error gh didn't say more of");
        let failed =
            Attestation::Failed { kind: NOT_ATTESTED, code: Some(1), stderr: "✗ no attestations found\n".into() };
        assert_eq!(
            failed.report("a/b"),
            "attestation: gh attestation verify failed (exit code 1): not attested by a/b\n    gh: ✗ no attestations found"
        );
    }
}
