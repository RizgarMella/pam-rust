"""Runs the model in model.toml on the town from town.py:

    python run.py [output folder]

The model is the file; this is only the order of the steps. Each step is one part of
pam_rust (see docs/MODELLING.md), given formulas from the file and data from the town."""
import os, sys, tempfile, tomllib
from array import array

import pam_rust as pam

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import town  # noqa: E402


def texts(population, table, name):
    """A text column as a list."""
    _, data, categories = population.columns(table, [name])[name]
    return [None if code < 0 else categories[code] for code in array("i", data)]


def coded(values):
    """A text column to write: codes into a list of what there is."""
    categories = sorted(set(values))
    at = {c: i for i, c in enumerate(categories)}
    return array("i", [at[v] for v in values]).tobytes(), categories


def filled(text, pieces):
    """`text` with each {name} replaced by its piece, pieces within pieces first."""
    for _ in range(4):
        for name, piece in pieces.items():
            text = text.replace("{" + name + "}", piece)
    return " ".join(text.split())


def run(folder, model_file=os.path.join(HERE, "model.toml"), households=120, workers=1):
    with open(model_file, "rb") as f:
        model = tomllib.load(f)
    seed = model["seed"]
    data = town.build(folder, households=households)
    zones, od = data["zones"], data["od"]
    assert od.modes == model["modes"], "lists in the formulas are in the order of the modes"
    population = pam.Population.from_tables(data["trips"], people=data["people"], columns=True)
    report = {"people": len(data["people"]["pid"]), "workers": data["workers"]}

    # 1. work: balance the prices so that expected workers come to the jobs, then choose
    work = pam.ChoiceMNL(population, od, zone_names=zones, zones={"jobs": data["jobs"]})
    work.configure(" ".join(model["work"]["utility"].split()), model["work"]["scope"])
    work.set_seed(seed)
    work.set_draws_by_person()
    work.set_batching(4, workers=workers)
    passes = work.balance(population, model["work"]["price"], data["wanted"], passes=model["work"]["passes"],
                          offset=model["work"]["offset"], fixed=(zones[0], od.modes[0]))
    work.apply(population)
    wanted, expected = array("d", data["wanted"]), array("d", work.expected_totals(population))
    report["price_moves"] = [largest for _, largest in passes]
    report["worst_gap_before"] = max(abs(a - b) for a, b in zip(wanted, array("d", passes[0][0])))
    report["worst_gap_after"] = max(abs(a - b) for a, b in zip(wanted, expected))
    od = work.od()                                    # the travel data, with the prices found

    # 2. a home point for each household, which the nearest school is measured from
    sampler = pam.FacilitySampler(data["facilities_file"], data["zones_file"], zone_id_field="zone", seed=seed)
    hid, home_zone = texts(population, "people", "hid"), texts(population, "people", "home_zone")
    homes = sorted(set(zip(hid, home_zone)))
    x, y = sampler.sample_many(coded([zone for _, zone in homes]), coded(["home"] * len(homes)))
    point = {h: p for (h, _), p in zip(homes, zip(array("d", x), array("d", y)))}
    doubles = lambda values: array("d", values).tobytes()
    population.set_columns("people", {"home_x": doubles([point[h][0] for h in hid]),
                                      "home_y": doubles([point[h][1] for h in hid])})
    _, person_of, _ = population.columns("activities", ["person"])["person"]
    person_of, kinds = array("q", person_of), texts(population, "activities", "type")
    at_home = [i for i, kind in enumerate(kinds) if kind == "home"]
    population.set_columns("activities", {"x": doubles([point[hid[person_of[i]]][0] for i in at_home]),
                                          "y": doubles([point[hid[person_of[i]]][1] for i in at_home])},
                           rows=array("q", at_home).tobytes())

    # 3. education: the nearest school of the level the formula gives
    schools = pam.Places(data["schools"]["kinds"], data["schools"]["x"], data["schools"]["y"], zones=data["schools"]["zones"])
    report["at_school"] = schools.assign(population, model["education"]["scope"], model["education"]["level"])

    # 4. stops between the fixed places: for each rule, attraction x impedance, then
    #    impedance alone, then attraction alone, and failing all three any zone
    stops = pam.StopChoice(od)
    stops.set_anchors(model["anchors"])
    pieces = model["stops"]["pieces"]
    for rule in model["stops"]["rule"]:
        impedance, attraction = filled(rule["impedance"], pieces), filled(rule["attraction"], pieces)
        stops.rule(filled(rule["when"], pieces), [f"({attraction}) * ({impedance})", impedance, attraction])
    report["stops"] = stops.apply(population, seed=seed, by_person=True, workers=workers)

    # 5. a point for everything that has none yet, and the results
    population.sample_locations(sampler, location_override=False)
    population.write(os.path.join(folder, "plans.xml"))
    population.write_tables(os.path.join(folder, "tables"), geojson=False)
    report["zones"] = texts(population, "activities", "zone")
    report["types"] = kinds
    report["modes"] = texts(population, "legs", "mode")
    return report


if __name__ == "__main__":
    out = sys.argv[1] if len(sys.argv) > 1 else tempfile.mkdtemp(prefix="activity_model_")
    os.makedirs(out, exist_ok=True)
    result = run(out)
    for key in ["people", "workers", "price_moves", "worst_gap_before", "worst_gap_after", "at_school", "stops"]:
        print(f"{key}: {result[key]}")
    print("written to", out)
