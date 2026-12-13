//! The tool as a consumer runs it. The live tests ask the oracle's own set
//! (tests/set: cases of every kind, copied with their answers from
//! pdf-lint's and ccitt's sets) of the pinned PDFium, where it is fetched
//! (`just pdfium`) or `$PDFIUM_ORACLE_LIB` names one, and are skipped where
//! neither is; the others need no library.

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
    assert!(text(&out.stdout).contains("tests/set: 63 cases, 0 answered otherwise than recorded"));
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
    assert_eq!(names.len(), 32);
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
    let out = tool(&["run", "--lib", TOOL]);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("is refused"));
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
    std::fs::write(&config, write("x\\\\tnumber\\\\ta.word\\\\nX\\\\tnumber\\\\ta.word\\\\n")).unwrap();
    let out = cases(&config);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("set: two cases' names alike but for case"), "{}", text(&out.stderr));
}
