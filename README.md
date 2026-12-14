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

Each release holds the Linux x86_64 binary, built and attested by the
release workflow. To download and verify it:

```sh
gh release download v0.2.1 --repo sheaf-pdf/pdfium-oracle --pattern '*.tar.gz*'
sha256sum --check pdfium-oracle-v0.2.1-x86_64-unknown-linux-gnu.tar.gz.sha256
gh attestation verify pdfium-oracle-v0.2.1-x86_64-unknown-linux-gnu.tar.gz \
  --repo sheaf-pdf/pdfium-oracle --signer-workflow sheaf-pdf/pdfium-oracle/.github/workflows/release.yml
tar -xzf pdfium-oracle-v0.2.1-x86_64-unknown-linux-gnu.tar.gz
```

Or build it from its tag:

```sh
cargo install --locked --git https://github.com/sheaf-pdf/pdfium-oracle --tag v0.2.1
```

Or from a clone:

```sh
cargo install --locked --path .
```

It needs Rust 1.92 or later. `cases` runs `python3` for sets whose
generator is a `cases.py`. `fetch` runs `curl`, and `gh` to verify
attestations where it can (2.49 or later). Builds are fetched for Linux
x86_64 alone; on other platforms, name a library and its headers with
`--lib` and `--headers`.

## Quick start

A consumer keeps `pdfium-oracle.toml` and `pdfium-oracle.lock` at its root
(see [examples/](examples)). Then, from that root:

```console
$ pdfium-oracle fetch                 # the locked build, into target/pdfium-8152/
fetching https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/8152/pdfium-linux-x64.tgz
chromium/8152: pdfium-linux-x64.tgz of bblanchon/pdfium-binaries
  archive SHA-256 384ab5c51882408a143a21f9c14dcd2caf1f75280ae41c554d0489b46c3dba9f: the lock's sha256
  attestation: verified by gh 2.83.0
  args.gn: no pdf_enable_rust_jpeg
  library SHA-256 66e304f9bdcbab0ffcf20f50bd045ff64741f868c035c14fe717d9f59e628dae: the lock's library_sha256
  compatible: 462 symbols exported, 218 declarations as the baseline's
/home/me/project/target/pdfium-8152/lib/libpdfium.so

$ pdfium-oracle check                 # every answer against the record
crates/pdf-tokenizer/tests/pdfium: 73 cases, 0 answered otherwise than recorded
…

$ pdfium-oracle cases                 # every generator against its cases, and the pins
crates/pdf-tokenizer/tests/pdfium: 73 cases, as cases.py writes them
…
pins: 474 files read, every pin chromium/8152
```

## Commands

Each command but `kinds` and `compat` reads `./pdfium-oracle.toml`, or the
config `--config` names, and the lock beside it.

| Command | What it does |
|---|---|
| `run` | Prints each case's answer: `# SET`, then `name<TAB>answer` a line. |
| `check` | Holds each answer to the set's `chromium-N.txt`, word by word with numbers compared as `f32`s (pdfium.py's `words_agree`). It lists each answer that moved, each case with no recorded answer, and each recorded answer with no case. It also reports, without failing, each answer that agrees but isn't byte-identical. With a build named (`--build`, or the lock's), the record must be at that build, and a case `chromium-N.differs` lists may give the answer listed there. |
| `record` | Writes each set's answers as `chromium-N.txt`, N the build bound, in place of any other. A case `chromium-N.differs` lists keeps its answer recorded before. A new record is headed `# PDFium's answer for each case, as chromium/N gives it (pdfium-oracle record)`; recording again at the same build keeps the file's own header line (pdfium.py's, say), so that a record that moved no answer changes no file. |
| `ask KIND FILE...` | Answers one question with no case file. KIND is one `kinds` lists; each FILE is `EXT=PATH`, or a path whose extension names its input (`.pdf`, `.obj`, ...). |
| `cases [--write]` | Runs each set's generator into a folder of its own, and holds what it writes to the set's `cases/` and `cases.tsv`; then runs the pin check and prints its line. With `--write`, writes the cases into the set instead: a `cases/` or `cases.tsv` that is a link, or a `cases/` holding anything but regular files, is refused before anything is written, and only the regular files directly in `cases/` are removed. Names must be unique, and unique ignoring case. |
| `pins` | Checks that every `as of chromium/N` in the files the config names agrees with the locked build, that each `named` group of files says it, and that each set is recorded at it. |
| `fetch` | Fetches a build into the cache, verifies it, and prints its library's path (see [Builds](#builds)). |
| `cmyk-lut` | Holds a Rust table of PDFium's 9x9x9x9 unprofiled DeviceCMYK grid to what PDFium draws: the config's `[cmyk-lut] table`, or `--table FILE`. `--print` prints the table instead. |
| `kinds` | Lists every kind of question, with its input files and its answer. |
| `compat LIB [--include DIR]` | Checks that a library is one the tool can bind, its symbols and, with its headers, their declarations (see [Compatibility](#compatibility)). |

`run`, `check` and `record` take sets' folders as arguments, or the
config's sets, chosen with `--set NAME` (a set's path, or a component of
it). `run` and `check` take `--case GLOB` to ask only the cases whose names
match. A `--set` or `--case` that chooses nothing is an error, said before
PDFium is bound.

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

A library named by `--lib` or `$PDFIUM_ORACLE_LIB` is taken by its absolute
path (a bare name is the file in the working folder, never one the loader's
search finds), and must be one of two:

- **A verified cached build's library**, by its SHA-256: that build's
  headers are its headers.
- **One whose headers `--headers DIR` names**, its build's `include/`.

Any other is refused: a library whose ABI isn't checked isn't bound, and no
flag overrides that. Named so, a library binds with no build known: `check`
then holds each answer to the record without checking that the record is at
the library's build (and without `chromium-N.differs`), and `record` needs
`--build N` to say which build the answers are, refusing before PDFium is
bound without it.

`check --build N` compares build N's answers with the record. That is a bump
preview: every moved answer is listed, along with the line saying the
record is at another build. `record --build N` writes `chromium-N.txt`.

### Fetching

`fetch [--build N | --latest]` downloads pdfium-binaries'
`pdfium-linux-x64.tgz` for the build (the lock's by default) into
`<cache>/pdfium-N/`. The cache is `target/` under the config's root, or
`--cache DIR`. curl is held to HTTPS, redirects included. The download is
verified before anything in it is used:

- **SHA-256:** against the lock, for the locked build. For any other build,
  against the release asset's `digest` from GitHub's API.
- **Attestation:** `gh attestation verify ARCHIVE --repo
  bblanchon/pdfium-binaries`, where `gh` is 2.49 or later and has a login or
  `GH_TOKEN`. Where it fails, gh's exit code and stderr are printed, and the
  failure told apart: not attested, an authentication error, a network
  error, or another.
- **Unpacking:** in Rust, into a fresh folder in the cache. Only regular
  files and folders at plain relative paths are taken; a link, a device, a
  path with `..` or from the root, or a file twice refuses the archive.
- **`args.gn`:** a build with `pdf_enable_rust_jpeg = true` is refused, so
  that inline JPEG images end where libjpeg-turbo ends them.
- **Library:** its SHA-256, which for the locked build must be the lock's
  `library_sha256`.
- **Compatibility:** see below.

The locked build needs only the lock's SHA-256s, as the lock is reviewed
with the repository: where gh can't verify its attestation, the tool says
so and goes on. **Any other build** (`--build N` other than the lock's, or
`--latest`) is fetched only where its release gives a digest the archive
matches **and** gh verifies its attestation. Otherwise it is refused unless
`--allow-unverified` is given, which covers both: a release with no digest,
and an attestation gh doesn't verify or can't check.

The unpacked folder is verified, its record written into it as a new file,
and the folder then renamed into place. The record, `pdfium-N/.verified`,
says what was checked and what wasn't: the archive's and the library's
SHA-256, what each was held to, whether the attestation was verified,
whether `--allow-unverified` let it past, and the compatibility check's
result. The tool never removes a folder it didn't make.

### The cache, at every use

A build in the cache isn't downloaded again, and its record isn't trusted
for itself. At every use:

- **The locked build:** its library must hash to the lock's
  `library_sha256`, whatever its record says. A folder with no record (or
  one from an older version, or a record naming another build) whose
  library does is **adopted**: its record is written, and nothing else in it
  touched. One whose library doesn't is refused and left as it is, with how
  to move it aside. This makes a folder another tool fetched (pdf-lint's
  `target/pdfium-8152`, say) usable offline.
- **Any other build:** its record must be this version's, and name the
  build, repository and archive asked for; its library must hash to the
  record's SHA-256; the record's archive SHA-256 must be the digest the
  release gives now (a mismatch is refused outright); and the record must
  say the attestation was verified. Short of that, `--allow-unverified`
  binds it, saying what wasn't checked.

The compatibility check runs again where the recorded result was made
against another baseline. `fetch --list` lists recent releases, newest
first (`--count`, at most 100), and marks the locked build and each fetched
one with its check's result:

```console
$ pdfium-oracle fetch --list --count 4
chromium/8206  2026-12-09  [fetched, compatible]
chromium/8193  2026-11-30
chromium/8179  2026-11-23
chromium/8165  2026-11-16
```

### Binding

**The process that binds PDFium has an allowlisted environment alone.** The
library is found, fetched and checked with the caller's environment (which
`gh` may need a token from). The tool then runs itself again with `PATH`,
`HOME`, `TMPDIR`, `LANG`, `LC_*`, `TERM` and `PDFIUM_ORACLE_*` alone, the
library's path, SHA-256 and headers passed as arguments, and binds PDFium
there. Every generator `cases` runs gets the same environment. So no token
(`GH_TOKEN`, `GITHUB_TOKEN`, `GH_ENTERPRISE_TOKEN`, a cloud credential) nor
loader setting (`LD_PRELOAD`) reaches PDFium or a generator. gh's own
credentials on disk (`~/.config/gh/hosts.yml`) stay readable by the user's
processes, these among them.

**What is checked is what is loaded.** In the process that binds it, the
tool opens the library once, hashes it and runs the compatibility check on
the bytes it read, and loads the library through that open file (on Linux;
elsewhere by its path, just after). A check made before the tool ran itself
again isn't trusted.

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
  INCLUDE`, holds 218 declarations: each function the tool calls, each
  structure and callback type it fills or reads (`FPDF_FORMFILLINFO`,
  `IPDF_JSPLATFORM`, `FX_FILEAVAIL`, `FX_DOWNLOADHINTS`, `FPDF_FILEACCESS`,
  `FPDF_FILEWRITE`, `FS_MATRIX`, `FS_RECTF`, `TimerCallback` and others),
  the scalar and handle types they take, the calling-convention and export
  macros every declaration is made with (`FPDF_CALLCONV`, `FPDF_EXPORT`),
  and each `#define` constant the tool passes or reads an answer by
  (`FLAT_*`, `FPDF_ANNOT_*`, `FPDF_FORMFIELD_*`, `PDF_DATA_*` and others).
  Comments are dropped, so the contracts the headers state only in comments
  (a buffer's length in bytes or in characters, say) aren't checked.

The headers are the library's own: a fetched build's `include/`, or those
`--headers` names (see [Builds](#builds)). `fetch` runs the check and
records it; the process that binds a library runs it again, on the bytes it
loads. `compat LIB` checks its symbols alone, unless `--include DIR` names
its headers.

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

A config's paths (sets, globs, the table) are relative, with no `..`, and
a set's folder must stay under the root once links are followed. A glob
with a wildcard is matched by walking from its literal folders: the walk
never enters a folder named `target` or `.git`, nor one `exclude` matches,
nor follows a link. A glob with no wildcard names its file.

```toml
[pins]
check = ["*.md", "**/*.rs"]
# Files left out, and folders not walked (a history keeps old builds).
exclude = ["CHANGELOG.md", "vendor"]
```

`pdfium-oracle.lock`, beside it:

```toml
build = "8152"
repository = "bblanchon/pdfium-binaries"
tool = "0.2.1"

[archive.linux-x64]
name = "pdfium-linux-x64.tgz"
sha256 = "384ab5c51882408a143a21f9c14dcd2caf1f75280ae41c554d0489b46c3dba9f"
library_sha256 = "66e304f9bdcbab0ffcf20f50bd045ff64741f868c035c14fe717d9f59e628dae"
```

`sha256` is the archive's; `library_sha256` is its `lib/libpdfium.so`'s,
which the locked build's library is held to at every use. A lock without
it binds nothing: `fetch` says the SHA-256 to add. `name` is a plain file
name.

`tool` is the pdfium-oracle version the records are the answers of. Like
the build, it is shared by every repository kept in step with PDFium, since
a version may correct an answer (see "When an answer changes"). `record`
refuses to write with another version, `check` and `run` warn, and the
action installs this one. A lock without it holds no version.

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
| `content` | `.content` [`.res`] | Page 0's objects in order: each one's type; a path's fill mode, stroke, matrix, segments and dash; an image's matrix and raw data; a text object's font (its base name whole, a NUL in it included), size and text; and each one's `/MCID`s. A text, shading or form object's matrix isn't given. |
| `contents` | `.contents` `.objects` | As `content`, for a page whose `/Contents` is written as given, with objects from 4 up: shows which streams PDFium joined. |
| `number`, `hex`, `literal`, `name` | `.word` | One token placed as an operand: the number PDFium reads (or `not-a-number`), the text a string shows, or whether a font name is found. |
| `mediabox` | `.obj` [`.objects`] | Page 0's width and height with the `/MediaBox` given, or `no-page`. |
| `kids` | `.obj` [`.objects`] | Page 0's width and height with the page tree's `/Kids` given, or `no-page`. |
| `info` | `.obj` `.tag` [`.objects`] | The `/Info` entry `FPDF_GetMetaText` gives for the key (the tag's bytes to its first NUL, whatever their encoding), `text` and the text (`%` where it is empty); `no-text` where it gives no text at all, which it does for a document with no `/Info` dictionary; or `no-document`. |
| `meta` | `.pdf` `.tag` | As `info`, of a whole file as it is: the trailer's `/Info` entry `FPDF_GetMetaText` gives for the key, `text` and the text (`%` where it is empty); `no-text` where it gives no text at all (a file with no `/Info` dictionary); or `no-document`. |
| `pagemode` | `.pdf` | `mode N`, as `FPDFDoc_GetPageMode` numbers the catalog's `/PageMode`: `0` (`UseNone`, and where there is none) to `5` (`UseAttachments`), and `-1` for a mode it doesn't know; or `no-document`. |
| `pages` | `.pdf` | `FPDF_GetPageCount`, then each page to two past it (the count taken at most 64, so up to 66 pages): width, height and quarter turns, or `null`. |
| `avail` | `.pdf` [`.password`] | The file fed to `FPDFAvail_*` from its first 1,024 bytes, opened with the password's bytes (to its first NUL, whatever their encoding): linearization, what each stage took, and each page's availability. A stage that never answers is `stuck`: PDFium asks for nothing more, or still asks after 4,096 rounds of being given what it asked. |
| `spaces` | `.pdf` | Each 8x1 unfiltered image's component count, from its raw length. |
| `fonts`, `fonts-heights`, `fonts-boxes`, `fonts-embedded` | `.pdf` | The text page's characters and origins; with `-heights`, the first's loose box; with `-boxes`, each one's box and loose box; with `-embedded`, whether the first text object's font draws in the embedded program (`FPDFFont_GetIsEmbedded`). |
| `gfx-geom` | `.pdf` | Page 0's view size, quarter turns, and `FPDF_PageToDevice` at four points, asked at a device size of the view size in points rounded half to even (at least 1), which the answer doesn't state; `dev unasked` in place of the points where that size is no number or past a C `int` (an infinite width, for a `/MediaBox` past an `f32`'s range). |
| `gfx` | `.pdf` | Page 0's leaf objects in page space, forms walked: stroke styles and dashes, image quads, text render modes, top-level clip paths, and marked-content stacks. Then each non-generated character's origin. |
| `gfx-text` | `.pdf` [`.queries`] | The text page's reading-order characters (generated line breaks, soft hyphens), `FPDFText_CountRects`, and each query's `FPDFText_FindStart` matches as logical indices. A query that is empty or starts with NUL (which PDFium matches without end), or that matches more than 65,536 times, is refused, as are flags an `unsigned long` can't hold. |
| `annots` | `.pdf` | Page 0's annotations: subtype, flags, rect, border, strings, quad points, line, vertices, ink, and links' destinations and actions. A destination is its page, its view's number, and the view's numbers: an XYZ's three, each `null` where the array has none, or `unread` where PDFium can't read them (an array short of five); a FitR's four in the array's order, never sorted. |
| `annots-flatten-display`, `annots-flatten-print` | `.pdf` | `FPDFPage_Flatten`'s status, the annotations left, and each path in page space, the page loaded again; `no-page` in place of the rest where it doesn't load again. |
| `outlines` | `.pdf` | Each bookmark, depth first, to a depth of 32 and at most 256 bookmarks (one met again ends its siblings): depth, title, count, style, color, destination page and action. |
| `labels` | `.pdf` | The page count, then each page's `FPDF_GetPageLabel` to one past the count (the count taken at most 64), `null` where it gives none. |
| `attachments` | `.pdf` | Each embedded file's name, description, subtype, relationship and data, or `unreadable`. A text PDFium gives none of (a description or relationship where the file specification is a string) is `null`, an empty one `%`. |
| `viewer` | `.pdf` | `FPDF_VIEWERREF_*`'s print scaling, copies, duplex, page range and names, and the catalog's `/Lang`. |
| `forms` | `.pdf` | Page 0's widgets under a form-fill environment: field type, flags, full name, and a text field's value. |
| `forms-kind` | `.pdf` | `kind N`, as `FPDF_GetFormType` numbers the document's form. |
| `forms-ap` | `.pdf` | Each widget's normal appearance (`/AP /N`), read back from the file `FPDF_SaveAsCopy` writes: the one PDFium made for a widget that had none, and the file's own for one that had it. `/BBox`, `/Matrix`, each path painted, the clip, and each `Tj` with its font, size, `bt` where it is its text object's first (whose `Td`s move from the origin), the `Td`s since the text object began or the `Tj` before it (`td X Y` each), and codes; `idx N none` where there is none. Every number is the word the file writes, never a value read from it, as how PDFium reads a number's word changes from build to build. A word of `0-9+-.` alone is a number, any other an operator; `Q` restores the font and size with the rest; a `Tj` before any `Tf` is `font % size %`. |
| `forms-ap-all` | `.pdf` | Each widget's `/AS` and every `/N`, `/D` and `/R` appearance (by state where there are states) from the saved file: its `/BBox` and `/Matrix` (`1 0 0 1 0 0` where it has none), then item by item, in the content's order, each path painted with its segments; each clip, and `]clip` at the `Q` that ends it; each `cm` and its six numbers, and `]cm` at the `Q` that ends it; `tx[` and `]tx` around the `/Tx` sequence; and each `Tj` with its color, font, size, `bt` where it is its text object's first, the `Td`s since the text object began or the `Tj` before it (`td X Y` each), and codes. Every number is the word the file writes and no `cm` is applied, as in `forms-ap`; `Q` restores the font and size with the rest; a `Tj` before any `Tf` is `font % size %`. |
| `forms-press` | `.pdf` `.press` | Each widget's `/AS` and each field's `/V` in the file saved after the widgets listed are pressed in turn with the pointer. An index a C `int` can't hold is refused. |
| `fax` | `.dict` `.fax` | A `/CCITTFaxDecode` image asked three ways: `xobject`, its decoded bitmap; `drawn`, the page drawn at its size (at most 2^25 pixels, and a width and height a C `int` holds); and `inline`, where PDFium ends it as an inline image, its bitmap, and the paths drawn after it. |

An answer writes numbers as C's `%.9g`, and bytes as one word: printable
ASCII as it is, any other byte (and `%`) as `%XX`, nothing as `%`, and more
than 64 bytes as `#LENGTH:FNV-1a`. Text PDFium gives as UTF-16 is written
as its UTF-8 bytes, a surrogate PDFium gives alone (it keeps one where a
file's text has it) as WTF-8, its code point's three bytes: U+D800 is
`%ED%A0%80`. A number of the case's own that PDFium takes as a C type
that can't hold it (`forms-press`' index, `fax`'s width and height,
`gfx-text`'s flags) is refused: the tool never asks PDFium another question
than the case's.

The tool was ported from pdfium.py, a Python oracle, and asks each
question the way pdfium.py asked it. Where pdfium.py read PDFium's reply
otherwise than PDFium gave it, through Python's or ctypes' semantics, the
tool reads it as PDFium does; v0.1.0's release notes name each answer that
differs from pdfium.py's records, and why. Where pdfium.py recursed
(reading a saved file's objects, walking a form's fields), the tool stops
where Python's recursion limit stopped it, at a depth of 1,000, with an
error naming the case.

## When an answer changes

At the same PDFium build, an answer that differs from its record is
presumed a regression in the tool. Resolving it includes checking the
record itself, against what PDFium returns when the question is asked
directly and what its source does at that build. A record can be wrong: the
tool may have asked PDFium something other than the kind says, or reported
its reply wrongly. Where the record was wrong, the fix keeps the new answer.

Such a fix is a minor version while the tool is 0.x, and its release notes
name every kind and case whose answer moves, and why. A consumer then
records again at the same build, and judges its own code against the
corrected answers. A patch version never changes an answer at the same
build. A version that gains a kind and moves no answer is a patch, so two
versions of the same minor answer alike every question both can ask. A
lock still names one version whole: with any other, a patch of its minor
among them, `check` and `run` warn and `record` refuses, since a record is
the answers of the version its lock names. Moving a lock to a patch of its
minor asks for no answer to be judged again.

## In CI

The repository is an action. It installs the version the consumer's lock
names (or `version`), its SHA-256 and attestation verified, and fetches
the locked build with a token for gh, from the cache where an earlier run
left it. The checks then run without the token:

```yaml
permissions:
  contents: read
steps:
  - uses: actions/checkout@v7
    with:
      persist-credentials: false
  - uses: sheaf-pdf/pdfium-oracle@v0.2.1
  - run: pdfium-oracle check && pdfium-oracle cases
```

Its inputs are `version`, `working-directory` (where the config and lock
are), `fetch` (`"false"` to skip the build) and `token`. Pin the action to
the tag of the version the lock names, or to that tag's commit.

`github.token` under `contents: read` is enough for `gh attestation
verify`: the tool's own CI verifies its pinned build this way. Where gh
can't verify, the locked build is still held to the lock's SHA-256s, and
`fetch` says why the attestation wasn't verified.

Without the action, a job can install the tool from its tag with `cargo
install`, then run `pdfium-oracle fetch` with `GH_TOKEN` set in that step
alone.

## Releases

A release is an annotated tag `vX.Y.Z`, the manifest's version and the
repository's own lock's `tool`. Its message is the release's notes. A
version that changes an answer at the same build names every kind and case
that moves, and why. The release workflow builds the binary on the oldest
supported Ubuntu runner, runs `just ci`, attests the archive, tries the
action on it, makes the release, then tries the action again from the
release. Run by hand, the workflow does all but the release.

## Checking the tool

`just ci` runs `cargo fmt --check`, clippy with `-D warnings`, the tests,
and a build at the MSRV. It fetches the pinned build first (`just pdfium`),
so that the live tests ask PDFium the oracle's own set: `tests/set`, one or
two cases of each kind with their answers at chromium/8152, copied from
pdf-lint's and ccitt's sets. The set holds cases of the tool's own too: two
that pass an info tag and a password that aren't UTF-8, and, under a
comment at the end of `cases.tsv`, one for each answer the port from
pdfium.py misreported, as the tool now gives it, and two that ask what no
set asks of a whole file (`meta` of a file with no `/Info` dictionary,
`pagemode` of bytes that are no PDF). Without a library, the live tests
are skipped.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
