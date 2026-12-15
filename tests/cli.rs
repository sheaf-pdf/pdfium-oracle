//! The tool as a consumer runs it. The live tests ask the oracle's own set
//! (tests/set: cases of every kind, copied with their answers from
//! pdf-lint's and ccitt's sets) of the pinned PDFium, where it is fetched
//! (`just pdfium`) or `$PDFIUM_ORACLE_LIB` names a library a build fetched
//! there has, and are skipped where neither is; the others need no
//! library.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const TOOL: &str = env!("CARGO_BIN_EXE_pdfium-oracle");

fn here() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The pinned build, as the repository's lock names it.
fn pinned() -> String {
    let lock = std::fs::read_to_string(here().join("pdfium-oracle.lock")).unwrap();
    let line = lock.lines().find(|l| l.starts_with("build = ")).unwrap();
    line.trim_start_matches("build = ").trim_matches('"').to_string()
}

/// The library the live tests bind, if there is one.
fn library() -> Option<PathBuf> {
    if let Some(lib) = std::env::var_os("PDFIUM_ORACLE_LIB") {
        return Some(PathBuf::from(lib));
    }
    let lib = here().join(format!("target/pdfium-{}/lib/libpdfium.so", pinned()));
    if lib.is_file() {
        Some(lib)
    } else {
        eprintln!("skipped: no PDFium at {} (`just pdfium` fetches it)", lib.display());
        None
    }
}

fn tool(args: &[&str]) -> Output {
    Command::new(TOOL).args(args).current_dir(here()).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn the_own_set_answers_byte_for_byte_as_recorded() {
    let Some(lib) = library() else { return };
    let lib = lib.to_str().unwrap();
    let out = tool(&["run", "--lib", lib]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let recorded = std::fs::read_to_string(here().join(format!("tests/set/chromium-{}.txt", pinned()))).unwrap();
    let keep = |t: &str| t.lines().filter(|l| !l.starts_with('#')).map(String::from).collect::<Vec<_>>();
    let (now, was) = (keep(&text(&out.stdout)), keep(&recorded));
    assert_eq!(now.len(), was.len());
    for (now, was) in now.iter().zip(&was) {
        assert_eq!(now, was);
    }
    let out = tool(&["check", "--lib", lib, "--build", &pinned()]);
    assert!(out.status.success(), "{}{}", text(&out.stdout), text(&out.stderr));
    let tsv = std::fs::read_to_string(here().join("tests/set/cases.tsv")).unwrap();
    let cases = tsv.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).count();
    assert_eq!(cases, was.len());
    let said = format!("tests/set: {cases} cases, 0 answered otherwise than recorded");
    assert!(text(&out.stdout).contains(&said), "{}", text(&out.stdout));
}

#[test]
fn ask_answers_one_question() {
    let Some(lib) = library() else { return };
    let lib = lib.to_str().unwrap();
    let cases = here().join("tests/set/cases");
    let obj = format!("obj={}", cases.join("mediabox-by-reference.obj").display());
    let objects = format!("objects={}", cases.join("mediabox-by-reference.objects").display());
    let out = tool(&["ask", "--lib", lib, "mediabox", &obj, &objects]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let recorded = std::fs::read_to_string(here().join("tests/set/chromium-8152.txt")).unwrap();
    let line = recorded.lines().find(|l| l.starts_with("mediabox-by-reference\t")).unwrap();
    assert_eq!(text(&out.stdout), format!("{}\n", &line["mediabox-by-reference\t".len()..]));
    // A path's extension names its input; one a kind doesn't take is refused.
    let pdf = cases.join("pages-plain.pdf");
    let out = tool(&["ask", "--lib", lib, "pages", pdf.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let out = tool(&["ask", "--lib", lib, "mediabox", pdf.to_str().unwrap()]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("mediabox takes no .pdf file"));
}

/// A token for gh in the environment: the tool runs itself again without
/// it before it binds PDFium, and answers as it would.
#[test]
fn a_token_in_the_environment_changes_no_answer() {
    let Some(lib) = library() else { return };
    let out = Command::new(TOOL)
        .args(["check", "--lib", lib.to_str().unwrap()])
        .env("GH_TOKEN", "not-a-token")
        .env("GITHUB_TOKEN", "not-a-token")
        .current_dir(here())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
}

/// The process that binds PDFium has the allowlisted environment alone:
/// every token, credential and setting the caller holds is left behind.
#[test]
fn the_binding_process_has_the_allowlist_alone() {
    let Some(_) = library() else { return };
    let out = Command::new(TOOL)
        .arg("binding")
        .env("GH_TOKEN", "x")
        .env("GITHUB_TOKEN", "x")
        .env("GH_ENTERPRISE_TOKEN", "x")
        .env("GITHUB_ENTERPRISE_TOKEN", "x")
        .env("AWS_SECRET_ACCESS_KEY", "x")
        .env("PYTHONPATH", "x")
        .env("LC_ALL", "C")
        .env("PDFIUM_ORACLE_X", "x")
        .current_dir(here())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let report = text(&out.stdout);
    let env = report.lines().find_map(|l| l.strip_prefix("env ")).unwrap();
    for name in env.split(' ') {
        let allowed = ["PATH", "HOME", "TMPDIR", "LANG", "TERM"].contains(&name)
            || name.starts_with("LC_")
            || name.starts_with("PDFIUM_ORACLE_");
        assert!(allowed, "{name} reached the binding process");
    }
    assert!(env.split(' ').any(|n| n == "LC_ALL") && env.split(' ').any(|n| n == "PDFIUM_ORACLE_X"), "{env}");
}

/// A library named bare (`--lib libpdfium.so`) is the file of that name in
/// the working folder, by its absolute path: what is checked is what is
/// loaded, not what the loader's search finds.
#[test]
fn a_bare_library_name_is_the_file_named() {
    let Some(lib) = library() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(&lib, dir.path().join("libpdfium.so")).unwrap();
    let config = here().join("pdfium-oracle.toml");
    let out = Command::new(TOOL)
        .args(["--config", config.to_str().unwrap(), "binding", "--lib", "libpdfium.so"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let report = text(&out.stdout);
    let at = std::fs::canonicalize(dir.path().join("libpdfium.so")).unwrap();
    assert!(report.starts_with(&format!("lib {}\n", at.display())), "{report}");
    // Its headers are the cached build's whose library it is.
    let headers = std::fs::canonicalize(lib.parent().unwrap().join("../include")).unwrap();
    assert!(report.contains(&format!("headers {}\n", headers.display())), "{report}");
}

/// The run that binds checks the library itself, just before it loads it:
/// a library that isn't what was checked before the tool ran again is
/// refused.
#[test]
fn a_check_made_before_the_tool_ran_again_is_not_trusted() {
    let Some(lib) = library() else { return };
    let headers = lib.parent().unwrap().join("../include");
    let bound = |sha: &str, env: bool| {
        let mut c = Command::new(TOOL);
        c.args(["--bound-lib", lib.to_str().unwrap(), "--bound-sha256", sha, "--bound-headers"])
            .arg(&headers)
            .args(["run", "--case", "one-page"])
            .current_dir(here());
        if !env {
            c.env_clear().env("PATH", std::env::var_os("PATH").unwrap());
        }
        c.output().unwrap()
    };
    let out = bound(&"0".repeat(64), false);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("its SHA-256 is now"), "{}", text(&out.stderr));
    // The arguments are the tool's own, for a run with the allowlist alone.
    let out = Command::new(TOOL)
        .args(["--bound-lib", lib.to_str().unwrap(), "--bound-sha256", "x", "--bound-headers", "x", "run"])
        .env("GH_TOKEN", "x")
        .current_dir(here())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("--bound-lib is the tool's own"), "{}", text(&out.stderr));
}

/// An adopted folder: the locked build's folder there with no record (a
/// copy fetched by another tool), adopted where its library is the lock's,
/// with no network; refused, and left as it is, where it isn't.
#[test]
fn a_build_folder_with_no_record_is_adopted_by_its_library() {
    let Some(lib) = library() else { return };
    let from = lib.parent().unwrap().parent().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let build = cache.path().join(format!("pdfium-{}", pinned()));
    for sub in ["lib", "include", "include/cpp"] {
        std::fs::create_dir_all(build.join(sub)).unwrap();
        for entry in std::fs::read_dir(from.join(sub)).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                std::fs::copy(entry.path(), build.join(sub).join(entry.file_name())).unwrap();
            }
        }
    }
    let fetch = || tool(&["fetch", "--cache", cache.path().to_str().unwrap()]);
    let out = fetch();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("adopted as chromium/"), "{}", text(&out.stderr));
    assert!(build.join(".verified").is_file());
    let out = fetch();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!text(&out.stderr).contains("adopted as"), "{}", text(&out.stderr));
    let mut bytes = std::fs::read(build.join("lib/libpdfium.so")).unwrap();
    bytes.push(0);
    std::fs::write(build.join("lib/libpdfium.so"), &bytes).unwrap();
    let out = fetch();
    assert!(!out.status.success());
    let e = text(&out.stderr);
    assert!(e.contains("isn't the locked build") && e.contains("move it aside"), "{e}");
    assert_eq!(std::fs::read(build.join("lib/libpdfium.so")).unwrap(), bytes);
}

#[test]
fn the_cmyk_grid_is_pdfiums() {
    let Some(lib) = library() else { return };
    let lib = lib.to_str().unwrap();
    let out = tool(&["cmyk-lut", "--print", "--lib", lib]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let table = text(&out.stdout);
    let entries: Vec<String> = table.split('[').skip(1).map(|e| e.split(']').next().unwrap().to_string()).collect();
    assert_eq!(entries.len(), 6561);
    // White, K at 1 alone, C and M at 1, the middle, and all four at 1.
    assert_eq!(entries[0], "255, 255, 255");
    assert_eq!(entries[8], "35, 31, 32");
    assert_eq!(entries[80], "25, 26, 0");
    assert_eq!(entries[3280], "82, 74, 71");
    assert_eq!(entries[6560], "0, 0, 0");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cmyk_lut.rs");
    std::fs::write(&path, &table).unwrap();
    let out = tool(&["cmyk-lut", "--lib", lib, "--table", path.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).ends_with(": 6561 grid entries match PDFium exactly\n"));
    std::fs::write(&path, table.replacen("[255, 255, 255]", "[255, 255, 254]", 1)).unwrap();
    let out = tool(&["cmyk-lut", "--lib", lib, "--table", path.to_str().unwrap()]);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr)
            .contains("1 grid entries differ (first at 0: rust=[255, 255, 254] vs pdfium=[255, 255, 255])")
    );
}

#[test]
fn kinds_lists_every_kind() {
    let out = tool(&["kinds"]);
    assert!(out.status.success());
    let names: Vec<String> = text(&out.stdout)
        .lines()
        .filter(|l| !l.starts_with(' '))
        .map(|l| l.split(' ').next().unwrap().into())
        .collect();
    assert_eq!(names.len(), 34);
    for kind in ["content", "mediabox", "avail", "fonts-boxes", "forms-press", "viewer", "fax"] {
        assert!(names.iter().any(|n| n == kind), "{kind}");
    }
    // Each kind the own set has a case of.
    let tsv = std::fs::read_to_string(here().join("tests/set/cases.tsv")).unwrap();
    for name in &names {
        assert!(tsv.lines().any(|l| l.split('\t').nth(1) == Some(name)), "no case of {name}");
    }
}

#[test]
fn the_repository_pins_its_build() {
    let out = tool(&["pins"]);
    assert!(out.status.success(), "{}{}", text(&out.stdout), text(&out.stderr));
}

/// A library without PDFium's symbols is refused, each missing one named.
#[test]
fn a_library_without_the_symbols_is_refused() {
    let out = tool(&["compat", TOOL]);
    assert!(!out.status.success());
    let report = text(&out.stdout);
    assert!(report.contains("FPDF_InitLibrary: not exported, where pdfium-render binds it"));
    assert!(report.ends_with("refused: 462 symbols checked, no headers: declarations not checked\n"));
    // A library that isn't a verified cached build's binds only with its
    // headers named, and then only where it passes.
    let out = tool(&["run", "--lib", TOOL]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("isn't the library of a build verified in"), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("no --headers names its headers"), "{}", text(&out.stderr));
    let headers = tempfile::tempdir().unwrap();
    std::fs::write(headers.path().join("fpdfview.h"), "#define FPDF_CALLCONV\n").unwrap();
    let out = tool(&["run", "--lib", TOOL, "--headers", headers.path().to_str().unwrap()]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("is refused"), "{}", text(&out.stderr));
}

/// Headers that declare the calling convention otherwise (or any other
/// macro or constant the tool relies on) are refused.
#[test]
fn headers_with_another_calling_convention_are_refused() {
    let Some(lib) = library() else { return };
    let include = lib.parent().unwrap().join("../include");
    let dir = tempfile::tempdir().unwrap();
    for entry in std::fs::read_dir(&include).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            std::fs::copy(entry.path(), dir.path().join(entry.file_name())).unwrap();
        }
    }
    let compat = |include: &Path| tool(&["compat", lib.to_str().unwrap(), "--include", include.to_str().unwrap()]);
    let out = compat(dir.path());
    assert!(out.status.success(), "{}{}", text(&out.stdout), text(&out.stderr));
    let view = dir.path().join("fpdfview.h");
    let text_was = std::fs::read_to_string(&view).unwrap();
    std::fs::write(
        &view,
        text_was.replace("#define FPDF_CALLCONV\n", "#define FPDF_CALLCONV __attribute__((ms_abi))\n"),
    )
    .unwrap();
    let out = compat(dir.path());
    assert!(!out.status.success());
    assert!(text(&out.stdout).contains("FPDF_CALLCONV"), "{}", text(&out.stdout));
    std::fs::write(&view, &text_was).unwrap();
    let avail = dir.path().join("fpdf_dataavail.h");
    let avail_was = std::fs::read_to_string(&avail).unwrap();
    std::fs::write(&avail, avail_was.replace("#define PDF_DATA_AVAIL 1", "#define PDF_DATA_AVAIL 2")).unwrap();
    let out = compat(dir.path());
    assert!(!out.status.success());
    assert!(text(&out.stdout).contains("PDF_DATA_AVAIL"), "{}", text(&out.stdout));
}

/// What a command can't do is said before PDFium is bound.
#[test]
fn a_command_that_cant_succeed_fails_first() {
    let out = tool(&["record", "--lib", TOOL]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("--build N says which build the library is"), "{}", text(&out.stderr));
    let out = tool(&["check", "--lib", TOOL, "--case", "no-such-case-*"]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("--case no-such-case-*: no case of the sets asked matches it"));
    let out = tool(&["check", "--lib", TOOL, "--set", "no-such-set"]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("--set no-such-set: no set's path is it"), "{}", text(&out.stderr));
}

/// `kinds` and `compat` read no config: one that doesn't read changes
/// nothing.
#[test]
fn kinds_and_compat_read_no_config() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("pdfium-oracle.toml"), "not = [valid").unwrap();
    let out = Command::new(TOOL).arg("kinds").current_dir(dir.path()).output().unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let out = Command::new(TOOL).args(["compat", TOOL]).current_dir(dir.path()).output().unwrap();
    assert!(text(&out.stdout).contains("refused"), "{}", text(&out.stderr));
    let out = Command::new(TOOL).arg("pins").current_dir(dir.path()).output().unwrap();
    assert!(!out.status.success());
}

/// A config's paths stay under its root.
#[test]
fn a_config_path_outside_its_root_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("pdfium-oracle.toml");
    for (toml, said) in [
        ("[[set]]\npath = \"../elsewhere\"\n", "a path with `..`"),
        ("[[set]]\npath = \"/tmp\"\n", "an absolute path"),
        ("[pins]\ncheck = [\"../**/*.rs\"]\n", "a path with `..`"),
    ] {
        std::fs::write(&config, toml).unwrap();
        let out = tool(&["--config", config.to_str().unwrap(), "pins"]);
        assert!(!out.status.success());
        assert!(text(&out.stderr).contains(said), "{toml}: {}", text(&out.stderr));
    }
    // A set's folder that is a link out of the root is refused too.
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("set")).unwrap();
    std::fs::write(&config, "[[set]]\npath = \"set\"\n").unwrap();
    let out = tool(&["--config", config.to_str().unwrap(), "cases"]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("outside"), "{}", text(&out.stderr));
}

/// A set written by a command: what it writes held to the set, its
/// names held unique.
#[test]
fn a_command_generator_is_held_to_its_set() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let set = root.join("set");
    std::fs::create_dir_all(set.join("cases")).unwrap();
    std::fs::write(set.join("cases/a.word"), "1").unwrap();
    std::fs::write(set.join("cases.tsv"), "# name\tkind\tfiles\na\tnumber\ta.word\n").unwrap();
    let write = |tsv: &str| {
        format!(
            "[[set]]\npath = \"set\"\ngenerator = [\"sh\", \"-c\", \"mkdir -p $0/cases && printf 1 > $0/cases/a.word && \
             printf '{tsv}' > $0/cases.tsv\"]\n"
        )
    };
    let config = root.join("pdfium-oracle.toml");
    std::fs::write(&config, write("# name\\\\tkind\\\\tfiles\\\\na\\\\tnumber\\\\ta.word\\\\n")).unwrap();
    let cases = |config: &Path| tool(&["--config", config.to_str().unwrap(), "cases"]);
    let out = cases(&config);
    assert!(out.status.success(), "{}{}", text(&out.stdout), text(&out.stderr));
    assert_eq!(text(&out.stdout), "set: 1 cases, as cases.py writes them\n");
    std::fs::write(set.join("cases/a.word"), "2").unwrap();
    let out = cases(&config);
    assert!(!out.status.success());
    assert_eq!(
        text(&out.stdout),
        "set: cases/a.word isn't what cases.py writes\nset: 1 files not as cases.py writes them\n"
    );
    let out = tool(&["--config", config.to_str().unwrap(), "cases", "--write"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(std::fs::read(set.join("cases/a.word")).unwrap(), b"1");
    // With a lock and a pin, the pin check's line follows.
    std::fs::copy(here().join("pdfium-oracle.lock"), root.join("pdfium-oracle.lock")).unwrap();
    std::fs::write(set.join(format!("chromium-{}.txt", pinned())), "a\t1\n").unwrap();
    let claim = format!("as of {}/{}", "chromium", pinned());
    std::fs::write(root.join("README.md"), format!("PDFium {claim}.\n")).unwrap();
    let pinned_config = format!("{}[pins]\ncheck = [\"*.md\"]\n", std::fs::read_to_string(&config).unwrap());
    std::fs::write(&config, pinned_config).unwrap();
    let out = cases(&config);
    assert!(out.status.success(), "{}{}", text(&out.stdout), text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        format!("set: 1 cases, as cases.py writes them\npins: 1 files read, every pin chromium/{}\n", pinned())
    );
    // A cases/ that is a link is refused, and what it links to kept.
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("kept.word"), "kept").unwrap();
    std::fs::rename(set.join("cases"), root.join("cases-was")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), set.join("cases")).unwrap();
    let out = tool(&["--config", config.to_str().unwrap(), "cases", "--write"]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("is a link: nothing was written"), "{}", text(&out.stderr));
    assert_eq!(std::fs::read(elsewhere.path().join("kept.word")).unwrap(), b"kept");
    std::fs::remove_file(set.join("cases")).unwrap();
    std::fs::rename(root.join("cases-was"), set.join("cases")).unwrap();
    // As is a cases/ holding anything but regular files.
    std::fs::create_dir(set.join("cases/sub")).unwrap();
    let out = tool(&["--config", config.to_str().unwrap(), "cases", "--write"]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("isn't a regular file: nothing was written"), "{}", text(&out.stderr));
    assert!(set.join("cases/a.word").is_file());
    std::fs::remove_dir(set.join("cases/sub")).unwrap();
    std::fs::write(&config, write("x\\\\tnumber\\\\ta.word\\\\nX\\\\tnumber\\\\ta.word\\\\n")).unwrap();
    let out = cases(&config);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("set: two cases' names alike but for case"), "{}", text(&out.stderr));
}

/// A generator runs with the allowlisted environment alone.
#[test]
fn a_generator_has_the_allowlist_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("set/cases")).unwrap();
    std::fs::write(
        root.join("pdfium-oracle.toml"),
        "[[set]]\npath = \"set\"\ngenerator = [\"sh\", \"-c\", \"mkdir -p $0/cases && env > $0/cases/env.word && \
         printf 'env\\\\tnumber\\\\tenv.word\\\\n' > $0/cases.tsv\"]\n",
    )
    .unwrap();
    let out = Command::new(TOOL)
        .args(["cases", "--write"])
        .env("GH_ENTERPRISE_TOKEN", "x")
        .env("GH_TOKEN", "x")
        .env("PDFIUM_ORACLE_X", "kept")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let env = std::fs::read_to_string(root.join("set/cases/env.word")).unwrap();
    assert!(!env.contains("TOKEN"), "{env}");
    assert!(env.contains("PDFIUM_ORACLE_X=kept"), "{env}");
}

/// `record` refuses to write answers with another version than the one the
/// lock names, before it binds anything.
#[test]
fn record_refuses_another_version_than_the_locks() {
    let dir = tempfile::tempdir().unwrap();
    let set = dir.path().join("tests/set");
    std::fs::create_dir_all(set.join("cases")).unwrap();
    std::fs::write(set.join("cases.tsv"), "").unwrap();
    std::fs::write(dir.path().join("pdfium-oracle.toml"), "[[set]]\npath = \"tests/set\"\ngenerator = \"none\"\n")
        .unwrap();
    let lock = std::fs::read_to_string(here().join("pdfium-oracle.lock")).unwrap();
    let other = lock.replace(&format!("tool = \"{}\"", env!("CARGO_PKG_VERSION")), "tool = \"9.9.9\"");
    assert_ne!(lock, other);
    std::fs::write(dir.path().join("pdfium-oracle.lock"), other).unwrap();
    let out = Command::new(TOOL).args(["record", "--build", "8152"]).current_dir(dir.path()).output().unwrap();
    assert!(!out.status.success());
    let err = text(&out.stderr);
    assert!(err.contains("names pdfium-oracle 9.9.9"), "{err}");
    assert!(!dir.path().join("target").exists(), "nothing fetched or bound");
}
