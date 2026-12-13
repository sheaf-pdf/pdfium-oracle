#!/usr/bin/env bash
# newest.sh TGZ OUT: a pdfium-binaries build checked and asked the ported
# kinds. TGZ is pdfium-linux-x64.tgz as downloaded; OUT a new, empty folder.
#
# The archive's attestation is verified first (`gh attestation verify`, gh
# 2.49 or later, named by $GH where `gh` is older); nothing is unpacked or
# loaded if it fails. Then the library is loaded with no GitHub token in the
# environment, by pdfium-oracle and by pdfium.py, and each answer compared
# with chromium-8152.txt, and pdfium-oracle's with pdfium.py's.
#
# Run from the pdfium-oracle checkout after `cargo build --release`.
# $PDF_LINT names the pdf-lint checkout whose oracle and sets are read.
set -euo pipefail
tgz=$1
out=$2
gh=${GH:-gh}
pdf_lint=${PDF_LINT:-/home/greg/repos/pdf-lint-cff-font}
kinds="number fonts-boxes forms-ap"

"$gh" attestation verify "$tgz" --repo bblanchon/pdfium-binaries
sha256sum "$tgz"
mkdir -p "$out/x"
tar -xzf "$tgz" -C "$out/x"
cat "$out/x/VERSION"
lib=$out/x/lib/libpdfium.so

for set in pdf-tokenizer pdf-fonts pdf-forms; do
    dir=$pdf_lint/crates/$set/tests/pdfium
    env -u GH_TOKEN -u GITHUB_TOKEN target/release/pdfium-oracle run "$lib" "$dir" > "$out/rs-$set.txt"
    env -u GH_TOKEN -u GITHUB_TOKEN python3 -I -B "$pdf_lint/oracle/pdfium.py" run "$lib" "$dir" > "$out/py-$set.txt"
    echo "== $set: pdfium-oracle against chromium-8152.txt"
    python3 -I tools/compare.py "$dir" "$out/rs-$set.txt" $kinds
    echo "== $set: pdfium-oracle against pdfium.py, both on this build"
    AGAINST=$out/py-$set.txt python3 -I tools/compare.py "$dir" "$out/rs-$set.txt" $kinds
done
