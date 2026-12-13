# Progress: the Rust port of pdfium.py

**Status: v0.1.0, the port with the review's fixes and ccitt's adoption.**
It ports every kind of `oracle/pdfium.py` and the check of
`oracle/cmyk_lut.py`, and fixes a review's 16 findings and its cheap nits,
and what ccitt's adoption turned up. Nothing was published before the
fixes, so they are in 0.1.0. Each of the 12 consumer sets still answers byte for
byte as recorded at chromium/8152, and every set's generator still writes
its cases byte for byte:

- pdf-lint's 11 sets, 3,636 cases;
- ccitt's set, 152 cases.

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
`forms-press` presses at or past 2^63 are left as they were.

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

## Checked for v0.1.0 (scratch, not in this repo)

- **Answers:** `run --lib <pdf-lint's 8152 library>` on all 12 sets, every
  answer byte for byte as recorded.
- **Cases:** `cases` regenerates all 12 sets into temporary folders, byte
  for byte; a changed case file is caught.
- **Builds:** 8111, 8125, 8138, 8165, 8179, 8193 and 8206 fetched fresh
  (with `--allow-unverified`, as gh 2.46 can't verify) and compatible; 8152
  fetched fresh against the lock.
- **Probes:** the reviewer's p1 to p9 and both differential sets, run
  against copies, with a probe build whose URL can be overridden for p6 and
  p7.
- **`just ci`** passes.

## The port

All 32 kinds are in `src/kinds.rs`' registry. Two changes the reference
lacked were ported (`e9befc6d`: pins read `tests/`; `9cdc41e0`: `.objects`
through `bodies`). Python's output was matched for `run`, `record`,
`cases`, `pins` and the bump preview (`--build 8206` with a `.differs`).

## Decisions

- **pdfium-render `=0.9.6`, `pdfium_8125`, without `thread_safe`.** The
  tool is single-threaded (one thread of its own, for its stack), and the
  feature's global lock would deadlock a form callback that calls into
  PDFium.
- **`compat/`:** holds a build to the 462 symbols the bindings bind and to
  217 declarations from 8152's headers. There is no override.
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
- Removing `oracle/` from pdf-lint, and pdf-lint's own config and lock
  (drafts in `examples/pdf-lint`, `library_sha256` added).
- Weekly bumps.
- A remote: the repository URL in Cargo.toml and README.md is
  `sheaf-pdf/pdfium-oracle`, assumed.
