# pdfium-oracle's checks. `just ci` runs them all, as CI does.

msrv := "1.92"

default: ci

# Formatting, as rustfmt.toml has it.
fmt:
    cargo fmt --all -- --check

# Clippy, every warning an error.
clippy:
    cargo clippy --locked --all-targets -- -D warnings

# The tests: the live ones ask the oracle's own set of the pinned PDFium,
# where `just pdfium` has fetched it, and are skipped where it hasn't.
test:
    cargo test --locked

# The pinned build, fetched and verified into target/pdfium-<build>/.
pdfium:
    cargo run --locked --release -- fetch

# A build with the MSRV's toolchain.
msrv:
    cargo +{{ msrv }} build --locked --all-targets

ci: fmt clippy pdfium test msrv
