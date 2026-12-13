# Spike: `oracle/pdfium.py` in Rust on pdfium-render

*The spike's record, kept as it was. The tool it led to is in README.md;
its module table and commands below are the spike's, not the tool's.*

Can a Rust CLI on `pdfium-render`'s raw bindings reproduce, byte for byte,
the answers `oracle/pdfium.py` records? This spike ports three case kinds,
`number`, `fonts-boxes` and `forms-ap`, and holds them to the recorded
`chromium-8152.txt` answers.

**Result: yes, every case of all three kinds matches byte for byte (923 of
923).** It matched on the first full run, with nothing left to fix. Six more
kinds that reuse the same code (`hex`, `literal`, `name`, `fonts`,
`fonts-heights` and `fonts-embedded`) also match on every case (733 of
733).

## What was built

`pdfium-oracle run LIB SET...` does what `pdfium.py run` does: it reads a
set's `cases.tsv` and `cases/` as they are and prints `# SET` and then one
`name<TAB>answer` line per case. Cases of kinds that aren't ported are left
out, and stderr gives their count.

| Module | What it holds |
|---|---|
| `src/pdfium.rs` | The one module with `unsafe`. It loads the library (`Pdfium::bind_to_library`, then `Pdfium::new`, which calls `FPDF_InitLibrary` as pdfium.py does). It holds `objects`/`_object`, `text_chars`, and the `forms_ap` form-fill environment up to `FPDF_SaveAsCopy`, every call made through `PdfiumLibraryBindings` in pdfium.py's order. |
| `src/fmt.rs` | `num` (C's `%.9g`), `f32`, `esc`, `fnv`, and Python's `decode("utf-16le", "replace")`. |
| `src/pdf.rs` | pdfium.py's one-page PDF writer. |
| `src/saved.rs` | `pdf_value`, `saved_objects` and `content_tokens`. They mirror Python's semantics: a name equals a string with the same bytes, a repeated dictionary key keeps its first slot and takes the later value, and `finditer` also scans stream bytes. |
| `src/ap.rs` | `ap_record`. |
| `src/kinds.rs` | `answer` for the ported kinds. |
| `src/main.rs` | `read_cases` and the CLI, plus a `num` mode that checks `%.9g`. |
| `tools/` | `compare.py` (counts exact and `words_agree` matches against a recorded file), `numcheck.py`, `bound_symbols.py`, and `newest.sh`. |

Dependencies: `pdfium-render =0.9.6` (`default-features = false`, features
`thread_safe` and `pdfium_8125`, as `pdfs` uses it), `anyhow`, and
`miniz_oxide`. `miniz_oxide` inflates the `/FlateDecode` streams in the file
`FPDF_SaveAsCopy` writes, where pdfium.py uses `zlib.decompress`. PDFium
compresses every stream it saves: the forms-ap saves held 612 of them. No
pdf-lint crate is used. In total 21 crates are compiled, and a clean
release build takes about 15 s.

## 1. Control: pdfium.py against its own record

I ran `python3 -I -B oracle/pdfium.py run <8152 lib> <set>` on all three
sets. Its output equals `chromium-8152.txt` on every case of every kind in
them, not only the three ported kinds. So for every case the bar is the
recorded line.

## 2. Main result

| Kind | Cases | Byte for byte | Equal only under `words_agree` | Differ |
|---|---:|---:|---:|---:|
| `number` | 38 | **38** | 0 | 0 |
| `fonts-boxes` (304 CFF probes among them) | 758 | **758** | 0 | 0 |
| `forms-ap` | 127 | **127** | 0 | 0 |
| *Kinds that came with the shared code:* | | | | |
| `hex` / `literal` / `name` | 15 / 8 / 12 | 15 / 8 / 12 | 0 | 0 |
| `fonts` (603 in pdf-fonts, 5 in pdf-forms) / `fonts-heights` / `fonts-embedded` | 608 / 48 / 42 | 608 / 48 / 42 | 0 | 0 |

`words_agree` adds nothing, because every case is already exact. On the
same filtered sets, the Rust tool's whole output is byte-identical to
pdfium.py's (926 lines, `cmp`).

The forms-ap cases cover these branches: fills (16), strokes (9), dash
arrays (6) and their absence (3), a `/Tx` clip (13), `rg` and `k` text
colors, multi-widget pages (55), `idx N none`, `tx none`, and a `Tj` before
any `Tf`.

### Mismatch classes

None were observed. To see which hazards actually matter, I built four
deliberately altered copies in a scratch area (not committed) and ran each
on the three kinds:

| Change | Effect on the 923 cases | Class |
|---|---|---|
| `num` as Rust's shortest `{}` in place of `%.9g` | `number` 29/38 exact; `forms-ap` 6/127 exact (121 equal only under `words_agree`); `fonts-boxes` unaffected. Example: recorded `1.20000005`, got `1.2000000476837158`. | Float formatting. This is the one that bites, and `words_agree` would hide it. |
| The real `FPDF_LoadMemDocument` with a NULL password (through `libloading`), in place of pdfium-render's `FPDF_LoadMemDocument64` with `""` | 923/923 unchanged | pdfium-render binding difference, harmless here |
| Box differences taken in `f32` instead of pdfium.py's double arithmetic | 923/923 unchanged | Float arithmetic, not exercised |
| A saved number parsed as binary32 directly, without pdfium.py's double-then-`f32` | 923/923 unchanged | Float rounding, not exercised |

I checked `num` against Python's `"%.9g" %` on 2,604,258 doubles: random
binary32 and binary64 bit patterns, f32 differences like the box columns,
values one step either side of nine-digit rounding ties, every power of two,
NaN, ±inf and ±0. **0 differ.** `{:.8e}` rounds ties to even, as Python and
glibc do; for example 2⁻¹⁴ gives `6.10351562e-05`.

### Python behaviours a faithful port has to copy (all copied, most not reached by the cases)

- A name and a string with the same bytes compare equal (`bytes` subclasses).
- `size or 0.0` also treats `-0.0` as zero.
- `float()`'s grammar. Rust's parser rejects only `_` between digits, which no PDFium writer emits.
- `finditer` over the whole saved file, stream data included.
- `struct.pack("<f")` refuses finite numbers outside binary32's range.
- `int()` refuses NaN and infinity.
- A repeated dictionary key keeps its first position and takes the later value.

Where Python would raise `SystemExit` or crash, the Rust tool stops with an
error naming the set and case. The one deliberate difference is a reference
cycle: pdfium.py's `forms_ap` `get` would loop forever, and the Rust tool
stops instead. A negative stream `/Length` (which PDFium never writes) is
read as empty, where Python's slicing would behave oddly.

## 3. Port cost

Python lines are the pdfium.py code each part replaces. "Code" leaves out
blank lines, comments and docstrings; Rust tests are excluded.

| Part | Python (non-blank / code) | Rust (non-blank / code) |
|---|---:|---:|
| Shared: `num`, `f32`, `esc`, `fnv`, UTF-16 | 23 / 16 | 96 / 80 |
| Shared: PDF writer | 28 / 25 | 52 / 46 |
| Shared: loader and document (pdfium.py's 140-line ctypes table, which serves all kinds) | 146 / 145 | 66 / 51 |
| Shared: cases, CLI `run`, dispatch | 42 / 39 | 115 / 100 |
| `number` (+ `hex`, `literal`, `name`) | 89 / 83 | 115 / 105 |
| `fonts-boxes` (+ `fonts`, `fonts-heights`, `fonts-embedded`) | 52 / 44 | 68 / 62 |
| `forms-ap` (saved-file reader, `ap_record`, form environment, save) | 373 / 343 | 809 / 742 |
| **Total** | **753 / 695** | **1321 / 1186** |

- **Where Rust is longer and where it is shorter.** Rust is about 1.7× longer overall. The ratio is about 1.3× where a kind walks the FFI (`number`, `fonts-*`), about 2.2× where it parses text (the saved-file and content reader), and 5× for `%.9g`, which Rust lacks. The loader is about a third the size, because pdfium-render supplies every declaration and struct.
- **The other kinds.** Twenty-two are not ported: `content`, `contents`, `mediabox`, `kids`, `info`, `pages`, `avail`, `spaces`, `gfx-geom`, `gfx`, `gfx-text`, `annots`, both `annots-flatten-*`, `forms`, `forms-kind`, `forms-ap-all`, `forms-press`, `outlines`, `labels`, `attachments` and `viewer`.
  - Together they are about 1,030 Python code lines; at the observed ratios that comes to about 1,450 Rust lines.
  - `forms-ap-all` (256 Python lines) reuses `saved.rs` and needs about 400.
- **The commands.** `check` and `record` add about 120 Rust lines; the `words_agree` and `.differs` logic is 66 Python lines.
- **Estimated total.** About 1,600–1,800 more Rust lines, so a full oracle of roughly 2,800–3,000 lines against pdfium.py's 1,991 code lines.
- **Effort.** Roughly 3–5 developer days, or 2–3 focused agent sessions. Each set's recorded answers are a ready byte-for-byte acceptance test, so most kinds are mechanical.
  - `avail` is riskier: it needs three callback structs and the incremental-feed loop.
  - `forms-press` is riskier: its `FPDF_FORMFILLINFO` callbacks hand back page handles.
  - `forms-ap-all` is the largest single kind.
- **What stays Python.** The `cases` command runs each crate's `cases.py` generator. Those generators are Python, so `cases` and `just pdfium-answers` stay in Python (130 lines of pdfium.py, plus the generators themselves), unless the generators are ported too. That is out of scope and much larger.

## 4. Newest build

- **The build.** The latest `bblanchon/pdfium-binaries` release is **chromium/8206**, "PDFium 161.0.8206.0", published 2026-12-09.
  - `pdfium-linux-x64.tgz`: 4,047,501 bytes, SHA-256 `d9a0530e58ba813240eb699ad47c1c699e4dd6f967941b4a76ca1e9e61f38d89`.
  - `VERSION` reads 161.0.8206.0, and `args.gn` is identical to 8152's.
- **Not verified, so not loaded.** The installed `gh` is 2.46.0, which has no `attestation` command (it arrived in 2.49).
  - I downloaded gh 2.107.0 into the scratch area and checked its SHA-256 against the release's checksum file. The session's permission check refused to run it.
  - Loading was gated on `gh attestation verify`, so 8206 was not loaded and none of its answers were taken.
- **Evidence short of verification.** GitHub's attestation API (`gh api repos/bblanchon/pdfium-binaries/attestations/sha256:d9a0…`) lists two attestations for this digest. I did not check their signatures cryptographically.
  - A release attestation for tag `chromium/8206`.
  - SLSA provenance v1, signed by a Sigstore certificate whose SAN is `https://github.com/bblanchon/pdfium-binaries/.github/workflows/build-all.yml@refs/heads/master`, with one Rekor entry.
- **Does pdfium-render 0.9.6 bind it? Checked without executing the library.**
  - `DynamicPdfiumBindings::new` resolves every symbol it declares and fails on the first one missing. `tools/bound_symbols.py` evaluates its `#[cfg]`s to list them.
  - **`pdfium_8125`: binds.** All 462 symbols it resolves are exported by 8206, as they are by 8152.
    - 8206's 646 exported symbols are the same names as 8152's.
    - Its C headers differ from 8152's only by a doc comment in `fpdf_edit.h` and C++ scoper helpers, so no C signature changed.
  - **`pdfium_future`: does not bind.** It turns on `pdfium_enable_xfa`, `pdfium_enable_v8` and `pdfium_use_skia`, so it resolves 472 symbols. Seven are missing from both 8206 and 8152: `FPDF_Bstr_Clear`/`Init`/`Set`, `FPDF_FFLDrawSkia`, `FPDF_RenderPageSkia`, `FPDF_GetArrayBufferAllocatorSharedInstance` and `FPDF_GetRecommendedV8Flags`.
    - I confirmed this live against 8152: the `pdfium_future` build fails with `undefined symbol: FPDF_GetRecommendedV8Flags`.
    - So `pdfium_future` is for XFA/V8/Skia builds only and cannot bind a standard pdfium-binaries build.
- **Answers that move at 8206: not measured.** `tools/newest.sh TGZ OUT` does that run end to end with a gh that has `attestation`, named by `$GH`. It verifies first, then runs both tools with `GH_TOKEN`/`GITHUB_TOKEN` unset and compares each with 8152's record and with each other.

## 5. Time

Median of five runs each, on the same filtered sets (only the ported
kinds), on a machine running other builds:

| Run | pdfium.py | pdfium-oracle |
|---|---:|---:|
| Start-up (load, declare, `FPDF_InitLibrary`) | 0.071 s | 0.010 s |
| `number` (38) | 0.075 s | 0.013 s |
| `fonts-boxes` (758) | 1.96 s | 1.84 s |
| `forms-ap` (127) | 0.27 s | 0.15 s |
| All three in one run | 2.17 s | 1.95 s |

PDFium's own work dominates `fonts-boxes`. Rust saves start-up and the
Python-side parsing. Peak memory on the full pdf-fonts set was 17 MB
against 39 MB.

## Risks met

1. **All-or-nothing binding.**
   - pdfium-render resolves its whole versioned API (462 functions) at load.
   - A function renamed or removed anywhere in it, even one the oracle never calls, stops the oracle from loading at all. pdfium.py's ctypes only fails on the functions a kind uses.
   - So a PDFium bump depends on pdfium-render having a feature that matches the build. `pdfium_8125` is its newest versioned feature, and `pdfium_future` doesn't fit standard builds.
2. **pdfium-render forwards calls.** `FPDF_LoadMemDocument` always goes to `FPDF_LoadMemDocument64`, and no password goes as `""` rather than NULL. The oracle can't ask the exact entry point pdfium.py asks without `libloading` alongside. Tested: the answers are identical.
3. **Struct layouts come from pdfium-render's 8125 bindgen.**
   - The layouts are those of `FPDF_FILEWRITE`, `FS_MATRIX` and `FS_RECTF`.
   - A layout drift in a future build would be silent undefined behaviour, not an error.
   - `FPDF_FORMFILLINFO` is passed as pdfium.py's zeroed 1,024-byte buffer, so its size can't drift.
4. **`thread_safe` takes a global mutex on every binding call.** A callback that calls back into PDFium through the bindings would deadlock. That matters for `forms-press` and `avail`, whose callbacks don't do so today. A single-threaded oracle could drop the feature.
5. **One library per process.** `Pdfium::new` stores the bindings in a process-wide `OnceCell`, so comparing two builds means two processes.
6. **`%.9g` and Python's semantic quirks need code of their own.** A naive port passes `words_agree` and fails byte-for-byte (see the table above).
7. **Lockfile needed for offline builds.** `cargo build --offline` without `Cargo.lock` failed to resolve: pdfium-render's wasm-only `js-sys` pulls in `futures-util`, which needs yanked `pin-project-lite` versions. With the committed lock it builds offline.
8. **The generators stay Python.** The case generators (`cases.py`) remain Python whichever language the oracle is in.

## Verdict

**Go, with conditions.** The port is sound: the three hardest-to-match
kinds reproduce the record byte for byte, together with six more kinds.
Every FPDF function pdfium.py declares except `FPDF_LoadMemDocument` is
bound by pdfium-render's `pdfium_8125`. The one exception is forwarded to
the 64-bit form, and that was tested and found harmless. The tool is faster
and smaller in memory.

The conditions come from pdfium-render rather than from Rust:

- Pin `pdfium-render` exactly.
- On each PDFium bump, run the `bound_symbols.py` check against the new build's exports and headers before relying on it.
- Consider dropping `thread_safe`.
- Keep the generators, and with them `cases` and `pdfium-answers`, in Python.

If pdfium-render's all-or-nothing binding or its lag behind PDFium releases
becomes a burden, `libloading` with hand-written declarations for the
roughly 130 functions the oracle uses would keep ctypes' per-function
binding. That is the same declaration work pdfium.py's table does today.
