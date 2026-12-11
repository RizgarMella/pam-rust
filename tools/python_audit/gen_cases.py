"""Generate random travel diaries for differential testing against cml-pam.

    python gen_cases.py OUT_DIR N [SEED]

Each case is a directory with trips.csv, persons.csv, hhs.csv and options.json.
The diaries are valid but deliberately varied: empty days, zero length
activities, days running past midnight, missing values, text and numeric ids.
"""
import json, os, random, sys

out, n = sys.argv[1], int(sys.argv[2])
seed = int(sys.argv[3]) if len(sys.argv) > 3 else 0
PURPOSES = ["work", "shop", "education", "visit", "escort", "leisure", "other", "home"]
MODES = ["car", "bus", "walk", "bike", "train", "car"]
ZONES = ["a", "b", "c"]

for case in range(n):
    rng = random.Random(seed * 100003 + case)
    d = os.path.join(out, f"case_{case:04d}")
    os.makedirs(d, exist_ok=True)
    text_ids = rng.random() < 0.3
    with_freq = rng.random() < 0.85
    float_freq = rng.random() < 0.3
    trips, persons, hhs = [], [], []
    pid_n = 0
    for h in range(rng.randint(2, 9)):
        hid = f"h{h}" if text_ids else h
        hzone = rng.choice(ZONES)
        hhs.append((hid, rng.randint(0, 3), hzone, rng.choice(["flat", "house", ""])))
        for _ in range(rng.randint(1, 4)):
            pid = f"p{pid_n}" if text_ids else pid_n
            pid_n += 1
            income = rng.choice([round(rng.uniform(0, 5), 2), "", 0.0, 3])
            persons.append((pid, hid, rng.randint(5, 85), rng.choice(["m", "f"]), income, rng.choice(["rich", "poor", "medium"]), rng.choice(["a & b", "<x>", 'q"uote', "é", "plain", ""])))
            freq = round(rng.uniform(0.5, 30), 2) if float_freq else rng.randint(1, 40)
            t = rng.randint(200, 700)
            zone = hzone
            count = rng.choice([0, 1, 2, 2, 3, 3, 4, 5, 6])
            for seq in range(count):
                last = seq == count - 1
                purp = "home" if (last and rng.random() < 0.8) else rng.choice(PURPOSES)
                dzone = hzone if purp == "home" else rng.choice(ZONES)
                dur = rng.choice([0, 5, 10, 15, 30, 45, 60, 90, rng.randint(1, 120)])
                tst, tet = t, t + dur
                trips.append((pid, hid, seq, hzone, zone, dzone, purp, rng.choice(MODES), tst, tet, freq))
                zone = dzone
                t = tet + rng.choice([0, 10, 30, 60, 120, 240, 480, rng.randint(0, 600)])
    with open(os.path.join(d, "trips.csv"), "w") as f:
        cols = ["pid", "hid", "seq", "hzone", "ozone", "dzone", "purp", "mode", "tst", "tet"] + (["freq"] if with_freq else [])
        f.write(",".join(cols) + "\n")
        for r in trips:
            f.write(",".join(str(x) for x in r[: len(cols)]) + "\n")
    # the same trips with the activity at each end stated, for the from-to parser
    with open(os.path.join(d, "trips_ft.csv"), "w") as f:
        cols = ["pid", "hid", "seq", "hzone", "ozone", "dzone", "oact", "dact", "mode", "tst", "tet"] + (["freq"] if with_freq else [])
        f.write(",".join(cols) + "\n")
        previous = {}
        for r in trips:
            pid, hid, seq, hzone, ozone, dzone, purp, mode, tst, tet, freq = r
            oact = previous.get(pid, "home")
            previous[pid] = purp
            row = [pid, hid, seq, hzone, ozone, dzone, oact, purp, mode, tst, tet] + ([freq] if with_freq else [])
            f.write(",".join(str(x) for x in row) + "\n")
    with open(os.path.join(d, "persons.csv"), "w") as f:
        f.write("pid,hid,age,gender,income,subpopulation,job\n")
        for r in persons:
            f.write(",".join('"' + str(x).replace('"', '""') + '"' if isinstance(x, str) and ('"' in x or "," in x) else str(x) for x in r) + "\n")
    with open(os.path.join(d, "hhs.csv"), "w") as f:
        f.write("hid,cars,hzone,dwelling\n")
        for r in hhs:
            f.write(",".join(str(x) for x in r) + "\n")
    json.dump({"tour_based": rng.random() < 0.75, "seed": case, "sample": rng.choice([0.5, 1.5, 2.0, 3.3]), "weight": rng.choice([1, 3, 10])}, open(os.path.join(d, "options.json"), "w"))
