# Progress: the Rust port of pdfium.py

**Status: v0.2.1, which gains the whole-file kinds `meta` and `pagemode`
and moves no answer (see [below](#the-whole-file-kinds-meta-and-pagemode-v021)).
v0.2.0's forms kinds write each number as the file writes it (see
[below](#the-forms-kinds-numbers-as-written-v020)). v0.1.0 was the port
with the review's fixes, ccitt's adoption and the audit's fixes.** It ports every kind of `oracle/pdfium.py` and the
check of `oracle/cmyk_lut.py`, and fixes a review's 16 findings and its
cheap nits, what ccitt's adoption turned up, and the 14 replies an audit
found pdfium.py (and so the port) read otherwise than PDFium gave them.
Nothing was published before the fixes, so they are in 0.1.0. Every
set's generator still writes its cases byte for byte, and the 12 consumer
sets answer as recorded at chromium/8152 but for 7 answers the records had
wrong (see [the audit](#the-audit-of-what-was-copied-from-pdfiumpy)):

- pdf-lint's 11 sets, 3,636 cases (6 pdf-objects answers and 1 pdf-annots
  answer move);
- ccitt's set, 152 cases (none move).

## The review's findings

Each was reproduced with the reviewer's probes (p1 to p9, and the two
differential sets) and confirmed fixed with them; the "held by" column
names what keeps it fixed in the repository.

| # | Finding | Fix | Held by |
|---|---|---|---|
| 1 | The cache's record trusted without the lock | The lock gives `library_sha256`; the locked build's library is held to it at every use, whatever the record says. Another build's record must be format 2 and name the build, repository and archive asked for, its library hashing as recorded, its archive digest the release's now. A record that doesn't is refused with what it named. | `fetch::tests::the_locked_build_is_held_to_the_lock_whatever_its_record_says`, `another_builds_record_must_name_what_is_asked` |
| 2 | Archive links kept and followed | Unpacked in Rust (`tar`, `flate2`) into a fresh folder in the cache: regular files and folders at plain relative paths alone, each file `create_new`, caps on size and entries; verified there, the record written `create_new`, then renamed into place. | `fetch::tests::an_archive_with_a_link_or_an_escape_is_refused` (symlink, symlinked record, hard link, `..`, absolute, fifo, devices, a file twice) |
| 3 | A bare `--lib` checks one file, loads another | Canonicalised to an absolute file first; that path is hashed, checked and loaded. | `cli::a_bare_library_name_is_the_file_named` |
| 4 | Non-UTF-8 info tag and avail password | `FPDF_GetMetaText` and `FPDFAvail_GetDocument` resolved with libloading from the same library (`Raw`), taking `*const c_char`; a password is NULL where there is none, as pdfium.py passed. | Two cases in `tests/set` (`info-tag-not-utf8`, `password-not-utf8`) with pdfium.py's answers; `compat::tests::the_functions_are_those_called` counts the resolved names |
| 5 | `gfx-text` loops on an empty or NUL-led query | Refused, naming the query (and, through `set`, the case); `FindNext` capped at 65,536 hits. | Probe p5 (`q-empty`, `q-nul`); no recorded query is near either |
| 6 | Deep saved objects overflow the stack | `saved::value`, the content reader's arrays and `forms::walk` stop at 1,000 (Python's limit) with an error; the tool runs on a 64 MiB thread. No recorded case nests past 8 (every set passes with the limit set to 8). | `saved::tests::an_object_nested_past_the_depth_is_refused`, `forms::tests::fields_nested_past_the_depth_are_refused`; probe p4 |
| 7 | Headers found by where the library sits | A cached build's own `include/`; `--lib` binds only a verified cached build's library (by SHA-256, with that build's headers) or with `--headers DIR`; otherwise refused, no override. `compat` checks symbols alone unless `--include` is given. | `cli::a_library_without_the_symbols_is_refused`, `a_bare_library_name_is_the_file_named`; probe p3 |
| 8 | The baseline misses macros and constants | `FPDF_CALLCONV`, `FPDF_EXPORT`, `PDF_DATA_ERROR`, `PDF_DATA_NOTAVAIL`, `PDF_DATA_AVAIL` added (217 declarations); the README says comment-only contracts aren't checked. Builds 8111 to 8206 still pass. | `cli::headers_with_another_calling_convention_are_refused`; probe p8 |
| 9 | No provenance check for other builds | A non-locked build is fetched and bound only where its release digest matches and gh verifies the attestation, else with `--allow-unverified` (covering both); what was and wasn't checked is printed and recorded. The locked build warns where gh can't. | Checked live with 8206 (refused, then fetched and bound with the flag); `fetch` unit tests for the record |
| 10 | Two token names stripped | An allowlist: `PATH`, `HOME`, `TMPDIR`, `LANG`, `LC_*`, `TERM`, `PDFIUM_ORACLE_*` (each justified in `src/env.rs`; nothing else proved necessary), for the binding process and every generator. fetch's curl and gh keep the full environment. | `env::tests`, `cli::the_binding_process_has_the_allowlist_alone`, `a_generator_has_the_allowlist_alone` |
| 11 | Handles leaked on error paths | Guards for documents, pages, text pages, searches, annotations, bitmaps, form environments, pages in a form, and availability providers, each closing before its owner, in pdfium.py's order. | By construction; every set's answers unchanged |
| 12 | Aliasing in callbacks | Each structure PDFium holds is passed as its own pointer, cast (`(&raw mut x).cast()`); the form Info lives behind `Box::into_raw` and is reached only through that pointer. | By construction |
| 13 | Paths not confined | Set paths, globs and the table relative with no `..`; a set's folder must canonicalise under the root; `cases --write` refuses a linked `cases/` or `cases.tsv` and anything but regular files in `cases/`, and removes only those; a case's file names in `cases.tsv` are plain; the lock's `archive.name` a plain name. | `config::tests`, `cli::a_config_path_outside_its_root_is_refused`, `a_command_generator_is_held_to_its_set`; probe p9 |
| 14 | Fetching replaced folders | No `remove_dir_all` of anything the tool didn't make. An existing locked folder is adopted where its library is the lock's (only `.verified` written), else refused with an `mv` to move it aside. | `fetch::tests`, `cli::a_build_folder_with_no_record_is_adopted_by_its_library`; pdf-lint's `target/pdfium-8152` adopted offline (a copy) |
| 15 | Checks before the re-exec trusted | The binding process opens the library once, hashes it, runs the compatibility check on the bytes, and loads it through `/proc/self/fd/N`; the resolution crosses the re-exec as hidden `--bound-*` arguments, accepted only with the allowlisted environment. | `cli::a_check_made_before_the_tool_ran_again_is_not_trusted` |
| 16 | No cap on the fax canvas | 2^25 pixels (the largest case is 5,248 × 66). | `fax::tests::a_canvas_past_the_cap_is_refused`; probe p5 (`big.dict`) |

**Nits:** `ask`'s files and `--set` are `OsString`s (a non-UTF-8 name
works); `PDFIUM_ORACLE_LATEST` is gone (the build crosses the re-exec as
`--bound-build`); `--set` and `--case` that choose nothing, and `record`
with a named library and no `--build`, fail before PDFium is bound; `kinds`
and `compat` read no config; `--count` is 1 to 100; `get_block` never
copies to or from a null pointer; curl is held to HTTPS with redirects; the
README's `pages` row, `cmyk-lut --table`, and `ask`'s KIND and FILES help.
`forms-press` presses past a C `int` are now refused (the audit, below).

## ccitt's adoption

1. **Record header:** a new record is headed `(pdfium-oracle record)`;
   recording again at the same build keeps the file's own first line
   (`set::tests::a_record_keeps_its_header`; the own set re-recorded with
   no header change).
2. **`cases`** prints the pin check's line when it passes
   (`cli::a_command_generator_is_held_to_its_set`).
3. **Attestation failures** print gh's exit code and stderr, classed as not
   attested, authentication, network or other; a gh before 2.49 is named by
   its version (`fetch::tests::gh_is_read_by_version_and_by_what_it_says`;
   seen live with gh 2.46).
4. **CI token:** untested without a remote; said in the README's CI
   section and the workflow.
5. **Binary size:** `debug = 1` dropped from the release profile.
6. **README:** what `--lib` and `$PDFIUM_ORACLE_LIB` leave `check` and
   `record` able to do.
7. **Pins:** `[pins] exclude`; a walk never enters `target/` or `.git/`, nor
   an excluded folder, nor a link (`pins::tests`). pdf-lint's tree still
   reads 474 files.
8. **`examples/ccitt`:** ccitt's config, its pins simplified with `exclude`
   as ccitt's now are.
9. **README install:** the install from a clone beside the one from the tag.

## The audit of what was copied from pdfium.py

An audit read every place the port took a reply from PDFium the way
pdfium.py did, through Python's or ctypes' semantics, and asked PDFium
each one directly. It found 14 misreports, 18 definitions (answers right
for the kind's question) and 7 README rows that didn't say what the code
does. The rule held: a recorded answer is presumed right, and one that
misreports PDFium is fixed and its move explained.

### Misreports, fixed

| What pdfium.py did | Now | Held by |
|---|---|---|
| UTF-16 decoded with `errors="replace"`: a surrogate PDFium gives alone became U+FFFD | Written as WTF-8, U+D800 as `%ED%A0%80` | `fmt::tests::utf16_text_loses_nothing`; own case `info-title-lone-surrogate`; 6 pdf-objects records move |
| A BaseFont name read to its first NUL (ctypes' `.value`) | Every byte PDFium gives, `Cour%00ier` | own case `basefont-nul` |
| `FPDFDest_GetLocationInPage`'s false (an `/XYZ` of fewer than 5 items) written `null null null` | `unread` | own case `links-xyz-short-fitr-reversed` |
| forms-press: an index past a C `int` pressed at its low 32 bits | Refused | `kinds::tests::a_number_past_its_c_type_is_refused` |
| fax: a width or height past a C `int` drawn at its low 32 bits | Refused | `fax::tests::a_size_past_a_c_int_is_refused` |
| gfx-text: flags past 64 bits searched by their low 64, echoed as written | Refused | `kinds::tests::a_number_past_its_c_type_is_refused` |
| gfx-geom: a page size past a C `int`'s pixels, or infinite, asked at a wrapped device size (pdfium.py refused inf; the port passed -1) | The size answered, then `dev unasked` | `pdfium::tests::device_sizes`; own cases `geom-width-past-int`, `geom-width-infinite` |
| forms-ap: `Q` didn't restore the text font and size | Restored, with the rest `q` saved | `ap::tests::q_saves_the_font`; own case `ap-font-restored-at-q` |
| annots-flatten: a page that won't load again read as an empty page (null handle) | `no-page` | `pdfium::tests::a_page_that_does_not_load_again_is_said_so` (no input found that reaches it) |
| The saved-file reader read an `N 0 obj` line in stream data (uncompressed XMP) as object N | The search goes on where each object ends | `saved::tests::objects_are_never_read_out_of_stream_data`; own case `ap-all-obj-line-in-metadata` |
| info: no `/Info` dictionary (reply 0) written as an empty text | `no-text` | own case `info-not-a-dictionary` |
| attachments: a description or relationship PDFium can't read (reply 0) written as empty | `null` | own case `attachments-string-filespec` |
| Appearance content: a word read as a number wherever Python's `float` took it (`1e1`, `inf`, `1_0`) | As PDFium's parser: a number only of `0-9+-.`, read as `FX_Number` reads it (an integer past its C type 0, a decimal straight to f32, `1.2.3` 1.2, `--5` 0) | `saved::tests::content_words_are_read_as_pdfium_reads_them`; own case `ap-number-spellings` |
| Appearance content: a line cap or join written with every digit | The byte PDFium holds: the low 8 bits of the number as a C `int`, 0 past one | `ap::tests::a_line_style_is_the_one_pdfium_holds`; own case `ap-cap-join-past-int-and-byte` |

### Greg's rulings

1. **A lone surrogate** is written as WTF-8, not a marker.
2. **FitR's four numbers** are answered in the array's order, as
   `FPDFDest_GetView` gives them and ISO 32000-2 12.3.2.2 names them (left
   bottom right top, by position), no longer sorted to min/max. A crate
   that normalizes them does so as its own choice. This moves pdf-annots'
   `link-explicit-dest-fit-modes`.
3. **New answer words** `unread`, `no-text` and `null` are accepted, and
   the README rows name them.
4. **Refuse or answer:** a case's own number PDFium can't be passed as
   written is refused (forms-press' index, fax's size, gfx-text's flags); a
   value from the file is answered with what PDFium does (a cap or join,
   gfx-geom's size with `dev unasked`, content numbers).
5. **The README rows** say what the code does: `content` (which objects
   have a matrix), `labels` (to one past the count, 64 at most),
   `outlines` (depth 32, 256 bookmarks), `forms-ap` (every widget's
   `/AP /N`, the file's own included), `avail` (`stuck` covers the
   4,096-round cap), `gfx-geom` (rounding half to even, at least 1), and
   the rows that gain `unread`, `no-text` and `null`.

Two fixes go past the audit's prototypes, each from direct calls of
chromium/8152:

- **A cap or join** in range but outside 0 to 255 is the low byte too
  (`-1 J` gives 255, `300 j` 44), as `LineCap` and `LineJoin` are `uint8_t`
  enums; the prototype refused past a C int and wrote the rest whole.
- **An integer word past its C type** (`5000000000`, `-2147483649`) is 0 as
  `FX_Number` reads it, and a decimal is rounded once to f32, not through
  f64; the prototype kept Python's value. A spelling Python's float
  refuses (`1.2.3`, `--5`, `5-`, `.`) is read as `FX_Number` and
  `StringToFloat` read its prefix, where the prototype refused it: the
  file's value is answered, never refused.

The 18 definitions need no change of answer; three were README rows
(`content`'s matrix, gfx-geom's rounding, avail's cap), now fixed.

### Answers that move against the records

| Set | Case | Old | New |
|---|---|---|---|
| pdf-objects | `info-text-be-lone-high` | `text %EF%BF%BDA` | `text %ED%A0%80A` |
| pdf-objects | `info-text-be-lone-high-last` | `text A%EF%BF%BD` | `text A%ED%A0%80` |
| pdf-objects | `info-text-be-lone-low` | `text %EF%BF%BDA` | `text %ED%B0%80A` |
| pdf-objects | `info-text-be-high-high-low` | `text %EF%BF%BD%F0%90%80%80` | `text %ED%A0%80%F0%90%80%80` |
| pdf-objects | `info-text-le-lone-high` | `text %EF%BF%BDA` | `text %ED%A0%80A` |
| pdf-objects | `info-text-bad-utf8-surrogate` | `text %EF%BF%BDA` | `text %ED%A0%80A` |
| pdf-annots | `link-explicit-dest-fit-modes` | `… dest 1 5 10 20 100 200 …` | `… dest 1 5 100 200 10 20 …` |

No other answer of the 12 sets moves. pdf-objects' PDFium text decoding
replaces a lone surrogate, as the old records did; it needs a lossless
decode (or the 6 cases listed as differing) when it takes these records.
pdf-annots, and pdf-semantics' destination reading, need FitR in the
array's order, or the case listed as differing.

## Checked for v0.1.0 (scratch, not in this repo)

- **Answers:** `run --lib <pdf-lint's 8152 library>` on all 12 sets, every
  answer byte for byte as recorded but the 7 above.
- **Cases:** `cases` regenerates all 12 sets into temporary folders, byte
  for byte; a changed case file is caught.
- **Builds:** 8111, 8125, 8138, 8165, 8179, 8193 and 8206 fetched fresh
  (with `--allow-unverified`, as gh 2.46 can't verify) and compatible; 8152
  fetched fresh against the lock.
- **Probes:** the reviewer's p1 to p9 and both differential sets, run
  against copies, with a probe build whose URL can be overridden for p6 and
  p7.
- **The audit's fixes:** each crafted input answered by the fixed tool and
  held to a direct call of chromium/8152 (the audit's C probes, and the
  `content` kind for the same content on a page); the 12 sets run after
  each fix, nothing moving but the 7 answers above; the refusals seen live
  (an index, a fax size and flags past their C types).
- **The own set:** 76 cases, 11 of them the tool's own for the audit's
  fixes, each recorded with the fixed tool.
- **`just ci`** passes.

## The port

All 34 kinds are in `src/kinds.rs`' registry: the port's 32, and `meta`
and `pagemode` ([below](#the-whole-file-kinds-meta-and-pagemode-v021)). Two changes the reference
lacked were ported (`e9befc6d`: pins read `tests/`; `9cdc41e0`: `.objects`
through `bodies`). Python's output was matched for `run`, `record`,
`cases`, `pins` and the bump preview (`--build 8206` with a `.differs`).

## The forms kinds' numbers as written (v0.2.0)

- **Why:** chromium/8206 reads an integer past 32 bits as the number, or the
  type's limit, where 8152 read 0. `forms-ap` and `forms-ap-all` read the
  saved content with 8152's reading copied into the tool, so their answers
  would go stale at each bump.
- **The alternative tried:** `FPDFAnnot_GetObject`, which reads a widget's
  appearance as page objects at any build. It gives no `/BBox` or
  `/Matrix`, no font resource names and no text codes, gives colours only
  as 8-bit RGB, and gives nothing for painting that makes no object.
- **Greg's rulings:** both kinds write every number as the word the file
  writes: `/BBox`, `/Matrix`, colours, widths, caps, joins, dashes,
  segments, the clip, and a font's size. Each `Tj` has the `Td`s since the
  text object began or the `Tj` before it (`td X Y` each), in place of
  `at X Y` summed in f32. A `Tj` before any `Tf` is `font % size %`.
  `forms-ap-all` writes each `cm` where the content has it, with `]cm` at
  the `Q` that ends it, and applies none: it scaled widths, dashes and
  sizes by the `cm`, which took values.
- **`bt`:** a text object's first `Tj` has `bt`, as its `Td`s move from the
  origin, where `BT` puts the text matrix. Without it, an appearance of
  several text objects would lose where each begins: pdf-forms' list boxes
  draw each line in its own (`list-select`, `list-values`, `list-no-value`,
  `list-odd`).
- **Answers that move:** pdf-forms' `forms-ap`, 126 of 127 (all but
  `ap-empty`, which draws no text), and `forms-ap-all`, all 28; this
  repository's set, its 5 `forms-ap` and 3 `forms-ap-all`. No other answer of
  the 12 sets moves. Read back (each word read and rounded to f32, the `td`s
  summed from each `bt`, a cap or join to its byte, `size %` as 0, each
  `cm` applied as v0.1.0 applied it), all 155 of pdf-forms' equal v0.1.0's,
  and so do this set's but `ap-number-spellings`, whose spellings only
  PDFium reads. Read back without `bt`, the four list cases don't.

## The whole-file kinds `meta` and `pagemode` (v0.2.1)

- **Why:** pdf-lint's pdfium.py gained two kinds after the port, which
  pdf-semantics' set asks (15 cases): `pagemode`, the catalog's
  `/PageMode` as `FPDFDoc_GetPageMode` numbers it, and `meta`, the
  trailer's `/Info` entry `FPDF_GetMetaText` gives, of a whole file where
  `info` asks it of a fragment wrapped in a page.
- **Ported:** `Lib::page_mode`, and `meta` through `Lib::meta`, which
  `info` reads by; `meta` answers in `info`'s words (`no-text` where
  PDFium gives no text at all, a lone surrogate as WTF-8), where
  pdfium.py's `meta` wrote `text %` for no text at all. No recorded case
  gives none, so no answer differs. `compat` adds `FPDFDoc_GetPageMode`
  (218 declarations).
- **Checked:** pdf-semantics' 15 answers as recorded, and no other answer
  of the 12 sets moves; the own set gains 4 cases copied from
  pdf-semantics' and 2 of its own (`meta-no-info`, `pagemode-not-a-pdf`),
  each held to a direct call of chromium/8152.

## Decisions

- **pdfium-render `=0.9.6`, `pdfium_8125`, without `thread_safe`.** The
  tool is single-threaded (one thread of its own, for its stack), and the
  feature's global lock would deadlock a form callback that calls into
  PDFium.
- **`compat/`:** holds a build to the 462 symbols the bindings bind and to
  218 declarations from 8152's headers. There is no override.
- **Record headers:** an existing record's first line is kept, so a record
  made at the same build is the same file; a new one is the tool's own.
- **The CMYK check's page:** compressed with miniz_oxide. PDFium reads the
  same content, though the bytes differ from zlib's.
- **The library loaded through the open file it was checked from**
  (`/proc/self/fd`), not by its path again, so nothing can swap it between.
- **Depth 1,000** for the recursive readings, as Python's recursion limit;
  the 64 MiB stack keeps that far from the thread's limit in debug builds.

## Left for later

- Whether `github.token` under `contents: read` lets gh verify
  attestations: needs a remote.
- A gh of 2.49 or later on this machine, to see an attestation verified
  live (the classification of gh's failures is unit-tested only).
- Removing `oracle/` from pdf-lint. `examples/pdf-lint` is the config and
  lock pdf-lint keeps at its root, all 11 of its sets with their
  generators, its pins and its CMYK table.
- Weekly bumps.
- A remote: the repository URL in Cargo.toml and README.md is
  `sheaf-pdf/pdfium-oracle`, assumed.
