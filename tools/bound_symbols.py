"""bound_symbols.py DYNAMIC_BINDINGS_RS FEATURE...: the symbols pdfium-render's
DynamicPdfiumBindings::new binds (each a hard error if missing) under the given
cargo features, one per line."""
import re, sys

src = open(sys.argv[1], encoding="utf-8").read()
features = set(sys.argv[2:])
start = src.index("pub fn new(library: Library)")
body = src[start:]
body = body[:body.index("\n    }\n")]

def evaluate(expr):
    expr = expr.strip()
    m = re.fullmatch(r'feature\s*=\s*"([^"]+)"', expr)
    if m:
        return m.group(1) in features
    m = re.fullmatch(r'(any|all|not)\s*\((.*)\)', expr, re.S)
    if not m:
        raise SystemExit("cfg %r not understood" % expr)
    op, inner = m.groups()
    parts, depth, cur = [], 0, ""
    for ch in inner:
        if ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
        if ch == "," and depth == 0:
            parts.append(cur); cur = ""
        else:
            cur += ch
    if cur.strip():
        parts.append(cur)
    vals = [evaluate(p) for p in parts]
    return any(vals) if op == "any" else all(vals) if op == "all" else not vals[0]

pattern = re.compile(r'((?:\s*#\[cfg\((?:[^\[\]]|\n)*?\)\]\s*)*)\s*extern_\w+:\s*\(?\*\(?\s*Self::bind\(\s*&library,\s*"(\w+)"', re.S)
names = []
for m in pattern.finditer(body):
    cfgs = re.findall(r'#\[cfg\(((?:[^\[\]]|\n)*?)\)\]', m.group(1))
    if all(evaluate(c) for c in cfgs):
        names.append(m.group(2))
total = len(re.findall(r'Self::bind\(\s*&library', body))
sys.stderr.write("%d bind calls in new(), %d matched, %d active\n" % (total, len(pattern.findall(body)), len(names)))
print("\n".join(sorted(set(names))))
