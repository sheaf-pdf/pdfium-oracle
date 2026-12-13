"""compare.py SET OUT [KIND...]: each case of SET's cases.tsv of the given
kinds, OUT's answer (a `run`'s output) against the set's chromium-8152.txt, or
the answers file $AGAINST names: equal byte for byte, equal only under
pdfium.py's words_agree (numbers as f32), or otherwise (or missing). $SHOW
cases that aren't equal are printed (5 by default). Run as `python3 -I`."""
import struct, sys, os, collections

def read_answers(path):
    out = {}
    with open(path, encoding="utf-8") as f:
        for line in f:
            if line.startswith("#") or not line.strip():
                continue
            name, text = line.rstrip("\n").split("\t", 1)
            out[name] = text
    return out

def words_agree(a, b):
    a, b = a.split(), b.split()
    if len(a) != len(b):
        return False
    for x, y in zip(a, b):
        if x == y:
            continue
        try:
            fx, fy = (struct.unpack("<f", struct.pack("<f", float(v)))[0] for v in (x, y))
        except (ValueError, OverflowError):
            return False
        if not (fx == fy or (fx != fx and fy != fy)):
            return False
    return True

folder, out_path = sys.argv[1], sys.argv[2]
kinds = set(sys.argv[3:])
show = int(os.environ.get("SHOW", "5"))
recorded = read_answers(os.environ.get("AGAINST") or os.path.join(folder, "chromium-8152.txt"))
got = read_answers(out_path)
stats = collections.defaultdict(lambda: [0, 0, 0, 0])
shown = 0
with open(os.path.join(folder, "cases.tsv"), encoding="utf-8") as f:
    for line in f:
        if line.startswith("#") or not line.strip():
            continue
        name, kind, _ = line.rstrip("\n").split("\t")
        if kinds and kind not in kinds:
            continue
        s = stats[kind]
        s[0] += 1
        if name not in got:
            s[3] += 1
            if shown < show:
                print("MISSING", name)
                shown += 1
        elif got[name] == recorded[name]:
            s[1] += 1
        elif words_agree(got[name], recorded[name]):
            s[2] += 1
            if shown < show:
                print("F32", name, "\n  rec:", recorded[name][:300], "\n  got:", got[name][:300])
                shown += 1
        else:
            s[3] += 1
            if shown < show:
                print("DIFF", name, "\n  rec:", recorded[name][:300], "\n  got:", got[name][:300])
                shown += 1
for kind, (n, exact, f32, diff) in sorted(stats.items()):
    print("%-16s cases %4d  exact %4d  f32-only %4d  differ/missing %4d" % (kind, n, exact, f32, diff))
