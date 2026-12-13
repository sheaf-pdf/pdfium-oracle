# pdfium-oracle

PDFium as an oracle. A project that must read PDF files the way PDFium does
keeps sets of small test cases, each a question for PDFium ("which page
objects does this content stream make?", "what box does this glyph get?").
`pdfium-oracle` asks every case of a pinned PDFium build and records each
answer as one line. The project's own code is then held to those answers
offline, and the oracle checks the record against the live build.

It is one command-line tool at one pinned build, used by every repository
that has to match PDFium: [pdf-lint](https://github.com/sheaf-pdf/pdf-lint)'s
crates and [ccitt](https://github.com/sheaf-pdf/ccitt) among them. Answers
are recorded with PDFium as of chromium/8152, pdfium-binaries' build of that
tag. The tool binds `libpdfium` through
[pdfium-render](https://crates.io/crates/pdfium-render)'s raw bindings, and
depends on none of the code it checks.

## Install

```sh
cargo install --locked --git https://github.com/sheaf-pdf/pdfium-oracle --tag v0.1.0
```

It needs Rust 1.92 or later. `cases` runs `python3` for sets whose
generator is a `cases.py`. `fetch` runs `curl` and `tar`, and `gh` to verify
attestations where it can. Builds are fetched for Linux x86_64 alone; on
other platforms, name a library with `--lib`.

## Quick start

A consumer keeps `pdfium-oracle.toml` and `pdfium-oracle.lock` at its root
(see [examples/](examples)). Then, from that root:

```console
$ pdfium-oracle fetch                 # the locked build, into target/pdfium-8152/
chromium/8152: pdfium-linux-x64.tgz, SHA-256 384ab5c51882408a143a21f9c14dcd2caf1f75280ae41c554d0489b46c3dba9f (the lock's SHA-256)
  attestation: verified
  compatible: 462 symbols exported, 212 declarations as the baseline's
/home/me/project/target/pdfium-8152/lib/libpdfium.so

$ pdfium-oracle check                 # every answer against the record
crates/pdf-tokenizer/tests/pdfium: 73 cases, 0 answered otherwise than recorded
…

$ pdfium-oracle cases                 # every generator against its cases, and the pins
crates/pdf-tokenizer/tests/pdfium: 73 cases, as cases.py writes them
…
```

## Commands

Each command reads `./pdfium-oracle.toml`, or the config `--config` names,
and the lock beside it.

| Command | What it does |
|---|---|
| `run` | Prints each case's answer: `# SET`, then `name<TAB>answer` a line. |
| `check` | Holds each answer to the set's `chromium-N.txt`, word by word with numbers compared as `f32`s (pdfium.py's `words_agree`). It lists each answer that moved, each case with no recorded answer, and each recorded answer with no case. It also reports, without failing, each answer that agrees but isn't byte-identical. With a build named (`--build`, or the lock's), the record must be at that build, and a case `chromium-N.differs` lists may give the answer listed there. |
| `record` | Writes each set's answers as `chromium-N.txt`, N the build bound, in place of any other. A case `chromium-N.differs` lists keeps its answer recorded before. |
| `ask KIND FILE...` | Answers one question with no case file. Each file is `EXT=PATH`, or a path whose extension names its input. |
| `cases [--write]` | Runs each set's generator into a folder of its own, and holds what it writes to the set's `cases/` and `cases.tsv`; then runs the pin check. With `--write`, writes the cases into the set instead. Names must be unique, and unique ignoring case. |
| `pins` | Checks that every `as of chromium/N` in the files the config names agrees with the locked build, that each `named` group of files says it, and that each set is recorded at it. |
| `fetch` | Fetches a build into the cache, verifies it, and prints its library's path (see [Builds](#builds)). |
| `cmyk-lut` | Holds a Rust table of PDFium's 9x9x9x9 unprofiled DeviceCMYK grid to what PDFium draws (`--print` prints the table). |
| `kinds` | Lists every kind of question, with its input files and its answer. |
| `compat LIB` | Checks that a library is one the tool can bind (see [Compatibility](#compatibility)). |

`run`, `check` and `record` take sets' folders as arguments, or the
config's sets, chosen with `--set NAME` (a set's path, or a component of
it). `run` and `check` take `--case GLOB` to ask only the cases whose names
match.

```console
$ pdfium-oracle run --set pdf-fonts --case 'program-cff-*'
$ pdfium-oracle ask --build 8206 fonts-boxes probe.pdf
$ pdfium-oracle ask mediabox obj=box.txt objects=more.txt
$ pdfium-oracle check --latest --set pdf-tokenizer
$ pdfium-oracle record --build 8206
```

## Builds

A command that binds PDFium (`run`, `check`, `record`, `ask`, `cmyk-lut`)
takes the first of these:

1. `--lib PATH`: that library. With `--build N`, it is taken to be chromium/N.
2. `--build N` or `--latest`: that build, or the newest release, fetched into
   the cache if it isn't there.
3. `$PDFIUM_ORACLE_LIB`: that library.
4. The lock's build, fetched if it isn't there.

`check --build N` compares build N's answers with the record. That is a bump
preview: every moved answer is listed, along with the line saying the
record is at another build. `record --build N` writes `chromium-N.txt`.

`fetch [--build N | --latest]` downloads pdfium-binaries'
`pdfium-linux-x64.tgz` for the build (the lock's by default) into
`<cache>/pdfium-N/`. The cache is `target/` under the config's root, or
`--cache DIR`. The download is verified before anything in it is used:

- **SHA-256:** against the lock, for the locked build. For any other build,
  against the release asset's `digest` from GitHub's API. A release without
  one is refused unless `--allow-unverified` is given.
- **Attestation:** `gh attestation verify ARCHIVE --repo
  bblanchon/pdfium-binaries` runs where `gh` has that command and a login or
  `GH_TOKEN`. Otherwise the tool warns that the build was checked by its
  SHA-256 alone.
- **`args.gn`:** a build with `pdf_enable_rust_jpeg = true` is refused, so
  that inline JPEG images end where libjpeg-turbo ends them.
- **Compatibility:** see below.

The result is recorded in `pdfium-N/.verified`: the archive's and the
library's SHA-256, how each was checked, and the compatibility check's
result. A build in the cache isn't downloaded again. Every use checks its
library against the recorded SHA-256, and runs the compatibility check
again if the recorded result was made against another baseline.
`fetch --list` lists recent releases, newest first, and marks the locked
build and each fetched one with its check's result:

```console
$ pdfium-oracle fetch --list --count 4
chromium/8206  2026-12-09  [fetched, compatible]
chromium/8193  2026-11-30
chromium/8179  2026-11-23
chromium/8165  2026-11-16
```

**No GitHub token reaches the process that loads PDFium.** If `GH_TOKEN` or
`GITHUB_TOKEN` is set when a command is about to bind the library, the tool
first fetches and verifies (which `gh` may need the token for). It then
runs itself again with both removed, and binds PDFium there.

## Compatibility

pdfium-render's `pdfium_8125` bindings bind 462 symbols, each one a hard
error if missing, and call each function with the signature they were
generated from. A build that exports fewer symbols, or declares a function,
structure or callback the tool uses with another type, can't be bound
safely. The tool refuses such a build, names each difference, and offers no
flag to override it:

- **Symbols:** the library's exported dynamic symbols, read from the file
  without loading it, against `compat/symbols.txt` (written from
  pdfium-render's source by `tools/bound_symbols.py`).
- **Declarations:** the build's `include/*.h`, with comments dropped and
  spacing normalised, against `compat/declarations.txt`. That baseline,
  written from chromium/8152's headers by `pdfium-oracle compat --baseline
  INCLUDE`, holds 212 declarations: each function the tool calls, each
  structure and callback type it fills or reads (`FPDF_FORMFILLINFO`,
  `IPDF_JSPLATFORM`, `FX_FILEAVAIL`, `FX_DOWNLOADHINTS`, `FPDF_FILEACCESS`,
  `FPDF_FILEWRITE`, `FS_MATRIX`, `FS_RECTF`, `TimerCallback` and others),
  the scalar and handle types they take, and the constants answers are
  read by.

`fetch` runs the check, and every command runs it again where no result is
recorded. For a library named by path, the check reads the headers in its
`../../include` where they exist, and its symbols alone where they don't.

The supported builds are those that pass. In practice that is the releases
from about the one pdfium-render's pinned feature was generated for
(chromium/8125) onward, until PDFium changes a declaration the tool uses.
Every release from chromium/8111 to chromium/8206 passes; chromium/7834 is
refused, as it lacks symbols the bindings bind:

```console
$ pdfium-oracle fetch --build 7834
pdfium-oracle: chromium/7834 is refused: it isn't the PDFium pdfium-render's pdfium_8125 bindings and this tool were made for, and binding it would call it with the wrong ABI.
FORM_GetTextDirection: not exported, where pdfium-render binds it
…
```

When a build the tool must bind is refused, the remedy is a pdfium-render
upgrade with a matching feature and a new baseline, or a `libloading`
binding of the changed functions.

## Config and lock

`pdfium-oracle.toml`, at the consumer's root:

```toml
# Optional: the folder the paths below are from (the config's own by default).
# root = "."

[[set]]
path = "crates/pdf-fonts/tests/pdfium"
# generator = "python"          # the default: its cases.py, through the shim
# generator = ["./gen", "--x"]  # a command, run in the set's folder, the
#                               # folder to write into as its last argument
# generator = "none"            # a set kept as it is

[pins]
# Every `as of chromium/N` in these files names the locked build.
check = ["crates/*/README.md", "crates/*/src/**/*.rs", "crates/*/tests/**/*.rs"]
# The files of each group say it at least once between them.
named = [["crates/pdf-fonts/README.md"], ["crates/pdfs/README.md"]]

[cmyk-lut]
table = "crates/pdf-color/src/cmyk_lut.rs"
```

`pdfium-oracle.lock`, beside it:

```toml
build = "8152"
repository = "bblanchon/pdfium-binaries"

[archive.linux-x64]
name = "pdfium-linux-x64.tgz"
sha256 = "384ab5c51882408a143a21f9c14dcd2caf1f75280ae41c554d0489b46c3dba9f"
```

[examples/pdf-lint](examples/pdf-lint) and [examples/ccitt](examples/ccitt)
hold each repository's full config and lock.

## Sets

A set is a folder of cases:

- **`cases.py`**: the generator. Its `cases()` returns `(name, kind, {ext:
  bytes})` for each case. The tool runs it through a shim
  (`shim/write_cases.py`, built into the binary) as `python3 -I -B`, from
  the config's root. The shim loads `cases.py` by its own path, so it can
  read the files beside it through `__file__`.
- **`cases/` and `cases.tsv`**: what the generator writes. Each case's files
  are `NAME.EXT`, and `cases.tsv` lists `name<TAB>kind<TAB>files`.
- **`chromium-N.txt`**: each case's answer at build N, one line each.
- **`chromium-N.differs`** (during a bump): answers build N gives that are
  PDFium's regressions. `check --build N` accepts them, and `record --build
  N` keeps the answer recorded before.

A set may keep other files beside these (pdf-lint's `differ.tsv`, which
lists where its code departs from PDFium on purpose); the tool doesn't read
them.

## Kinds

A kind says how a case's files become a question. Fragments are wrapped in
a minimal one-page PDF; a `.pdf` is loaded as it is. `pdfium-oracle kinds`
lists them from the registry in `src/kinds.rs`.

| Kind | Files | Answer |
|---|---|---|
| `content` | `.content` [`.res`] | Page 0's objects in order: each one's type and matrix; a path's fill mode, stroke, segments and dash; an image's raw data; a text object's font, size and text; and each `/MCID`. |
| `contents` | `.contents` `.objects` | As `content`, for a page whose `/Contents` is written as given, with objects from 4 up: shows which streams PDFium joined. |
| `number`, `hex`, `literal`, `name` | `.word` | One token placed as an operand: the number PDFium reads (or `not-a-number`), the text a string shows, or whether a font name is found. |
| `mediabox` | `.obj` [`.objects`] | Page 0's width and height with the `/MediaBox` given, or `no-page`. |
| `kids` | `.obj` [`.objects`] | Page 0's width and height with the page tree's `/Kids` given, or `no-page`. |
| `info` | `.obj` `.tag` [`.objects`] | The `/Info` entry `FPDF_GetMetaText` gives for the key, or `no-document`. |
| `pages` | `.pdf` | `FPDF_GetPageCount`, then each page to two past it (at most 64): width, height and quarter turns, or `null`. |
| `avail` | `.pdf` [`.password`] | The file fed to `FPDFAvail_*` from its first 1,024 bytes: linearization, what each stage took, and each page's availability. |
| `spaces` | `.pdf` | Each 8x1 unfiltered image's component count, from its raw length. |
| `fonts`, `fonts-heights`, `fonts-boxes`, `fonts-embedded` | `.pdf` | The text page's characters and origins; with `-heights`, the first's loose box; with `-boxes`, each one's box and loose box; with `-embedded`, whether the first text object's font draws in the embedded program (`FPDFFont_GetIsEmbedded`). |
| `gfx-geom` | `.pdf` | Page 0's view size, quarter turns, and `FPDF_PageToDevice` at four points. |
| `gfx` | `.pdf` | Page 0's leaf objects in page space, forms walked: stroke styles and dashes, image quads, text render modes, top-level clip paths, and marked-content stacks. Then each non-generated character's origin. |
| `gfx-text` | `.pdf` [`.queries`] | The text page's reading-order characters (generated line breaks, soft hyphens), `FPDFText_CountRects`, and each query's `FPDFText_FindStart` matches as logical indices. |
| `annots` | `.pdf` | Page 0's annotations: subtype, flags, rect, border, strings, quad points, line, vertices, ink, and links' destinations and actions. |
| `annots-flatten-display`, `annots-flatten-print` | `.pdf` | `FPDFPage_Flatten`'s status, the annotations left, and each path in page space. |
| `outlines` | `.pdf` | Each bookmark, depth first: depth, title, count, style, color, destination page and action. |
| `labels` | `.pdf` | The page count, then each page's `FPDF_GetPageLabel`. |
| `attachments` | `.pdf` | Each embedded file's name, description, subtype, relationship and data. |
| `viewer` | `.pdf` | `FPDF_VIEWERREF_*`'s print scaling, copies, duplex, page range and names, and the catalog's `/Lang`. |
| `forms` | `.pdf` | Page 0's widgets under a form-fill environment: field type, flags, full name, and a text field's value. |
| `forms-kind` | `.pdf` | `kind N`, as `FPDF_GetFormType` numbers the document's form. |
| `forms-ap` | `.pdf` | The normal appearance PDFium makes for each text widget that has none, read back from the file `FPDF_SaveAsCopy` writes: `/BBox`, `/Matrix`, each path painted, the clip, and each `Tj` with its font, size, origin and codes. |
| `forms-ap-all` | `.pdf` | Each widget's `/AS` and every `/N`, `/D` and `/R` appearance (by state where there are states) from the saved file, item by item. |
| `forms-press` | `.pdf` `.press` | Each widget's `/AS` and each field's `/V` in the file saved after the widgets listed are pressed in turn with the pointer. |
| `fax` | `.dict` `.fax` | A `/CCITTFaxDecode` image asked three ways: `xobject`, its decoded bitmap; `drawn`, the page drawn at its size; and `inline`, where PDFium ends it as an inline image, its bitmap, and the paths drawn after it. |

An answer writes numbers as C's `%.9g`, and bytes as one word: printable
ASCII as it is, any other byte (and `%`) as `%XX`, nothing as `%`, and more
than 64 bytes as `#LENGTH:FNV-1a`. Answers are those of pdfium.py, the
Python oracle this tool replaces, byte for byte.

## Checking the tool

`just ci` runs `cargo fmt --check`, clippy with `-D warnings`, the tests,
and a build at the MSRV. It fetches the pinned build first (`just pdfium`),
so that the live tests ask PDFium the oracle's own set: `tests/set`, one or
two cases of each kind with their answers at chromium/8152, copied from
pdf-lint's and ccitt's sets. Without a library, the live tests are skipped.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
