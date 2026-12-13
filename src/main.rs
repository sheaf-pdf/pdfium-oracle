//! pdfium-oracle: PDFium as an oracle. Each case of a set is asked of a
//! PDFium library, its answer one line, and held to the answer recorded at
//! a pinned build. See README.md.

mod ap;
mod cases;
mod cmyk;
mod compat;
mod config;
mod env;
mod fetch;
mod fmt;
mod forms;
mod kinds;
mod pdf;
mod pdfium;
mod pins;
mod saved;
mod set;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};

use config::{Generator, Loaded};
use fetch::Cache;
use set::Set;

/// PDFium as an oracle: each case of a set asked of a PDFium library, its
/// answer one line, held to the answer recorded at the pinned build.
#[derive(Parser)]
#[command(name = "pdfium-oracle", version)]
struct Cli {
    /// The consumer's config, ./pdfium-oracle.toml by default; its lock,
    /// pdfium-oracle.lock, is beside it.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(flatten)]
    bound: Bound,
    #[command(subcommand)]
    command: Command,
}

/// What the tool, run again with the allowlisted environment alone, binds:
/// resolved and checked by the run before it, and checked again here.
#[derive(Args, Default)]
struct Bound {
    #[arg(id = "bound_lib", long = "bound-lib", hide = true, requires_all = ["bound_sha256", "bound_headers"])]
    lib: Option<PathBuf>,
    #[arg(id = "bound_sha256", long = "bound-sha256", hide = true, requires = "bound_lib")]
    sha256: Option<String>,
    #[arg(id = "bound_headers", long = "bound-headers", hide = true, requires = "bound_lib")]
    headers: Option<PathBuf>,
    #[arg(id = "bound_build", long = "bound-build", hide = true, requires = "bound_lib")]
    build: Option<String>,
}

#[derive(Subcommand)]
enum Command {
    /// Print each case's answer.
    Run {
        #[command(flatten)]
        lib: LibArgs,
        #[command(flatten)]
        sets: SetArgs,
        /// The cases whose names match this glob alone.
        #[arg(long, value_name = "GLOB")]
        case: Option<String>,
    },
    /// Hold each answer to the one recorded; list what's otherwise.
    Check {
        #[command(flatten)]
        lib: LibArgs,
        #[command(flatten)]
        sets: SetArgs,
        /// The cases whose names match this glob alone.
        #[arg(long, value_name = "GLOB")]
        case: Option<String>,
    },
    /// Write each set's answers as chromium-N.txt, N the build bound.
    Record {
        #[command(flatten)]
        lib: LibArgs,
        #[command(flatten)]
        sets: SetArgs,
    },
    /// Answer one question: a kind and its files.
    Ask {
        #[command(flatten)]
        lib: LibArgs,
        /// The kind of question (`pdfium-oracle kinds` lists each, with
        /// its files).
        kind: String,
        /// The kind's files, each `EXT=PATH`, or a path whose extension
        /// names its input (`pdf`, `obj`, `word`, ...).
        #[arg(required = true, value_name = "FILE")]
        files: Vec<OsString>,
    },
    /// Hold a Rust table of PDFium's 9x9x9x9 DeviceCMYK grid to what PDFium
    /// draws, or print the table.
    CmykLut {
        #[command(flatten)]
        lib: LibArgs,
        /// Print the table PDFium draws.
        #[arg(long)]
        print: bool,
        /// The table, in place of the config's.
        #[arg(long)]
        table: Option<PathBuf>,
    },
    /// Run each set's generator and hold what it writes to the set's
    /// cases/ and cases.tsv (then the pin check), or write it there.
    Cases {
        #[command(flatten)]
        sets: SetArgs,
        /// Write the cases into the sets.
        #[arg(long)]
        write: bool,
    },
    /// Check that every `as of chromium/N` the config's files say names the
    /// locked build.
    Pins,
    /// Fetch a build into the cache, verify it, and print its library's path.
    Fetch {
        /// The build, chromium/N's N; the lock's by default.
        #[arg(long, conflicts_with_all = ["latest", "list"])]
        build: Option<String>,
        /// The newest release.
        #[arg(long, conflicts_with = "list")]
        latest: bool,
        /// List recent releases instead, newest first.
        #[arg(long)]
        list: bool,
        /// How many releases --list lists, at most 100.
        #[arg(long, default_value_t = 15, requires = "list", value_parser = clap::value_parser!(u16).range(1..=100))]
        count: u16,
        #[command(flatten)]
        cache: CacheArgs,
    },
    /// List the kinds of question, each with its input files and answer.
    Kinds,
    /// Check that a library is one the tool can bind, or write the
    /// declaration baseline from a build's headers.
    Compat {
        /// The library to check.
        #[arg(required_unless_present = "baseline")]
        lib: Option<PathBuf>,
        /// Its headers (a build's include/): without them, its symbols
        /// alone are checked.
        #[arg(long, alias = "headers")]
        include: Option<PathBuf>,
        /// Print the baseline for the headers in this folder.
        #[arg(long, conflicts_with = "lib")]
        baseline: Option<PathBuf>,
    },
    /// `num` against Python's `%.9g` (tools/numcheck.py): each line of
    /// stdin a double's bits in hex, each line out its `num`.
    #[command(hide = true)]
    Num,
    /// What a command would bind, and the environment it would bind it in,
    /// printed without binding it.
    #[command(hide = true)]
    Binding {
        #[command(flatten)]
        lib: LibArgs,
    },
}

/// Which library a command binds: `--lib`, else `--build`/`--latest`
/// (fetched if it isn't), else `$PDFIUM_ORACLE_LIB`, else the lock's build.
#[derive(Args)]
struct LibArgs {
    /// The PDFium library to bind: a build verified in the cache, by its
    /// SHA-256, unless --headers names its headers.
    #[arg(long)]
    lib: Option<PathBuf>,
    /// The headers (include/) of the library --lib or $PDFIUM_ORACLE_LIB
    /// names, which its declarations are checked in.
    #[arg(long, value_name = "DIR")]
    headers: Option<PathBuf>,
    /// The build to bind, chromium/N's N, fetched if it isn't; with --lib,
    /// the build that library is.
    #[arg(long, conflicts_with = "latest")]
    build: Option<String>,
    /// The newest release, fetched if it isn't.
    #[arg(long, conflicts_with = "lib")]
    latest: bool,
    #[command(flatten)]
    cache: CacheArgs,
}

#[derive(Args)]
struct CacheArgs {
    /// The folder builds are fetched into, each as pdfium-N/: target/ in
    /// the config's root by default.
    #[arg(long)]
    cache: Option<PathBuf>,
    /// Fetch or bind a build other than the locked one though its release
    /// gives no SHA-256 digest, or gh doesn't verify its attestation (or
    /// can't).
    #[arg(long)]
    allow_unverified: bool,
}

#[derive(Args)]
struct SetArgs {
    /// Sets' folders, in place of the config's sets.
    sets: Vec<PathBuf>,
    /// The config's sets with this path, or a component of their path,
    /// alone (as many as wanted).
    #[arg(long = "set", value_name = "SET")]
    only: Vec<OsString>,
}

fn cache<'a>(loaded: &'a Loaded, args: &CacheArgs) -> Cache<'a> {
    let root = args.cache.clone().unwrap_or_else(|| loaded.root.join("target"));
    Cache { root, lock: loaded.lock.as_ref() }
}

/// What a command binds: the library by its absolute path, its SHA-256 as
/// checked, its headers, and the build it is where that's known.
struct Resolved {
    lib: PathBuf,
    sha256: String,
    headers: PathBuf,
    build: Option<String>,
}

/// `$PDFIUM_ORACLE_LIB`, where it names a library.
fn env_lib() -> Option<PathBuf> {
    std::env::var_os("PDFIUM_ORACLE_LIB").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The library `--lib` or `$PDFIUM_ORACLE_LIB` names, where the command
/// takes it, as `bind`'s order has it.
fn named_lib(args: &LibArgs) -> Option<PathBuf> {
    args.lib.clone().or_else(|| if args.build.is_none() && !args.latest { env_lib() } else { None })
}

/// The library a command binds, found (and fetched where it must be) and
/// checked: by its absolute path, its SHA-256, and its headers, a build's
/// own where it's a cached build, or those `--headers` names.
fn resolve(loaded: &Loaded, args: &LibArgs) -> Result<Resolved> {
    let cache = cache(loaded, &args.cache);
    if let Some(lib) = named_lib(args) {
        let shown = lib.display().to_string();
        let lib = std::fs::canonicalize(&lib).with_context(|| format!("no library at {shown}"))?;
        if !lib.is_file() {
            bail!("{shown} isn't a file");
        }
        let sha256 = fetch::sha256_bytes(&std::fs::read(&lib).with_context(|| format!("reading {shown}"))?);
        let headers = match &args.headers {
            Some(h) => {
                let headers = std::fs::canonicalize(h).with_context(|| format!("no headers at {}", h.display()))?;
                if !headers.is_dir() {
                    bail!("--headers {}: not a folder", h.display());
                }
                headers
            }
            None => match cache.find_library(&sha256, args.cache.allow_unverified)? {
                Some(found) => found.headers,
                None => bail!(
                    "{shown} isn't the library of a build verified in {} (its SHA-256 is {sha256}), and no --headers \
                     names its headers: a library whose ABI isn't checked isn't bound",
                    cache.root.display()
                ),
            },
        };
        return Ok(Resolved { lib, sha256, headers, build: args.build.clone() });
    }
    if args.headers.is_some() {
        bail!("--headers names the headers of the library --lib or $PDFIUM_ORACLE_LIB names");
    }
    let build = match (&args.build, args.latest) {
        (Some(b), _) => b.clone(),
        (None, true) => cache.latest()?,
        (None, false) => {
            loaded.lock().context("no library named (--lib, --build, --latest or $PDFIUM_ORACLE_LIB)")?.build.clone()
        }
    };
    let found = cache.ensure(&build, args.cache.allow_unverified)?;
    Ok(Resolved { lib: found.lib, sha256: found.sha256, headers: found.headers, build: Some(build) })
}

/// The library a command binds. Resolved here, where the caller's whole
/// environment is (as `fetch` needs it); then, where that environment holds
/// more than the allowlist, the tool runs itself again with the allowlist
/// alone, the resolution passed by argument, and binds there.
fn binding(bound: &Bound, loaded: &Loaded, args: &LibArgs) -> Result<Resolved> {
    if let (Some(lib), Some(sha256), Some(headers)) = (&bound.lib, &bound.sha256, &bound.headers) {
        if !env::is_clean() {
            bail!("--bound-lib is the tool's own, for a run with the allowlisted environment alone");
        }
        return Ok(Resolved {
            lib: lib.clone(),
            sha256: sha256.clone(),
            headers: headers.clone(),
            build: bound.build.clone(),
        });
    }
    let resolved = resolve(loaded, args)?;
    if env::is_clean() {
        return Ok(resolved);
    }
    let exe = std::env::current_exe().context("finding the tool's own path")?;
    let mut command = std::process::Command::new(exe);
    command.arg("--bound-lib").arg(&resolved.lib);
    command.arg("--bound-sha256").arg(&resolved.sha256);
    command.arg("--bound-headers").arg(&resolved.headers);
    if let Some(build) = &resolved.build {
        command.arg("--bound-build").arg(build);
    }
    command.args(std::env::args_os().skip(1));
    command.env_clear().envs(env::clean());
    use std::os::unix::process::CommandExt;
    let error = command.exec();
    Err(error).context("running the tool again with the allowlisted environment alone")
}

/// The library bound, in this process and immediately after it is checked
/// here: its SHA-256 as resolved, and its symbols and headers as the
/// baseline's. A check made before the tool ran again isn't trusted. The
/// file is opened once, and what is checked is what is loaded: its bytes
/// read from that open file, and (on Linux) the library loaded through it
/// (/proc/self/fd), so that the file can't be swapped in between.
fn load_checked(r: &Resolved) -> Result<pdfium::Lib> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    let mut file = std::fs::File::open(&r.lib).with_context(|| format!("reading {}", r.lib.display()))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).with_context(|| format!("reading {}", r.lib.display()))?;
    let sha256 = fetch::sha256_bytes(&bytes);
    if sha256 != r.sha256 {
        bail!("{}: its SHA-256 is now {sha256}, not the {} it was checked at: not bound", r.lib.display(), r.sha256);
    }
    let report = compat::check_bytes(&r.lib.display().to_string(), &bytes, Some(&r.headers))?;
    if !report.passed() {
        bail!(
            "{} is refused: it isn't the PDFium pdfium-render's pdfium_8125 bindings and this tool were made for, \
             and binding it would call it with the wrong ABI.\n{}",
            r.lib.display(),
            report.wrong.join("\n")
        );
    }
    drop(bytes);
    // Linux names the open file in /proc; elsewhere the library is loaded by
    // the path it was read from.
    let opened = if cfg!(target_os = "linux") {
        PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
    } else {
        r.lib.clone()
    };
    let lib = pdfium::Lib::load(&opened).with_context(|| format!("binding {}", r.lib.display()))?;
    drop(file);
    Ok(lib)
}

/// The library a command binds, bound, and the build it is where that's
/// known.
fn bind(bound: &Bound, loaded: &Loaded, args: &LibArgs) -> Result<(pdfium::Lib, Option<String>)> {
    let resolved = binding(bound, loaded, args)?;
    Ok((load_checked(&resolved)?, resolved.build))
}

/// The version the lock names, where it names one other than this tool's.
fn other_tool(loaded: &Loaded) -> Option<&str> {
    let tool = loaded.lock.as_ref()?.tool.as_deref()?;
    (tool != env!("CARGO_PKG_VERSION")).then_some(tool)
}

/// A warning that the answers come from another version than the lock's.
fn warn_other_tool(loaded: &Loaded) {
    if let Some(tool) = other_tool(loaded) {
        eprintln!(
            "pdfium-oracle: warning: pdfium-oracle.lock names pdfium-oracle {tool}, and this is {}: an answer may differ \
             for that alone",
            env!("CARGO_PKG_VERSION")
        );
    }
}

/// Whether the build a command binds will be known: not where `--lib` or
/// `$PDFIUM_ORACLE_LIB` names the library with no `--build`.
fn names_build(bound: &Bound, args: &LibArgs) -> bool {
    bound.lib.is_some() && bound.build.is_some() || args.build.is_some() || named_lib(args).is_none()
}

/// Whether a set's path is chosen by `--set` `o`: its path, or a component.
fn chosen_by(path: &Path, o: &OsStr) -> bool {
    path.as_os_str() == o || path.components().any(|c| c.as_os_str() == o)
}

/// The sets a command takes: the folders given, else the config's, each
/// with its generator. Each `--set` must choose one.
fn sets(loaded: &Loaded, args: &SetArgs) -> Result<Vec<(Set, Generator)>> {
    let chosen = |path: &Path| args.only.is_empty() || args.only.iter().any(|o| chosen_by(path, o));
    let mut out = Vec::new();
    let paths: Vec<PathBuf> = if !args.sets.is_empty() {
        for folder in &args.sets {
            if chosen(folder) {
                out.push((Set { folder: folder.clone(), name: folder.display().to_string() }, Generator::Python));
            }
        }
        args.sets.clone()
    } else {
        let config = loaded.config()?;
        for set in &config.sets {
            if chosen(&set.path) {
                let folder = loaded.under_root("a set's path", &set.path)?;
                out.push((Set { folder, name: set.path.display().to_string() }, set.generator.clone()));
            }
        }
        config.sets.iter().map(|s| s.path.clone()).collect()
    };
    for o in &args.only {
        if !paths.iter().any(|p| chosen_by(p, o)) {
            bail!("--set {}: no set's path is it or has it as a component", o.display());
        }
    }
    if out.is_empty() {
        bail!("no sets: name their folders, or list them in {}", loaded.path.display());
    }
    Ok(out)
}

/// Every set the config lists.
fn all_sets(loaded: &Loaded) -> Result<Vec<Set>> {
    Ok(sets(loaded, &SetArgs { sets: Vec::new(), only: Vec::new() })?.into_iter().map(|(s, _)| s).collect())
}

/// Which cases a command asks, by name.
type CaseFilter = Box<dyn Fn(&str) -> bool>;

/// The cases `--case` chooses; it must choose one of the sets'.
fn case_filter(case: &Option<String>, chosen: &[(Set, Generator)]) -> Result<CaseFilter> {
    let Some(p) = case else { return Ok(Box::new(|_| true)) };
    let pattern = glob::Pattern::new(p).with_context(|| format!("the glob {p}"))?;
    let mut any = false;
    for (set, _) in chosen {
        any = any || set::read_cases(&set.folder)?.iter().any(|c| pattern.matches(&c.name));
    }
    if !any {
        bail!("--case {p}: no case of the sets asked matches it");
    }
    Ok(Box::new(move |name| pattern.matches(name)))
}

/// `ask`'s files by extension.
fn ask_files(kind: &kinds::Kind, args: &[OsString]) -> Result<kinds::Files> {
    let mut files = BTreeMap::new();
    for arg in args {
        let bytes = arg.as_bytes();
        let split = bytes.iter().position(|&b| b == b'=');
        let (ext, path) = match split {
            Some(at) if kind.inputs.iter().any(|i| i.ext.as_bytes() == &bytes[..at]) => {
                (String::from_utf8_lossy(&bytes[..at]).into_owned(), Path::new(OsStr::from_bytes(&bytes[at + 1..])))
            }
            _ => {
                let path = Path::new(arg);
                (path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_string(), path)
            }
        };
        if !kind.inputs.iter().any(|i| i.ext == ext) {
            bail!("{} takes no .{ext} file ({})", kind.name, arg.display());
        }
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        if files.insert(ext.clone(), bytes).is_some() {
            bail!("two .{ext} files");
        }
    }
    Ok(files)
}

fn kinds_list(out: &mut dyn Write) -> Result<()> {
    for kind in kinds::KINDS {
        let inputs: Vec<String> = kind
            .inputs
            .iter()
            .map(|i| if i.required { format!(".{}", i.ext) } else { format!("[.{}]", i.ext) })
            .collect();
        writeln!(out, "{}  {}", kind.name, inputs.join(" "))?;
        for input in kind.inputs {
            writeln!(out, "    .{}: {}", input.ext, input.about)?;
        }
        writeln!(out, "    answer: {}", kind.answer)?;
    }
    Ok(())
}

/// The stack the tool runs on: room for the readings that recurse (a
/// saved object, a form's fields) to their depth, 1,000, many times over.
pub const STACK: usize = 64 << 20;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let ran = std::thread::Builder::new().name("pdfium-oracle".into()).stack_size(STACK).spawn(move || run(cli));
    let ran = match ran {
        Ok(thread) => thread.join().unwrap_or_else(|_| Err(anyhow::anyhow!("the tool's thread panicked"))),
        Err(e) => Err(e).context("starting the tool's thread"),
    };
    match ran {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            let _ = std::io::stdout().flush();
            eprintln!("pdfium-oracle: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// The commands that read no config.
fn run_alone(command: &Command, out: &mut dyn Write) -> Result<Option<bool>> {
    match command {
        Command::Kinds => {
            kinds_list(out)?;
            Ok(Some(true))
        }
        Command::Num => {
            let mut out = std::io::BufWriter::new(out);
            for line in std::io::stdin().lines() {
                let bits = u64::from_str_radix(line?.trim(), 16)?;
                writeln!(out, "{}", fmt::num(f64::from_bits(bits)))?;
            }
            Ok(Some(true))
        }
        Command::Compat { lib, include, baseline } => {
            if let Some(dir) = baseline {
                write!(out, "{}", compat::baseline(dir)?)?;
                return Ok(Some(true));
            }
            let lib = lib.as_ref().context("compat: name a library")?;
            let report = compat::check(lib, include.as_deref())?;
            for line in &report.wrong {
                writeln!(out, "{line}")?;
            }
            let declarations = match include {
                Some(_) => format!("{} declarations checked", report.declarations),
                None => "no headers: declarations not checked".into(),
            };
            let verdict = if report.passed() { "compatible" } else { "refused" };
            writeln!(out, "{}: {verdict}: {} symbols checked, {declarations}", lib.display(), report.symbols)?;
            Ok(Some(report.passed()))
        }
        _ => Ok(None),
    }
}

/// The command run: whether it passed.
fn run(cli: Cli) -> Result<bool> {
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    if let Some(passed) = run_alone(&cli.command, &mut out)? {
        return Ok(passed);
    }
    let loaded = match &cli.config {
        Some(path) if !path.is_file() => bail!("no config at {}", path.display()),
        Some(path) => Loaded::load(path)?,
        None => Loaded::load(Path::new("pdfium-oracle.toml"))?,
    };
    let bound = &cli.bound;
    match cli.command {
        Command::Run { lib, sets: s, case } => {
            let chosen = sets(&loaded, &s)?;
            let only = case_filter(&case, &chosen)?;
            let (lib, _) = bind(bound, &loaded, &lib)?;
            warn_other_tool(&loaded);
            for (set, _) in &chosen {
                set::run(&lib, set, &only, &mut out)?;
            }
            Ok(true)
        }
        Command::Check { lib, sets: s, case } => {
            let chosen = sets(&loaded, &s)?;
            let only = case_filter(&case, &chosen)?;
            let (lib, build) = bind(bound, &loaded, &lib)?;
            warn_other_tool(&loaded);
            let mut failed = 0;
            for (set, _) in &chosen {
                failed += set::check(&lib, set, build.as_deref(), &only, case.is_some(), &mut out)?.0;
            }
            Ok(failed == 0)
        }
        Command::Record { lib, sets: s } => {
            let chosen = sets(&loaded, &s)?;
            if !names_build(bound, &lib) {
                bail!("record: --lib and $PDFIUM_ORACLE_LIB name no build: --build N says which build the library is");
            }
            if let Some(tool) = other_tool(&loaded) {
                bail!(
                    "record: pdfium-oracle.lock names pdfium-oracle {tool}, and this is {}: the answers would be another \
                     version's (install {tool}, or change the lock's tool where the records move to this version)",
                    env!("CARGO_PKG_VERSION")
                );
            }
            let (lib, build) = bind(bound, &loaded, &lib)?;
            let Some(build) = build else { bail!("record: --build names the build the answers are PDFium's at") };
            for (set, _) in &chosen {
                set::record(&lib, set, &build, &mut out)?;
            }
            Ok(true)
        }
        Command::Ask { lib, kind, files } => {
            let Some(k) = kinds::find(&kind) else { bail!("unknown kind {kind:?} (pdfium-oracle kinds lists them)") };
            let files = ask_files(k, &files)?;
            let (lib, _) = bind(bound, &loaded, &lib)?;
            writeln!(out, "{}", kinds::answer(&lib, &kind, &files)?)?;
            Ok(true)
        }
        Command::CmykLut { lib, print, table } => {
            let table = match (&table, &loaded.config) {
                (Some(t), _) => Some((t.clone(), t.display().to_string())),
                (None, Some(c)) => c.cmyk_lut.as_ref().map(|t| (loaded.at(&t.table), t.table.display().to_string())),
                (None, None) => None,
            };
            if !print && table.is_none() {
                bail!("cmyk-lut: no table: name one with --table, or in the config's [cmyk-lut]");
            }
            let (lib, _) = bind(bound, &loaded, &lib)?;
            match table {
                Some((path, shown)) if !print => cmyk::check(&lib, &path, &shown, &mut out)?,
                _ => cmyk::print(&lib, &mut out)?,
            }
            Ok(true)
        }
        Command::Cases { sets: s, write } => {
            let chosen = sets(&loaded, &s)?;
            let mut failed = 0;
            for (set, generator) in &chosen {
                if write {
                    cases::write(&loaded, set, generator, &mut out)?;
                } else {
                    failed += cases::compare(&loaded, set, generator, &mut out)?;
                }
            }
            if !write && loaded.config.is_some() && loaded.lock.is_some() {
                failed += pins_report(&loaded, &mut out)?;
            }
            Ok(failed == 0)
        }
        Command::Pins => Ok(pins_report(&loaded, &mut out)? == 0),
        Command::Fetch { build, latest, list, count, cache: c } => {
            let cache = cache(&loaded, &c);
            if list {
                for line in cache.list(count as usize)? {
                    writeln!(out, "{line}")?;
                }
                return Ok(true);
            }
            let build = match (build, latest) {
                (Some(b), _) => b,
                (None, true) => cache.latest()?,
                (None, false) => {
                    loaded.lock().context("no build named (--build or --latest), and no lock")?.build.clone()
                }
            };
            let found = cache.ensure(&build, c.allow_unverified)?;
            let v = &found.verified;
            eprintln!("chromium/{build}: {} of {}", v.archive, v.repository);
            for line in &v.checked {
                eprintln!("  {line}");
            }
            if let Some(compat) = &v.compat {
                eprintln!(
                    "  compatible: {} symbols exported, {} declarations as the baseline's",
                    compat.symbols, compat.declarations
                );
            }
            writeln!(out, "{}", found.lib.display())?;
            Ok(true)
        }
        Command::Binding { lib } => {
            let r = binding(bound, &loaded, &lib)?;
            writeln!(out, "lib {}", r.lib.display())?;
            writeln!(out, "sha256 {}", r.sha256)?;
            writeln!(out, "headers {}", r.headers.display())?;
            writeln!(out, "build {}", r.build.as_deref().unwrap_or("-"))?;
            let mut names: Vec<String> = std::env::vars_os().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
            names.sort();
            writeln!(out, "env {}", names.join(" "))?;
            Ok(true)
        }
        Command::Kinds | Command::Num | Command::Compat { .. } => unreachable!("run alone"),
    }
}

/// The pin check's report: each pin not as the lock's, and a line that
/// sums it up. How many were wrong.
fn pins_report(loaded: &Loaded, out: &mut dyn Write) -> Result<usize> {
    let build = &loaded.lock()?.build;
    let (wrong, files) = pins::check(loaded, &all_sets(loaded)?, build)?;
    for line in &wrong {
        writeln!(out, "{line}")?;
    }
    if wrong.is_empty() {
        writeln!(out, "pins: {files} files read, every pin chromium/{build}")?;
    } else {
        writeln!(out, "pins: {files} files read, {} not as the pin, chromium/{build}", wrong.len())?;
    }
    Ok(wrong.len())
}
