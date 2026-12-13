# Progress: O1, the Rust port of pdfium.py

**Status: done at v0.1.0.** Every kind of `oracle/pdfium.py` and the check
of `oracle/cmyk_lut.py` are ported. Each of the 12 consumer sets answers
byte for byte as recorded at chromium/8152:

- pdf-lint's 11 sets, 3,636 cases;
- ccitt's set, 152 cases;
- keyed-reads' pdf-objects set, 341 cases, with the `.objects` files of
  `mediabox`, `kids` and `info`.

## Ported

All 32 kinds are in `src/kinds.rs`' registry. The commands are `run`,
`check`, `record`, `ask`, `cases`, `pins`, `fetch`, `cmyk-lut`, `kinds` and
`compat`.

Two changes the reference lacked are also ported:

- `e9befc6d`: pins read `tests/`.
- `9cdc41e0`: `.objects` through `bodies`.

## Checked (scratch, not in this repo)

- **Python control:** `pdfium.py run` from the cff tree. Every set matches
  its record.
- **Answers:** `run` and `record` against every set. Byte-identical to the
  records and to Python's output.
- **Cases:** every set's generator is held to its `cases/` and `cases.tsv`.
  The output equals `pdfium.py cases`'.
- **Pins:** `pins` on the cff tree reads 474 files, all at chromium/8152,
  as Python finds.
- **Bump preview:** `check` and `record` with `--build 8206` and a
  `.differs` file give the same output and files as Python.
- **Compatibility:** builds 8111 to 8206 pass; 7834 is refused, as is an
  altered header.
- **Token re-exec:** traced with strace.

## Decisions

- **pdfium-render `=0.9.6`, `pdfium_8125`, without `thread_safe`.** The
  tool is single-threaded, and the feature's global lock would deadlock a
  form callback that calls into PDFium.
- **`compat/`:** holds a build to the 462 symbols the bindings bind and to
  212 declarations from 8152's headers. There is no override.
- **Record headers:** kept as `(oracle/pdfium.py record)`, so that a
  record made at the same build is the same file.
- **The CMYK check's page:** compressed with miniz_oxide. PDFium reads the
  same content, though the bytes differ from zlib's.

## Left for later slices

- The consumers' `pdfium-oracle.toml` and `.lock`. Drafts are in
  `examples/`.
- Removing `oracle/` from pdf-lint.
- Weekly bumps.
- A remote: the repository URL in Cargo.toml and README.md is
  `sheaf-pdf/pdfium-oracle`, assumed.
