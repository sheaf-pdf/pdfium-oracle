"""pdfium-oracle's generator shim: a set's cases.py run, and the cases it
returns written into a folder, cases/NAME.EXT and cases.tsv. The tool
runs it as `python3 -I -B -c SHIM SET OUT`, from the config's folder, and
checks what it writes (names unique, ignoring case too) itself.

cases.py's `cases()` returns (name, kind, {ext: bytes}) for each case; it
is loaded by its own path, so that it reads the files beside it through
its `__file__`."""

import importlib.util
import os
import sys

sys.dont_write_bytecode = True


def load_generator(folder):
    path = os.path.join(folder, "cases.py")
    spec = importlib.util.spec_from_file_location("cases", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.cases()


def write_cases(folder, out):
    cases = load_generator(folder)
    os.makedirs(os.path.join(out, "cases"), exist_ok=True)
    lines = ["# name\tkind\tfiles"]
    for name, kind, files in cases:
        written = []
        for ext in sorted(files):
            file = "%s.%s" % (name, ext)
            with open(os.path.join(out, "cases", file), "wb") as f:
                f.write(files[ext])
            written.append(file)
        lines.append("%s\t%s\t%s" % (name, kind, ",".join(written)))
    with open(os.path.join(out, "cases.tsv"), "w", newline="\n") as f:
        f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("write_cases: SET OUT")
    write_cases(sys.argv[1], sys.argv[2])
