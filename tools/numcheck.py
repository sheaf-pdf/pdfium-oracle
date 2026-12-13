"""numcheck.py TOOL: num against "%.9g" over random and edge doubles."""
import random, struct, subprocess, sys
random.seed(8152)
def f32(x): return struct.unpack("<f", struct.pack("<f", x))[0]
vals = []
for _ in range(400000):  # every class of binary32, widened
    vals.append(struct.unpack("<f", struct.pack("<I", random.getrandbits(32)))[0])
for _ in range(400000):  # every class of binary64
    vals.append(struct.unpack("<d", struct.pack("<Q", random.getrandbits(64)))[0])
for _ in range(400000):  # f32 differences as the boxes take them
    a = f32(random.uniform(-2000, 2000)); b = f32(a + random.uniform(-50, 50))
    vals.append(a - b); vals.append(a - 100)
for _ in range(200000):  # near rounding edges of nine digits
    e = random.randint(-12, 12); m = random.randint(10**8, 10**9 - 1)
    for d in (-1e-6, -0.5, 0.5, 0.4999999, 0.5000001):
        vals.append((m + d) * 10.0 ** (e - 8))
for k in range(-1100, 1024):
    vals.append(2.0 ** k if k > -1075 else 0.0); vals.append(-(2.0 ** k) if k > -1075 else -0.0)
vals += [0.0, -0.0, float("inf"), -float("inf"), float("nan"), 1e-4, 9.9999999949e-5, 9.99999995e-5, 999999999.5, 99999999.95]
bits = "\n".join("%016x" % struct.unpack("<Q", struct.pack("<d", v))[0] for v in vals) + "\n"
got = subprocess.run([sys.argv[1], "num"], input=bits.encode(), capture_output=True, check=True).stdout.decode().split("\n")
bad = [(v, "%.9g" % v, g) for v, g in zip(vals, got) if "%.9g" % v != g]
print("values", len(vals), "differ", len(bad))
for b in bad[:10]: print(b)
