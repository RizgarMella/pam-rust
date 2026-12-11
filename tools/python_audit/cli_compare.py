"""Run both command line tools over generated plans files and compare outputs.

    python cli_compare.py CASES_DIR WORK_DIR PYTHON_PAM RUST_PAM [N]

CASES_DIR comes from gen_plans.py. Every file each command writes must be
identical (apart from the creation timestamp), and the two tools must agree
on success or failure.
"""
import collections, os, subprocess, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
cases, work, py, rs = sys.argv[1:5]
limit = int(sys.argv[5]) if len(sys.argv) > 5 else 20
here = os.path.dirname(os.path.abspath(__file__))
data = os.path.join(here, "..", "data")
boundary, network = os.path.abspath(os.path.join(data, "boundary.geojson")), os.path.abspath(os.path.join(data, "network.geojson"))

def body(path):
    return b"\n".join(l for l in open(path, "rb").read().split(b"\n") if not l.startswith(b"<!--Created"))
def tree(root):
    out = {}
    for d, _, fs in os.walk(root):
        for f in fs:
            out[os.path.relpath(os.path.join(d, f), root)] = os.path.join(d, f)
    return out
def facts(text):
    out, section, attribute, header = [], "", "", None
    for l in text.splitlines():
        if l.startswith("Attribute: "): attribute = l
        elif l.startswith("|"):
            cells = [c.strip() for c in l.strip("|").split("|")]
            if header is None: header = cells
            else: out += [f"{section}|{cells[0]}|{h}={c}" for h, c in zip(header[1:], cells[1:])]
        elif ": {" in l and l.endswith("}"):
            k, v = l.split(": {", 1); out.append(f"{attribute} {k}: {sorted(v[:-1].split(', '))}")
        elif not l.startswith("+"):
            if l.strip(): section = l; out.append(l)
            header = None
    return sorted(out)

counts, problems = collections.Counter(), []
for name in sorted(os.listdir(cases))[:limit]:
    plans = os.path.abspath(os.path.join(cases, name, "plans.xml"))
    commands = {
        "summary": ["report", "summary", plans, "--text", "-h", "hid", "-k", "subpopulation"],
        "benchmarks": ["report", "benchmarks", plans, "bm", "-s", "0.5"],
        "sample": ["sample", plans, "sample", "-s", "1.5", "--seed", "11", "-h", "hid"],
        "combine": ["combine", plans, "-o", "combined.xml", "-f", "-h", "hid", "--keep_non_selected"],
        "crop": ["crop", plans, boundary, "crop", "-h", "hid"],
        "wipe_all": ["wipe-all-links", plans, "wiped.xml"],
        "wipe": ["wipe-links", plans, "wiped.xml", "1-2", "3-4", "--keep_non_selected"],
        "snap": ["snap-facilities", plans, "snapped.xml", network],
    }
    for tag, args in commands.items():
        results = {}
        for side, exe in (("py", py), ("rs", rs)):
            cwd = os.path.join(work, side, name, tag)
            os.makedirs(cwd, exist_ok=True)
            r = subprocess.run([exe] + args, cwd=cwd, capture_output=True, text=True)
            results[side] = (r.returncode == 0, r.stdout, tree(cwd), r.stderr[-300:])
        (pok, pout, pfiles, perr), (rok, rout, rfiles, rerr) = results["py"], results["rs"]
        if pok != rok:
            counts[f"{tag}: one tool fails ({'python' if not pok else 'rust'})"] += 1
            problems.append((name, tag, "python ok" if pok else "rust ok", (perr if not pok else rerr).strip().splitlines()[-1:] ))
            continue
        if not pok:
            counts[f"{tag}: both fail"] += 1; continue
        same = set(pfiles) == set(rfiles) and all(body(pfiles[f]) == body(rfiles[f]) for f in pfiles)
        if tag == "summary": same = same and facts(pout) == facts(rout)
        counts[f"{tag}: {'identical' if same else 'DIFFERENT'}"] += 1
        if not same: problems.append((name, tag, sorted(set(pfiles) ^ set(rfiles)) or [f for f in pfiles if body(pfiles[f]) != body(rfiles[f])][:3]))
for k, v in sorted(counts.items()): print(f"{v:5d}  {k}")
for p in problems[:20]: print("  ", *p)
