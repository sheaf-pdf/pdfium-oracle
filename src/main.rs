//! pdfium-oracle: PDFium as an oracle. Each case of a set is asked of a
//! PDFium library, its answer one line, and held to the answer recorded at
//! a pinned build. See README.md.

mod ap;
mod cases;
mod cmyk;
mod compat;
mod config;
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
use std::io::Write;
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
    #[command(subcommand)]
    command: Command,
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
    /// Answer one question: a kind and its files, each `EXT=PATH` or a path
    /// whose extension is its input's.
    Ask {
        #[command(flatten)]
        lib: LibArgs,
        kind: String,
        #[arg(required = true)]
        files: Vec<String>,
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
        /// How many releases --list lists.
        #[arg(long, default_value_t = 15, requires = "list")]
        count: usize,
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
        /// Its headers: the library's ../../include by default.
        #[arg(long)]
        include: Option<PathBuf>,
        /// Print the baseline for the headers in this folder.
        #[arg(long, conflicts_with = "lib")]
        baseline: Option<PathBuf>,
    },
    /// `num` against Python's `%.9g` (tools/numcheck.py): each line of
    /// stdin a double's bits in hex, each line out its `num`.
    #[command(hide = true)]
    Num,
}

/// Which library a command binds: `--lib`, else `--build`/`--latest`
/// (fetched if it isn't), else `$PDFIUM_ORACLE_LIB`, else the lock's build.
#[derive(Args)]
struct LibArgs {
    /// The PDFium library to bind.
    #[arg(long)]
    lib: Option<PathBuf>,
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
    /// Fetch a build whose release gives no SHA-256 digest.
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
    only: Vec<String>,
}

fn cache<'a>(loaded: &'a Loaded, args: &CacheArgs) -> Cache<'a> {
    let root = args.cache.clone().unwrap_or_else(|| loaded.root.join("target"));
    Cache { root, lock: loaded.lock.as_ref() }
}

/// The tokens gh reads, which never reach a process that binds PDFium.
const TOKENS: [&str; 2] = ["GH_TOKEN", "GITHUB_TOKEN"];
/// The build `--latest` came to, kept across the re-execution.
const LATEST: &str = "PDFIUM_ORACLE_LATEST";

/// The process run again without the tokens gh reads, where any is set,
/// before it binds PDFium; `latest`, the build `--latest` came to.
fn drop_tokens(latest: Option<&str>) -> Result<()> {
    if TOKENS.iter().all(|t| std::env::var_os(t).is_none()) {
        return Ok(());
    }
    let exe = std::env::current_exe().context("finding the tool's own path")?;
    let mut command = std::process::Command::new(exe);
    command.args(std::env::args_os().skip(1));
    for t in TOKENS {
        command.env_remove(t);
    }
    if let Some(build) = latest {
        command.env(LATEST, build);
    }
    use std::os::unix::process::CommandExt;
    let error = command.exec();
    Err(error).context("running the tool again without GH_TOKEN and GITHUB_TOKEN")
}

/// A library named by path, checked as one the tool can bind: its symbols,
/// and its headers where they sit beside it (`../../include`).
fn check_named(lib: &Path) -> Result<()> {
    let include = lib.parent().and_then(Path::parent).map(|d| d.join("include")).filter(|d| d.is_dir());
    let report = compat::check(lib, include.as_deref())?;
    if !report.passed() {
        bail!(
            "{} is refused: it isn't the PDFium pdfium-render's pdfium_8125 bindings and this tool were made for, \
             and binding it would call it with the wrong ABI.\n{}",
            lib.display(),
            report.wrong.join("\n")
        );
    }
    Ok(())
}

/// The library a command binds, bound, and the build it is where that's
/// known.
fn bind(loaded: &Loaded, args: &LibArgs) -> Result<(pdfium::Lib, Option<String>)> {
    let cache = cache(loaded, &args.cache);
    let mut latest = None;
    let (path, build) = if let Some(lib) = &args.lib {
        check_named(lib)?;
        (lib.clone(), args.build.clone())
    } else if args.build.is_some() || args.latest {
        let build = match &args.build {
            Some(b) => b.clone(),
            None => {
                let b = match std::env::var(LATEST) {
                    Ok(b) => b,
                    Err(_) => cache.latest()?,
                };
                latest = Some(b.clone());
                b
            }
        };
        let (path, _) = cache.ensure(&build, args.cache.allow_unverified)?;
        (path, Some(build))
    } else if let Some(lib) = std::env::var_os("PDFIUM_ORACLE_LIB") {
        let lib = PathBuf::from(lib);
        check_named(&lib)?;
        (lib, None)
    } else {
        let lock = loaded.lock().context("no library named (--lib, --build, --latest or $PDFIUM_ORACLE_LIB)")?;
        let (path, _) = cache.ensure(&lock.build, false)?;
        (path, Some(lock.build.clone()))
    };
    drop_tokens(latest.as_deref())?;
    Ok((pdfium::Lib::load(&path)?, build))
}

/// The sets a command takes: the folders given, else the config's, each
/// with its generator.
fn sets(loaded: &Loaded, args: &SetArgs) -> Result<Vec<(Set, Generator)>> {
    let chosen = |name: &str| {
        args.only.is_empty()
            || args.only.iter().any(|o| name == o || Path::new(name).components().any(|c| c.as_os_str() == o.as_str()))
    };
    let mut out = Vec::new();
    if !args.sets.is_empty() {
        for folder in &args.sets {
            let name = folder.display().to_string();
            if chosen(&name) {
                out.push((Set { folder: folder.clone(), name }, Generator::Python));
            }
        }
    } else {
        for set in &loaded.config()?.sets {
            let name = set.path.display().to_string();
            if chosen(&name) {
                out.push((Set { folder: loaded.at(&set.path), name }, set.generator.clone()));
            }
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

fn case_filter(case: &Option<String>) -> Result<CaseFilter> {
    Ok(match case {
        None => Box::new(|_| true),
        Some(p) => {
            let pattern = glob::Pattern::new(p).with_context(|| format!("the glob {p}"))?;
            Box::new(move |name| pattern.matches(name))
        }
    })
}

/// `ask`'s files by extension.
fn ask_files(kind: &kinds::Kind, args: &[String]) -> Result<kinds::Files> {
    let mut files = BTreeMap::new();
    for arg in args {
        let (ext, path) = match arg.split_once('=') {
            Some((ext, path)) if kind.inputs.iter().any(|i| i.ext == ext) => (ext.to_string(), path),
            _ => {
                let ext = Path::new(arg).extension().and_then(|e| e.to_str()).unwrap_or_default();
                (ext.to_string(), arg.as_str())
            }
        };
        if !kind.inputs.iter().any(|i| i.ext == ext) {
            bail!("{} takes no .{ext} file ({arg})", kind.name);
        }
        let bytes = std::fs::read(path).with_context(|| format!("reading {path}"))?;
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            let _ = std::io::stdout().flush();
            eprintln!("pdfium-oracle: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// The command run: whether it passed.
fn run(cli: Cli) -> Result<bool> {
    let loaded = match &cli.config {
        Some(path) if !path.is_file() => bail!("no config at {}", path.display()),
        Some(path) => Loaded::load(path)?,
        None => Loaded::load(Path::new("pdfium-oracle.toml"))?,
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    match cli.command {
        Command::Run { lib, sets: s, case } => {
            let chosen = sets(&loaded, &s)?;
            let only = case_filter(&case)?;
            let (lib, _) = bind(&loaded, &lib)?;
            for (set, _) in &chosen {
                set::run(&lib, set, &only, &mut out)?;
            }
            Ok(true)
        }
        Command::Check { lib, sets: s, case } => {
            let chosen = sets(&loaded, &s)?;
            let only = case_filter(&case)?;
            let (lib, build) = bind(&loaded, &lib)?;
            let mut failed = 0;
            for (set, _) in &chosen {
                failed += set::check(&lib, set, build.as_deref(), &only, case.is_some(), &mut out)?.0;
            }
            Ok(failed == 0)
        }
        Command::Record { lib, sets: s } => {
            let chosen = sets(&loaded, &s)?;
            let (lib, build) = bind(&loaded, &lib)?;
            let Some(build) = build else { bail!("record: --build names the build the answers are PDFium's at") };
            for (set, _) in &chosen {
                set::record(&lib, set, &build, &mut out)?;
            }
            Ok(true)
        }
        Command::Ask { lib, kind, files } => {
            let Some(k) = kinds::find(&kind) else { bail!("unknown kind {kind:?} (pdfium-oracle kinds lists them)") };
            let files = ask_files(k, &files)?;
            let (lib, _) = bind(&loaded, &lib)?;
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
            let (lib, _) = bind(&loaded, &lib)?;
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
                for line in pins::check(&loaded, &all_sets(&loaded)?, &loaded.lock()?.build)?.0 {
                    writeln!(out, "{line}")?;
                    failed += 1;
                }
            }
            Ok(failed == 0)
        }
        Command::Pins => {
            let build = &loaded.lock()?.build;
            let (wrong, files) = pins::check(&loaded, &all_sets(&loaded)?, build)?;
            for line in &wrong {
                writeln!(out, "{line}")?;
            }
            if wrong.is_empty() {
                writeln!(out, "pins: {files} files read, every pin chromium/{build}")?;
            } else {
                writeln!(out, "pins: {files} files read, {} not as the pin, chromium/{build}", wrong.len())?;
            }
            Ok(wrong.is_empty())
        }
        Command::Fetch { build, latest, list, count, cache: c } => {
            let cache = cache(&loaded, &c);
            if list {
                for line in cache.list(count)? {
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
            let (path, v) = cache.ensure(&build, c.allow_unverified)?;
            eprintln!("chromium/{build}: {}, SHA-256 {} ({})", v.archive, v.archive_sha256, v.checked_against);
            eprintln!("  attestation: {}", v.attestation);
            if let Some(compat) = &v.compat {
                eprintln!(
                    "  compatible: {} symbols exported, {} declarations as the baseline's",
                    compat.symbols, compat.declarations
                );
            }
            writeln!(out, "{}", std::path::absolute(&path)?.display())?;
            Ok(true)
        }
        Command::Kinds => {
            kinds_list(&mut out)?;
            Ok(true)
        }
        Command::Num => {
            let mut out = std::io::BufWriter::new(out);
            for line in std::io::stdin().lines() {
                let bits = u64::from_str_radix(line?.trim(), 16)?;
                writeln!(out, "{}", fmt::num(f64::from_bits(bits)))?;
            }
            Ok(true)
        }
        Command::Compat { lib, include, baseline } => {
            if let Some(dir) = baseline {
                write!(out, "{}", compat::baseline(&dir)?)?;
                return Ok(true);
            }
            let lib = lib.context("compat: name a library")?;
            let include = include
                .or_else(|| lib.parent().and_then(Path::parent).map(|d| d.join("include")).filter(|d| d.is_dir()));
            let report = compat::check(&lib, include.as_deref())?;
            for line in &report.wrong {
                writeln!(out, "{line}")?;
            }
            let declarations = match &include {
                Some(_) => format!("{} declarations checked", report.declarations),
                None => "no headers: declarations not checked".into(),
            };
            let verdict = if report.passed() { "compatible" } else { "refused" };
            writeln!(out, "{}: {verdict}: {} symbols checked, {declarations}", lib.display(), report.symbols)?;
            Ok(report.passed())
        }
    }
}
