"""A small made-up town for the example model: nine zones in a square, travel data between
them, schools, facilities, and a few hundred people with a day each. Nothing here is the
model; it only makes inputs of the kinds a model reads."""
import json, os, random
from array import array

SIDE, WIDTH = 3, 2000.0                       # zones along a side, and the width of one (m)
MODES = ["car", "pt", "bike", "walk"]
NO = -999.0                                   # "cannot be used": exp of it is nothing


def doubles(values):
    return array("d", values).tobytes()


def build(folder, households=120, seed=1):
    rng = random.Random(seed)
    zones = [f"z{i + 1}" for i in range(SIDE * SIDE)]
    corner = [((i % SIDE) * WIDTH, (i // SIDE) * WIDTH) for i in range(len(zones))]
    centre = [(x + WIDTH / 2, y + WIDTH / 2) for x, y in corner]
    n = len(zones)
    km = [[max(0.7, ((ax - bx) ** 2 + (ay - by) ** 2) ** 0.5 / 1000) for bx, by in centre] for ax, ay in centre]
    flat = lambda f: doubles([f(km[o][d]) for o in range(n) for d in range(n)])

    # travel data: every measure the model's formulas read, for every mode
    od_measures = ["time", "distance", "cost", "access", "wait", "avail", "price", "attraction", "workers"]
    full = {
        "time": {"car": lambda k: 3 + 2.0 * k, "pt": lambda k: 6 + 3.0 * k, "bike": lambda k: 4.0 * k, "walk": lambda k: 12.0 * k},
        "distance": {m: (lambda k: k) for m in MODES},
        "cost": {"car": lambda k: 0.2 * k, "pt": lambda k: 1.5 + 0.1 * k, "bike": lambda k: 0.0, "walk": lambda k: 0.0},
        "access": {"car": lambda k: 0.0, "pt": lambda k: 6.0, "bike": lambda k: 0.0, "walk": lambda k: 0.0},
        "wait": {"car": lambda k: 0.0, "pt": lambda k: 5.0, "bike": lambda k: 0.0, "walk": lambda k: 0.0},
        "avail": {"car": lambda k: 0.0, "pt": lambda k: 0.0, "bike": lambda k: 0.0 if k <= 6 else NO,
                  "walk": lambda k: 0.0 if k <= 3 else NO},
    }
    shops = [5 + 10 * (i == n // 2) + (i % 3) for i in range(n)]          # most in the middle

    # people: a household has one or two adults and sometimes children
    trips = {c: [] for c in ["pid", "hid", "seq", "hzone", "ozone", "dzone", "purp", "mode", "tst", "tet", "freq"]}
    names = ["age", "gender", "licence", "car_available", "income", "settlement", "region", "disabled", "married",
             "hours", "household_size", "children", "car_competition"]
    people = {c: [] for c in ["pid", "hid"] + names}
    days = {
        "worker": [[("work", 480), ("home", 1020)], [("work", 480), ("shop", 1020), ("home", 1080)],
                   [("business", 470), ("work", 540), ("home", 1020)], [("work", 480), ("home", 1020), ("visit", 1140), ("home", 1260)],
                   [("work", 500), ("other", 760), ("work", 800), ("home", 1040)]],
        "other": [[("shop", 600), ("home", 700)], [("visit", 620), ("shop", 800), ("home", 900)], [("other", 640), ("home", 760)]],
        "pupil": [[("education", 510), ("home", 930)], [("education", 510), ("other", 940), ("home", 1040)]],
    }
    pid, workers = 0, 0
    for hid in range(1, households + 1):
        home = rng.randrange(n)
        adults, children = rng.choice([1, 2, 2]), rng.choice([0, 0, 1, 2])
        cars = rng.choice([0, 1, 1, 2])
        common = {"income": rng.choice(["low", "middle", "high"]), "settlement": "rural" if home in (0, n - 1) else "urban",
                  "region": "city" if home == n // 2 else "county", "household_size": adults + children, "children": children,
                  "car_competition": cars / adults}
        for k in range(adults + children):
            pid += 1
            adult = k < adults
            works = adult and rng.random() < 0.8
            person = dict(common, age=rng.randrange(20, 70) if adult else rng.randrange(3, 18),
                          gender=rng.choice(["male", "female"]), licence="yes" if adult and rng.random() < 0.8 else "no",
                          car_available="never" if cars == 0 else rng.choice(["always", "sometimes"]),
                          disabled="yes" if rng.random() < 0.05 else "no",
                          married="yes" if adult and adults == 2 else "no", hours=rng.choice(["full-time", "full-time", "part-time"]))
            people["pid"].append(pid), people["hid"].append(hid)
            for name in names:
                people[name].append(person[name])
            day = rng.choice(days["worker" if works else "other" if adult else "pupil"])
            workers += works
            mode = "walk" if not adult else rng.choice(MODES if cars else MODES[1:])
            for seq, (purpose, start) in enumerate(day):
                for c, v in zip(trips, [pid, hid, seq, zones[home], zones[home], zones[home], purpose, mode, start, start + 20, 1]):
                    trips[c].append(v)

    # jobs: the workers wanted in each zone by each mode, adding up to the workers there are
    weight = [1 + 3 * (i == n // 2) + (i % 2) for i in range(n)]
    share = {"car": 0.55, "pt": 0.2, "bike": 0.1, "walk": 0.15}
    wanted = {m: [workers * share[m] * weight[i] / sum(weight) for i in range(n)] for m in MODES}

    import pam_rust as pam
    od = pam.OD(od_measures, zones, zones, MODES)
    for mode in MODES:
        for measure, by_mode in full.items():
            od.set_matrix(measure, mode, flat(by_mode[mode]))
        od.set_by_destination("price", mode, doubles([0.0] * n))
        od.set_by_destination("attraction", mode, doubles(shops))
        od.set_by_destination("workers", mode, doubles(wanted[mode]))

    # schools of each level, as points; and files of zones and facilities for points within zones
    schools = {"kinds": [], "x": [], "y": [], "zones": []}
    for level, where in [("nursery", [0, 4, 8]), ("primary", [1, 4, 7]), ("secondary", [3, 5]), ("tertiary", [4])]:
        for i in where:
            schools["kinds"].append(level), schools["zones"].append(zones[i])
            schools["x"].append(corner[i][0] + rng.uniform(200, WIDTH - 200))
            schools["y"].append(corner[i][1] + rng.uniform(200, WIDTH - 200))
    square = lambda x, y: [[[x, y], [x + WIDTH, y], [x + WIDTH, y + WIDTH], [x, y + WIDTH], [x, y]]]
    feature = lambda kind, coordinates, **p: {"type": "Feature", "properties": p, "geometry": {"type": kind, "coordinates": coordinates}}
    areas = [feature("Polygon", square(*corner[i]), zone=zones[i]) for i in range(n)]
    points = [feature("Point", [corner[i][0] + rng.uniform(50, WIDTH - 50), corner[i][1] + rng.uniform(50, WIDTH - 50)], activity=a)
              for i in range(n) for a in ["home"] * 6 + ["work"] * 3 + ["shop"] * 2 + ["business", "visit", "other"]]
    paths = {}
    for name, features in [("zones", areas), ("facilities", points)]:
        paths[name] = os.path.join(folder, name + ".geojson")
        with open(paths[name], "w") as f:
            json.dump({"type": "FeatureCollection", "features": features}, f)

    return {"zones": zones, "od": od, "trips": trips, "people": people, "workers": workers,
            "jobs": [sum(wanted[m][i] for m in MODES) for i in range(n)],
            "wanted": doubles([wanted[m][i] for i in range(n) for m in MODES]),      # destinations by modes
            "schools": schools, "zones_file": paths["zones"], "facilities_file": paths["facilities"]}
