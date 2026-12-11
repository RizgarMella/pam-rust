"""Generate random MATSim (v12) plans files for differential testing against cml-pam.

    python gen_plans.py OUT_DIR N [SEED]

Each case is a directory with plans.xml and options.json. The plans are
varied on purpose: typed attributes, numeric and text household ids
(including 0), routes of each kind, public transport chains, unselected
plans, missing times and days that run past midnight.
"""
import json, os, random, sys
from xml.sax.saxutils import escape, quoteattr

out, n = sys.argv[1], int(sys.argv[2])
seed = int(sys.argv[3]) if len(sys.argv) > 3 else 0
ACTS = ["home", "work", "shop", "education", "visit", "leisure", "escort", "other"]
MODES = ["car", "bus", "walk", "bike", "train"]
LINKS = [f"{a}-{b}" for a in range(1, 7) for b in range(1, 7) if a != b]

def hms(seconds):
    seconds = int(seconds)
    return f"{seconds // 3600:02d}:{seconds % 3600 // 60:02d}:{seconds % 60:02d}"

for case in range(n):
    rng = random.Random(seed * 100003 + case)
    d = os.path.join(out, f"case_{case:04d}")
    os.makedirs(d, exist_ok=True)
    hid_kind = rng.choice(["int", "int", "str", "none", "mixed"])
    lines = ['<?xml version="1.0" encoding="utf-8"?>', '<!DOCTYPE population SYSTEM "http://www.matsim.org/files/dtd/population_v6.dtd">', "<population>"]
    grouped = rng.random() < 0.7
    people = []
    for h in range(rng.randint(2, 8)):
        for _ in range(rng.randint(1, 3)):
            people.append(h)
    if not grouped:
        rng.shuffle(people)
    for i, h in enumerate(people):
        pid = str(i) if rng.random() < 0.7 else f"p{i}"
        lines.append(f"<person id={quoteattr(pid)}>")
        attrs = []
        if hid_kind == "int" or (hid_kind == "mixed" and h % 2 == 0):
            attrs.append(("hid", "java.lang.Integer", str(h)))
        elif hid_kind == "str" or hid_kind == "mixed":
            attrs.append(("hid", "java.lang.String", f"h{h}" if rng.random() < 0.8 else str(h)))
        if rng.random() < 0.9: attrs.append(("subpopulation", "java.lang.String", rng.choice(["rich", "poor", "a & b", "<x>"])))
        if rng.random() < 0.7: attrs.append(("age", "java.lang.Integer", str(rng.randint(0, 90))))
        if rng.random() < 0.5: attrs.append(("income", "java.lang.Double", repr(round(rng.uniform(0, 9), rng.randint(0, 6)))))
        if rng.random() < 0.4: attrs.append(("licence", "java.lang.Boolean", rng.choice(["true", "false", "True"])))
        rng.shuffle(attrs)
        if attrs:
            lines.append("  <attributes>")
            for name, cls, value in attrs:
                lines.append(f'    <attribute name="{name}" class="{cls}">{escape(value)}</attribute>')
            lines.append("  </attributes>")
        plans = 1 + (rng.random() < 0.3) + (rng.random() < 0.1)
        for k in range(plans):
            sel = "yes" if k == 0 else "no"
            score = f' score="{round(rng.uniform(-50, 200), 3)}"' if rng.random() < 0.5 else ""
            lines.append(f'  <plan selected="{sel}"{score}>')
            t = rng.randint(5, 9) * 3600 + rng.choice([0, 900, 1800, 2717])
            stops = rng.choice([0, 1, 1, 2, 2, 3, 4, 6])
            home = (rng.uniform(0, 9000), rng.uniform(0, 6000), rng.choice(LINKS))
            where = home
            def act(kind, loc, end):
                x, y, link = loc
                xy = f' x="{x:.2f}" y="{y:.2f}"' if rng.random() < 0.97 else f' x="{int(x)}" y="{int(y)}"'
                lk = f' link="{link}"' if rng.random() < 0.8 else ""
                e = f' end_time="{hms(end)}"' if end is not None else ""
                lines.append(f'    <activity type="{kind}"{lk}{xy}{e}/>')
            act("home", home, t if stops else (None if rng.random() < 0.7 else 24 * 3600))
            for s in range(stops):
                last = s == stops - 1
                kind = "home" if last and rng.random() < 0.85 else rng.choice(ACTS)
                dest = home if kind == "home" else (rng.uniform(0, 9000), rng.uniform(0, 6000), rng.choice(LINKS))
                mode = rng.choice(MODES)
                dur = rng.choice([0, 300, 600, 900, 1800, 2700, rng.randint(60, 5400)])
                def leg(m, trav, route):
                    dep = f' dep_time="{hms(t)}"' if rng.random() < 0.9 else ""
                    tt = f' trav_time="{hms(trav)}"' if rng.random() < 0.95 else ""
                    inner = []
                    if rng.random() < 0.6:
                        inner.append("      <attributes>")
                        inner.append(f'        <attribute name="routingMode" class="java.lang.String">{m}</attribute>')
                        if rng.random() < 0.3: inner.append(f'        <attribute name="enterVehicleTime" class="java.lang.Double">{float(t)}</attribute>')
                        inner.append("      </attributes>")
                    if route: inner.append(route)
                    if inner:
                        lines.append(f'    <leg mode="{m}"{dep}{tt}>'); lines.extend(inner); lines.append("    </leg>")
                    else:
                        lines.append(f'    <leg mode="{m}"{dep}{tt}/>')
                dist = round(abs(dest[0] - where[0]) + abs(dest[1] - where[1]) + rng.uniform(0, 500), 3)
                if mode in ("bus", "train") and rng.random() < 0.6:
                    # access walk, transit leg, egress walk, joined by pt interaction activities
                    a = max(60, dur // 5)
                    leg("walk", a, f'      <route type="generic" start_link="{where[2]}" end_link="{where[2]}" trav_time="{hms(a)}" distance="{round(dist * 0.1, 2)}"></route>')
                    t += a; act("pt interaction", (where[0] + 20, where[1], where[2]), None if rng.random() < 0.5 else t)
                    main = max(60, dur - 2 * a)
                    js = '{"transitRouteId":"r%d","boardingTime":"%s","transitLineId":"l%d","accessFacilityId":"s%d","egressFacilityId":"s%d"}' % (rng.randint(1, 3), hms(t), rng.randint(1, 3), rng.randint(1, 9), rng.randint(1, 9))
                    leg("pt" if rng.random() < 0.7 else mode, main, f'      <route type="default_pt" start_link="{where[2]}" end_link="{dest[2]}" trav_time="{hms(main)}" distance="{round(dist * 0.8, 2)}">{js}</route>')
                    t += main; act("pt interaction", (dest[0] - 20, dest[1], dest[2]), None if rng.random() < 0.5 else t)
                    leg("walk", a, f'      <route type="generic" start_link="{dest[2]}" end_link="{dest[2]}" trav_time="{hms(a)}" distance="{round(dist * 0.1, 2)}"></route>')
                    t += a
                else:
                    r = rng.random()
                    if r < 0.45:
                        path = [where[2]] + [rng.choice(LINKS) for _ in range(rng.randint(0, 5))] + [dest[2]]
                        veh = f' vehicleRefId="{pid}_car"' if mode == "car" and rng.random() < 0.5 else ""
                        route = f'      <route type="links" start_link="{where[2]}" end_link="{dest[2]}" trav_time="{hms(dur)}" distance="{dist}"{veh}>{" ".join(path)}</route>'
                    elif r < 0.8:
                        route = f'      <route type="generic" start_link="{where[2]}" end_link="{dest[2]}" trav_time="{hms(dur)}" distance="{dist}"></route>'
                    else:
                        route = None
                    leg(mode, dur, route)
                    t += dur
                where = dest
                stay = rng.choice([0, 600, 1800, 3600, 7200, 14400, 28800, rng.randint(0, 30000)])
                if last:
                    act(kind, dest, None if rng.random() < 0.8 else t + stay)
                else:
                    t += stay
                    act(kind, dest, t)
            lines.append("  </plan>")
        lines.append("</person>")
    lines.append("</population>")
    open(os.path.join(d, "plans.xml"), "w").write("\n".join(lines) + "\n")
    json.dump({"seed": case, "sample": rng.choice([0.5, 1.5, 2.0, 3.3]), "weight": rng.choice([1, 3, 10]), "household_key": rng.choice(["hid", "hid", None])}, open(os.path.join(d, "options.json"), "w"))
