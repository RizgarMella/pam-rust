"""Compare the Python and Rust outputs of the differential test.

    python compare.py OUT_PYTHON OUT_RUST
"""
import os, sys, collections
py, rs = sys.argv[1], sys.argv[2]
def files(root):
    out = {}
    for d, _, fs in os.walk(root):
        for f in fs:
            out[os.path.relpath(os.path.join(d, f), root)] = os.path.join(d, f)
    return out
def body(path):
    data = open(path, "rb").read()
    return b"\n".join(l for l in data.split(b"\n") if not l.startswith(b"<!--Created"))
def close(pa, pb, tolerance=1e-9):
    """Same text, with numbers equal to a relative tolerance."""
    ta, tb = open(pa).read().split(), open(pb).read().split()
    if len(ta) != len(tb): return False
    for x, y in zip(ta, tb):
        if x == y: continue
        try: fx, fy = float(x), float(y)
        except ValueError: return False
        if abs(fx - fy) > tolerance * max(1.0, abs(fx), abs(fy)): return False
    return True
import re
TOKEN = re.compile(rb"""[^\s,"'<>=;|()\[\]{}:]+""")
def numerically_equal(pa, pb, tolerance=1e-9):
    """Same text once numbers are compared as numbers: 1e+16 and 1e16, nan and NaN."""
    ta, tb = TOKEN.findall(body(pa)), TOKEN.findall(body(pb))
    if len(ta) != len(tb): return False
    for x, y in zip(ta, tb):
        if x == y: continue
        try: fx, fy = float(x), float(y)
        except ValueError: return False
        if fx != fx and fy != fy: continue
        if abs(fx - fy) > tolerance * max(1.0, abs(fx), abs(fy)): return False
    return True
def summary_facts(path):
    facts, section, attribute, header = [], "", "", None
    for l in open(path, encoding="utf-8").read().splitlines():
        if l.startswith("Attribute: "): attribute = l
        elif l.startswith("|"):
            cells = [c.strip() for c in l.strip("|").split("|")]
            if header is None: header = cells
            else: facts += [f"{section}|{cells[0]}|{h}={c}" for h, c in zip(header[1:], cells[1:])]
        elif ": {" in l and l.endswith("}"):
            k, v = l.split(": {", 1); facts.append(f"{attribute} {k}: {sorted(v[:-1].split(', '))}")
        elif not l.startswith("+"):
            if l.strip(): section = l; facts.append(l)
            header = None
    return sorted(facts)
counts = collections.Counter(); problems = []
for case in sorted(os.listdir(py)):
    a, b = files(os.path.join(py, case)), files(os.path.join(rs, case))
    steps_py_err = {f[:-6] for f in a if f.endswith(".error")}
    steps_rs_err = {f[:-6] for f in b if f.endswith(".error")}
    for s in steps_rs_err - steps_py_err:
        counts["rust fails where python works"] += 1; problems.append((case, s, "RUST ERROR " + open(b[s + ".error"]).read()[:200]))
    for s in steps_py_err - steps_rs_err:
        counts["python fails where rust works"] += 1; counts["python error: " + open(a[s + ".error"]).read().split(":")[0] + " in " + s] += 1
    for s in steps_py_err & steps_rs_err: counts["both fail"] += 1
    for f in sorted(set(a) | set(b)):
        if f.endswith(".error"): continue
        top = f.split(os.sep)[0].split(".")[0]
        step = {"rt": "roundtrip", "rt_csv": "roundtrip", "rt_simplified": "roundtrip", "cropped": "crop", "policy_csv": "policy", "policy2_csv": "policy2"}.get(top, top)
        # a step that failed may still have written some files before it did
        if step in steps_py_err and step in steps_rs_err and f in a and f in b:
            pass
        elif step in steps_py_err or step in steps_rs_err or "roundtrip" in steps_py_err and step == "sample": continue
        if f not in a or f not in b:
            counts["file only on one side"] += 1; problems.append((case, f, "only in " + ("python" if f in a else "rust"))); continue
        if f.endswith(".tol.txt"):
            same = close(a[f], b[f])
        else:
            same = summary_facts(a[f]) == summary_facts(b[f]) if f.endswith("summary.txt") else body(a[f]) == body(b[f])
        if not same and numerically_equal(a[f], b[f]):
            counts["files equal as numbers, written differently"] += 1; continue
        counts["files identical" if same else "files differ"] += 1
        if not same: problems.append((case, f, "DIFFERENT"))
for k, v in sorted(counts.items()): print(f"{v:6d}  {k}")
by = collections.Counter((f.split(os.sep)[0], kind.split(" ")[0]) for _, f, kind in problems)
print("problems by output:", dict(by))
for p in problems[:25]: print("  ", *p)
