#!/usr/bin/env python3
"""Side by side benchmark: this crate's `pam` against the Python package's.

Generates synthetic populations of several sizes and shapes, runs the same
commands with both tools, and records the time each took and the most
memory it used. Needs nothing beyond the Python standard library.

    cargo build --release --features all-formats --bins --examples
    python3 tools/benchmark/run.py --out bench_results \\
        [--python-pam /path/to/venv/bin/pam] [--households 5000,25000,50000]

Without --python-pam only the Rust tool is measured. To get the Python
tool: `pip install cml-pam==0.4.0` into a virtual environment, and pass
that environment's `pam`.

Writes results.csv (one row per run) and RESULTS.md (the comparison).
"""
import argparse, csv, os, platform, re, shutil, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))

def commands(plans, boundary, network):
    """The commands measured: name -> arguments, the same for both tools. OUT is a scratch folder."""
    return {
        "summary": ["report", "summary", plans, "--text", "-h", "hid"],
        "benchmarks": ["report", "benchmarks", plans, "OUT/benchmarks"],
        "sample 50%": ["sample", plans, "OUT/sample", "-s", "0.5", "--seed", "1", "-h", "hid"],
        "combine": ["combine", plans, "-o", "OUT/combined.xml", "-f", "-h", "hid"],
        "crop": ["crop", plans, boundary, "OUT/crop", "-h", "hid"],
        "wipe links": ["wipe-all-links", plans, "OUT/wiped.xml"],
        "snap": ["snap-facilities", plans, "OUT/snapped.xml", network],
    }

def measure(measure_bin, program, args, scratch, timeout):
    shutil.rmtree(scratch, ignore_errors=True)
    os.makedirs(scratch)
    args = [a.replace("OUT", scratch) for a in args]
    try:
        done = subprocess.run([measure_bin, program, *args], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                              text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return {"seconds": timeout, "peak_mb": None, "ok": False, "note": "timed out"}
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    found = re.search(r"MEASURE seconds=([\d.]+) peak_mb=([\d.]+) exit=(\d+)", done.stderr)
    if not found:
        return {"seconds": None, "peak_mb": None, "ok": False, "note": "could not measure"}
    ok = found.group(3) == "0"
    note = "" if ok else (done.stderr.strip().splitlines()[-2][:120] if len(done.stderr.strip().splitlines()) > 1 else "failed")
    return {"seconds": float(found.group(1)), "peak_mb": float(found.group(2)), "ok": ok, "note": note}

def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--out", default="bench_results")
    p.add_argument("--households", default="5000,25000,50000", help="sizes to generate, in households (about 2.3 people each)")
    p.add_argument("--python-pam", help="the Python package's pam command; left out, only Rust is measured")
    p.add_argument("--target", default=os.path.join(ROOT, "target", "release"), help="where the Rust build is")
    p.add_argument("--timeout", type=int, default=3600, help="seconds allowed for one run")
    p.add_argument("--shapes", default="routes,lean,scattered", help="which shapes of population to run")
    a = p.parse_args()

    rust = os.path.join(a.target, "pam")
    make = os.path.join(a.target, "examples", "make_population")
    measure_bin = os.path.join(a.target, "examples", "measure")
    for needed in (rust, make, measure_bin):
        if not os.path.exists(needed):
            sys.exit(f"{needed} is missing: run `cargo build --release --features all-formats --bins --examples` first")
    os.makedirs(a.out, exist_ok=True)
    data, scratch = os.path.join(a.out, "data"), os.path.join(a.out, "scratch")
    os.makedirs(data, exist_ok=True)
    sizes = [int(s) for s in a.households.split(",")]
    middle = sizes[len(sizes) // 2]
    # shape -> (generator flags, sizes it is run at, what it is)
    shapes = {
        "routes": (["--routes", "--unselected", "1"], sizes, "with network routes and one unselected plan each (like MATSim output)"),
        "lean": ([], [middle], "selected plans only, no routes (like MATSim input)"),
        "scattered": (["--routes", "--unselected", "1", "--scatter"], [middle], "as the first, with each household's people apart in the file"),
    }
    tools = {"rust": [rust], "rust 1 thread": [rust, "--threads", "1"]}
    if a.python_pam:
        tools["python"] = [a.python_pam]

    rows = []
    for shape in a.shapes.split(","):
        flags, shape_sizes, _ = shapes[shape]
        for households in shape_sizes:
            plans = os.path.join(data, f"{shape}_{households}.xml")
            boundary, network = os.path.join(data, "boundary.geojson"), os.path.join(data, "network.geojson")
            made = subprocess.run([make, plans, "--households", str(households), "--seed", "1", "--boundary", boundary,
                                   "--network", network, *flags], stderr=subprocess.PIPE, text=True, check=True)
            people = int(made.stderr.split()[0])
            size_mb = os.path.getsize(plans) / 1e6
            for command, args in commands(plans, boundary, network).items():
                for tool, program in tools.items():
                    result = measure(measure_bin, program[0], program[1:] + args, scratch, a.timeout)
                    rows.append({"shape": shape, "households": households, "people": people, "file_mb": round(size_mb, 1),
                                 "command": command, "tool": tool, **result})
                    shown = f"{result['seconds']} s, {result['peak_mb']} MB" if result["ok"] else f"FAILED ({result['note']})"
                    print(f"{shape:9} {people:>8} people  {command:11} {tool:13} {shown}", flush=True)
            os.remove(plans)

    with open(os.path.join(a.out, "results.csv"), "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)

    def cell(r):
        if r is None: return "not run"
        if not r["ok"]: return "failed" if r["note"] != "timed out" else "timed out"
        return f"{r['seconds']:.1f} s, {r['peak_mb']:,.0f} MB"
    def ratio(py, rs, key):
        if not (py and rs and py["ok"] and rs["ok"] and rs[key]): return ""
        return f"{py[key] / rs[key]:,.0f}x" if py[key] / rs[key] >= 10 else f"{py[key] / rs[key]:.1f}x"
    lines = ["# Benchmark results", "",
             f"Run on {time.strftime('%Y-%m-%d')}: {platform.system()} {platform.machine()}, {os.cpu_count()} cores, "
             f"{os.sysconf('SC_PAGE_SIZE') * os.sysconf('SC_PHYS_PAGES') / 1e9:.0f} GB of memory. One run of each; "
             "times vary by a few percent from run to run.", "",
             "Each cell is the time taken and the most memory used. \"Faster\" and \"less memory\" compare the Python "
             "package with this crate at its default settings.", ""]
    index = {(r["shape"], r["households"], r["command"], r["tool"]): r for r in rows}
    for shape in a.shapes.split(","):
        for households in shapes[shape][1]:
            some = next(r for r in rows if r["shape"] == shape and r["households"] == households)
            lines += [f"## {some['people']:,} people, {shapes[shape][2]}", "", f"A {some['file_mb']:,.0f} MB plans file.", "",
                      "| Command | Python | Rust | Rust, 1 thread | Faster | Less memory |", "| --- | --- | --- | --- | --- | --- |"]
            for command in commands("", "", ""):
                py, rs, r1 = (index.get((shape, households, command, t)) for t in ("python", "rust", "rust 1 thread"))
                lines.append(f"| {command} | {cell(py)} | {cell(rs)} | {cell(r1)} | {ratio(py, rs, 'seconds')} | {ratio(py, rs, 'peak_mb')} |")
            lines.append("")
    failed = [r for r in rows if not r["ok"]]
    if failed:
        lines += ["## Runs that failed", ""] + [f"- {r['tool']}, {r['command']}, {r['shape']} {r['people']:,} people: {r['note']}" for r in failed] + [""]
    with open(os.path.join(a.out, "RESULTS.md"), "w") as f:
        f.write("\n".join(lines))
    shutil.rmtree(data, ignore_errors=True)
    print(f"\nWrote {a.out}/results.csv and {a.out}/RESULTS.md")

if __name__ == "__main__":
    main()
