"""Tests of the Python module against the files in the crate's tests/data.

    python tests/test_pam_rust.py          (or: pytest tests)
"""
import os, tempfile
import pam_rust as pam

DATA = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "tests", "data")
PLANS = os.path.join(DATA, "plans_full.xml")
BOUNDARY = os.path.join(DATA, "boundary.geojson")

def test_summary_and_check():
    text = pam.summary(PLANS)
    assert "persons" in text and "Modes:" in text
    report = pam.check(PLANS)
    assert report["people"] == 4 and report["households"] == 3
    assert report["clean"] is False            # one test plan has an activity that ends before it starts
    assert "car" in report["modes"]

def test_sample_is_repeatable():
    with tempfile.TemporaryDirectory() as d:
        a = pam.sample(PLANS, os.path.join(d, "a.xml"), 5.0, seed=3)
        b = pam.sample(PLANS, os.path.join(d, "b.xml"), 5.0, seed=3)
        assert a["people"] == b["people"] == 20
        body = lambda p: [l for l in open(p) if not l.startswith("<!--Created")]
        assert body(os.path.join(d, "a.xml")) == body(os.path.join(d, "b.xml"))

def test_chain_convert_and_tables():
    with tempfile.TemporaryDirectory() as d:
        saved = os.path.join(d, "p.jsonl.gz")
        done = pam.chain(PLANS, saved, crop_to=BOUNDARY, buffer=9000.0, wipe_links=True)
        assert done["people"] > 0 and os.path.exists(saved)
        back = pam.convert(saved, os.path.join(d, "back.xml"))
        assert back["people"] == done["people"]
        assert 'link="' not in open(os.path.join(d, "back.xml")).read()
        pam.convert(PLANS, os.path.join(d, "tables.parquet"))
        assert sorted(os.listdir(os.path.join(d, "tables.parquet"))) == [
            "activities.parquet", "households.parquet", "legs.parquet", "people.parquet"]

def test_policy_and_run_text():
    with tempfile.TemporaryDirectory() as d:
        out = os.path.join(d, "o.xml")
        pam.apply_policy(PLANS, out, "remove_person_activities", 1.0, activities=["work"], seed=1)
        assert 'type="work"' not in open(out).read()
        done = pam.run_text(f'[input]\npath = "{PLANS}"\n[report]\nsummary = "s.txt"\n', d)
        assert done["people"] == 4 and "Modes:" in done["summary"]
        try:
            pam.run_text('[input]\npath = "x.xml"\nspeed = 1\n', d)
            raise AssertionError("an unknown setting should be refused")
        except ValueError:
            pass

def test_each_household_and_population():
    seen = []
    assert pam.each_household(PLANS, lambda h: seen.append(h)) == 3
    person = seen[0]["people"][0]
    assert person["plan"][0]["kind"] == "activity" and person["plan"][1]["kind"] == "leg"
    assert person["plan"][0]["start_s"] == 0
    population = pam.read(PLANS)
    assert len(population) == 3 and population.num_people == 4
    assert population.stats()["num_people"] == 4
    assert len(population.sample(4.0, seed=1)) == 12
    try:
        pam.each_household(PLANS, lambda h: 1 / 0)
        raise AssertionError("an exception in the callback should come through")
    except ZeroDivisionError:
        pass

def test_missing_file():
    try:
        pam.summary("no_such_file.xml")
        raise AssertionError("a missing file should raise")
    except OSError:
        pass

def test_plots_and_formula():
    with tempfile.TemporaryDirectory() as d:
        out = os.path.join(d, "report.html")
        pam.plots(PLANS, out, title="Test")
        page = open(out).read()
        assert '"people":4' in page and "<svg" not in page.split("<script")[0]
    assert pam.formula("np.log(zones['jobs'])") == "ln(zones.jobs)"
    try:
        pam.formula("os.system('x')")
        raise AssertionError("Python with no formula should raise")
    except ValueError:
        pass

def doubles(values):
    from array import array
    return array("d", values).tobytes()

def from_doubles(data):
    from array import array
    return list(array("d", data))

def test_travel_data_is_held_as_given():
    od = pam.OD(["time", "total"], ["a", "b"], ["a", "b", "c"], ["car", "bus"])
    assert od.stored_values == 0 and od.dense_values == 24
    od.set_matrix("time", "car", doubles([1, 2, 3, 4, 5, 6]))
    od.set_matrix("time", "bus", doubles([0] * 6))                # all zeros, and still held in full
    od.set_by_destination("total", "car", doubles([7, 8, 9]))
    assert [od.form("time", "car"), od.form("time", "bus"), od.form("total", "car"), od.form("total", "bus")] == [
        "full", "full", "by destination", "not held"]
    assert od.stored_values == 6 + 6 + 3
    assert od.get("total", "b", "c", "car") == 9.0
    assert from_doubles(od.row("time", "b", "car")) == [4, 5, 6]
    assert from_doubles(od.matrix("total", "car")) == [7, 8, 9, 7, 8, 9]
    od.set_destination("total", "a", "car", 0.5)
    assert from_doubles(od.by_destination("total", "car")) == [0.5, 8, 9]
    copy = od.copy()
    copy.set("time", "a", "a", "car", 100.0)
    assert od.get("time", "a", "a", "car") == 1.0 and copy.get("time", "a", "a", "car") == 100.0
    od.require(["time"])
    for missing in (lambda: od.get("total", "a", "a", "bus"), lambda: od.require(["total"]),
                    lambda: od.set("total", "a", "a", "car", 1.0)):
        try:
            missing()
            raise AssertionError("should raise")
        except ValueError as e:
            assert "total" in str(e)

def test_hierarchical_and_coded_travel_data():
    import math
    n = 120
    names = [f"z{i}" for i in range(n)]
    where = [((i % 12) * 2.0, (i // 12) * 3.0) for i in range(n)]
    distance = [math.dist(a, b) for a in where for b in where]
    time = [4 + 1.2 * d for d in distance]
    near = [1.0 if d <= 6 else 0.0 for d in distance]
    points = doubles([c for p in where for c in p])
    od = pam.OD(["time", "near"], names, names, ["car", "bus"])
    od.set_matrix("time", "car", doubles(time))
    od.set_hierarchical("time", "bus", doubles(time), 1e-4, points, leaf=16)
    od.set_coded("near", "car", doubles(near))
    assert [od.form("time", "bus"), od.form("near", "car")] == ["hierarchical", "coded"]
    summary = od.hierarchical_summary("time", "bus")
    assert summary["tolerance"] == 1e-4 and summary["blocks"] > 1 and summary["bytes"] < n * n * 8
    assert od.stored_bytes < n * n * 8 * 2
    held = from_doubles(od.matrix("time", "bus"))
    assert max(abs(a - b) for a, b in zip(held, time)) <= 1e-4
    assert from_doubles(od.matrix("near", "car")) == near
    assert from_doubles(od.row("time", "z7", "bus")) == held[7 * n:8 * n]
    assert from_doubles(od.column("time", "z7", "bus")) == held[7::n]
    assert od.get("near", "z0", "z1", "car") == 1.0
    od.set("time", "z1", "z2", "bus", 50.0)
    od.set_destination("near", "z3", "car", 2.0)
    assert od.get("time", "z1", "z2", "bus") == 50.0 and od.get("near", "z9", "z3", "car") == 2.0
    for refused in (lambda: od.set_hierarchical("time", "bus", doubles(time), -1.0, points),
                    lambda: od.set_hierarchical("time", "bus", doubles(time), 0.1, points[8:]),
                    lambda: od.by_destination("time", "bus")):
        try:
            refused()
            raise AssertionError("should raise")
        except ValueError:
            pass

    # the choice model gives the same answers on the hierarchical form as on the matrix in full
    trips = {"pid": [], "hid": [], "seq": [], "hzone": [], "ozone": [], "dzone": [], "purp": [], "mode": [],
             "tst": [], "tet": [], "freq": []}
    for person in range(30):
        home, work = names[(person * 7) % n], names[(person * 11 + 5) % n]
        for seq, (o, d, purpose, start) in enumerate(((home, work, "work", 480), (work, home, "home", 1020))):
            for key, value in (("pid", person), ("hid", person), ("seq", seq), ("hzone", home), ("ozone", o),
                               ("dzone", d), ("purp", purpose), ("mode", "car"), ("tst", start), ("tet", start + 30),
                               ("freq", 1)):
                trips[key].append(value)
    utility = "-0.05 * od.time(from: person.home.area)"

    def run(tolerance):
        population = pam.Population.from_tables(trips)
        travel = pam.OD(["time"], names, names, ["car", "bus"])
        for mode, factor in (("car", 1.0), ("bus", 1.4)):
            values = doubles([factor * t for t in time])
            if tolerance is None:
                travel.set_matrix("time", mode, values)
            else:
                travel.set_hierarchical("time", mode, values, tolerance, points, leaf=16)
        model = pam.ChoiceMNL(population, travel)
        model.configure(utility, 'activity.type == "work"')
        model.set_seed(3)
        model.apply(population)
        count, utilities = model.utilities(population)
        return model.selections(population), from_doubles(utilities), from_doubles(model.expected_totals(population))

    full = run(None)
    exact = run(0.0)
    assert exact[0] == full[0] and exact[1] == full[1]
    for tolerance in (1e-6, 1e-2):
        held = run(tolerance)
        assert max(abs(a - b) for a, b in zip(held[1], full[1])) <= 0.05 * 1.4 * tolerance + 1e-12
        assert max(abs(a - b) for a, b in zip(held[2], full[2])) <= 30 * tolerance
    assert run(1e-6)[0] == full[0]

def diary():
    return {"pid": [1, 1, 2, 2], "hid": [1, 1, 2, 2], "seq": [0, 1, 0, 1],
            "hzone": ["a", "a", "b", "b"], "ozone": ["a", "b", "b", "a"], "dzone": ["b", "a", "a", "b"],
            "purp": ["work", "home", "work", "home"], "mode": ["car", "car", "bus", "bus"],
            "tst": [480, 1020, 500, 1000], "tet": [510, 1050, 540, 1040], "freq": [1, 1, 1, 1]}

def column(population, table, name, start=0, stop=None):
    """A column as a list: numbers, or texts with None for missing."""
    from array import array
    kind, data, categories = population.columns(table, [name], start, stop)[name]
    if kind == "codes":
        return [None if code < 0 else categories[code] for code in array("i", data)]
    values = list(array("d" if kind == "float64" else "q", data))
    return [None if v != v else v for v in values]

def codes(texts):
    """A text column to write: (bytes of codes, categories), None as -1."""
    from array import array
    categories = sorted({t for t in texts if t is not None})
    return array("i", [-1 if t is None else categories.index(t) for t in texts]).tobytes(), categories

def test_population_as_tables_of_columns():
    population = pam.Population.from_tables(diary(), people={"pid": [1, 2], "hid": [1, 2], "age": [30, None],
                                                              "region": ["North West", "London"]})
    assert population.sizes() == (2, 6, 4)
    assert column(population, "people", "pid") == ["1", "2"]
    assert column(population, "people", "home_zone") == ["a", "b"]
    assert column(population, "people", "attribute:age") == [30.0, None]          # numbers, missing kept
    assert column(population, "people", "attribute:region") == ["North West", "London"]
    assert column(population, "people", "first_activity") == [0, 3] and column(population, "people", "legs") == [2, 2]
    assert column(population, "activities", "type") == ["home", "work", "home"] * 2
    assert column(population, "activities", "person") == [0, 0, 0, 1, 1, 1]
    assert column(population, "activities", "zone", 3, 5) == ["b", "a"]            # a range of rows
    assert column(population, "legs", "mode") == ["car", "car", "bus", "bus"]
    assert column(population, "legs", "start", 0, 1) == [480 * 60.0]

    # a rule written outside: bus is public transport, and person 2 works in zone b at a point
    modes = column(population, "legs", "mode")
    assert population.set_columns("legs", {"mode": codes(["pt" if m == "bus" else m for m in modes])}) == 4
    assert column(population, "legs", "mode") == ["car", "car", "pt", "pt"]
    rows = __import__("array").array("q", [4]).tobytes()
    assert population.set_columns("activities", {"zone": codes(["b"]), "x": doubles([10.5]), "y": doubles([20.5])}, rows) == 1
    assert column(population, "activities", "zone") == ["a", "b", "a", "b", "b", "b"]
    assert column(population, "activities", "x") == [None, None, None, None, 10.5, None]
    population.set_columns("activities", {"x": doubles([float("nan")])}, rows)       # either missing: no point
    assert column(population, "activities", "y") == [None] * 6
    population.set_columns("people", {"home_zone": codes(["b", None]), "attribute:band": codes(["x", "y"])})
    assert column(population, "people", "home_zone")[0] == "b" and column(population, "people", "attribute:band") == ["x", "y"]
    for bad in (lambda: population.columns("trips", ["mode"]), lambda: population.columns("legs", ["colour"]),
                lambda: population.set_columns("legs", {"start": doubles([0.0] * 4)}),
                lambda: population.set_columns("legs", {"mode": doubles([0.0] * 4)})):
        try:
            bad()
            raise AssertionError("should raise")
        except ValueError:
            pass

def test_population_from_tables_in_parts():
    people = {"pid": [1, 2], "hid": [1, 2], "age": [30, None], "region": ["North West", "London"]}
    whole = pam.Population.from_tables(diary(), people=people)

    def rows(table, hid):
        keep = [i for i, h in enumerate(table["hid"]) if h == hid]
        return {name: [values[i] for i in keep] for name, values in table.items()}

    built = pam.Population.from_tables(rows(diary(), 1), people=rows(people, 1))
    assert built.add_tables(rows(diary(), 2), people=rows(people, 2)) == 1
    assert built.sizes() == whole.sizes() == (2, 6, 4)
    for table, names in (("people", ["pid", "hid", "home_zone", "attribute:age", "attribute:region", "first_leg"]),
                         ("activities", ["person", "type", "zone", "start", "end"]),
                         ("legs", ["person", "mode", "purpose", "from_zone", "to_zone", "start", "end"])):
        for name in names:
            assert column(built, table, name) == column(whole, table, name), (table, name)
    held = built.held()                                        # an account of the bytes held
    assert held["total"] == sum(held[k] for k in ("households", "people", "attributes", "plans", "text")) > 0
    assert held["plans"] >= 10 * held["activity_or_leg"] and held["text"] == whole.held()["text"]
    try:
        built.add_tables(rows(diary(), 2))                     # a household that is already there
        raise AssertionError("a household was added twice")
    except ValueError:
        pass
    assert built.sizes() == whole.sizes()


def test_choice_model_on_a_population_from_tables():
    population = pam.Population.from_tables(diary(), people={"pid": [1, 2], "hid": [1, 2], "age": [30, 40]})
    assert population.num_people == 2

    utility = "-0.1 * od.time(from: person.home.area) + od.price(from: person.home.area)"
    assert pam.measures(utility) == ["time", "price"]
    od = pam.OD(["time", "price", "unused"], ["a", "b"], ["a", "b"], ["car", "bus"])
    for mode, minutes in (("car", [5, 20, 20, 5]), ("bus", [9, 30, 30, 9])):
        od.set_matrix("time", mode, doubles(minutes))
    od.set_by_destination("price", "car", doubles([0, 0]))

    model = pam.ChoiceMNL(population, od)
    model.configure(utility, 'activity.type == "work"')
    assert model.measures() == ["time", "price"]
    try:                                                      # price by bus was not given
        model.apply(population)
        raise AssertionError("a measure that is not held should be named")
    except ValueError as e:
        assert "'price' by 'bus'" in str(e) and "unused" not in str(e)

    od.set_by_destination("price", "bus", doubles([0, 0]))    # `unused` is never given and never needed
    model.set_od(od)
    model.set_seed(1)
    model.set_batching(1, 2)
    model.apply(population)
    destinations, modes = model.selections(population)
    assert len(destinations) == 2 * 4 and len(modes) == 2 * 4
    totals = from_doubles(model.expected_totals(population))
    assert len(totals) == 4 and abs(sum(totals) - 2.0) < 1e-9
    count, utilities = model.utilities(population)
    assert count == 2 and all(abs(a - b) < 1e-12 for a, b in zip(from_doubles(utilities)[:4], [-0.5, -0.9, -2.0, -3.0]))

    od.set_by_destination("price", "car", doubles([0, 50]))   # a price at b: everyone by car goes there
    od.set_by_destination("price", "bus", doubles([-50, -50]))
    model.set_od(od)
    model.apply(population)
    types, zones, modes = (column(population, "activities", "type"), column(population, "activities", "zone"),
                           column(population, "legs", "mode"))
    assert [z for t, z in zip(types, zones) if t == "work"] == ["b", "b"]
    assert modes[0] == "car" and modes[2] == "car"

def test_the_example_model_runs_and_repeats():
    import importlib.util
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "examples", "activity_model", "run.py")
    spec = importlib.util.spec_from_file_location("activity_model_run", path)
    example = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(example)
    with tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b:
        first, again = example.run(a), example.run(b)
        assert os.path.exists(os.path.join(a, "plans.xml"))
        on_four = example.run(b, workers=4)
    assert first == again                                      # the same seed, the same run
    for key in ("zones", "modes", "stops", "at_school"):       # and the same choices on four threads as on one
        assert first[key] == on_four[key], key
    assert first["workers"] > 0 and first["at_school"] > 0
    assert all(zone is not None for zone in first["zones"])
    assert first["worst_gap_after"] < first["worst_gap_before"]    # balancing brought workers towards jobs
    stops = first["stops"]
    assert stops["located"] > 0 and sum(stops["by_rule"]) == stops["located"]
    assert sum(stops["by_weight"]) + stops["equally_likely"] == stops["located"]
    assert len({z for t, z in zip(first["types"], first["zones"]) if t == "work"}) > 1

def test_stops_located_by_the_rules_of_a_model():
    # person 1: home, a shop, home. person 2: home, work, a shop on the way home.
    table = {"pid": [1, 1, 2, 2, 2], "hid": [1, 1, 2, 2, 2], "seq": [0, 1, 0, 1, 2],
             "hzone": ["a"] * 5, "ozone": ["a", "b", "a", "b", "a"], "dzone": ["b", "a", "b", "a", "a"],
             "purp": ["shop", "home", "work", "shop", "home"], "mode": ["car", "car", "car", "bus", "bus"],
             "tst": [480, 600, 480, 1020, 1100], "tet": [500, 620, 510, 1040, 1110], "freq": [1] * 5}
    zones = ["a", "b", "c"]
    od = pam.OD(["pull"], zones, zones, ["car", "bus"])
    od.set_matrix("pull", "car", doubles([0, 0, 1,  0, 0, 0,  0, 0, 0]))   # by car from a: only c
    od.set_matrix("pull", "bus", doubles([0, 0, 0,  1, 0, 0,  0, 0, 0]))   # by bus to a: only from b
    for columns in (True, False):
        for by_person in (False, True):
            population = pam.Population.from_tables(table, people={"pid": [1, 2], "hid": [1, 2]}, columns=columns)
            model = pam.StopChoice(od)
            model.rule('previous.type == "work"', ["0 * od.pull(to: anchor.location.area, by: last_mode)",
                                                   "od.pull(to: anchor.location.area, by: last_mode)"])
            model.rule("true", ["od.pull(from: previous.location.area, by: mode)"])
            assert model.measures() == ["pull"]
            report = model.apply(population, seed=1, by_person=by_person)
            assert report == {"located": 2, "by_rule": [1, 1], "by_weight": [1, 1], "equally_likely": 0}
            types, at = column(population, "activities", "type"), column(population, "activities", "zone")
            assert [z for t, z in zip(types, at) if t == "shop"] == ["c", "b"]
            assert [z for t, z in zip(types, at) if t != "shop"] == ["a", "a", "a", "b", "a"]   # anchors stay
            assert column(population, "legs", "to_zone")[0] == "c" and column(population, "legs", "from_zone")[1] == "c"
    # no weight above zero anywhere: every zone equally likely, and said so; no rule for a stop: an error
    population = pam.Population.from_tables(table, people={"pid": [1, 2], "hid": [1, 2]})
    model = pam.StopChoice(od)
    model.rule("true", ["0 * od.pull(from: previous.location.area, by: mode)"])
    assert model.apply(population, seed=1)["equally_likely"] == 2
    model = pam.StopChoice(od)                      # where the chain starts, and which stop of it this is
    model.rule('stop_number == 1 and start.type == "work"', ["od.pull(to: anchor.location.area, by: last_mode)"])
    model.rule("stop_number == 1 and start.type == anchor.type", ["od.pull(from: start.location.area, by: mode)"])
    assert model.apply(population, seed=1)["by_rule"] == [1, 1]
    model = pam.StopChoice(od)
    model.rule('mode == "tram"', ["od.pull(from: previous.location.area, by: mode)"])
    try:
        model.apply(population, seed=1)
        raise AssertionError("a stop that no rule is for should be an error")
    except ValueError as e:
        assert "no rule" in str(e)

def test_activities_put_at_the_nearest_place_of_a_kind():
    people = {"pid": [1, 2], "hid": [1, 2], "age": [30, 40]}
    places = pam.Places(["young", "old", "old", "young"], [0.0, 1.0, 9.0, 8.0], [0.0, 0.0, 0.0, 0.0],
                        zones=["a", "a", "b", "b"])
    assert len(places) == 4 and places.kinds == ["young", "old"]
    assert places.nearest("old", 7.0, 0.0) == 2 and places.nearest("shop", 0.0, 0.0) is None
    scope, kind = 'activity.type == "work"', 'if(person.age < 35, "young", "old")'
    for columns in (True, False):
        population = pam.Population.from_tables(diary(), people=people, columns=columns)
        try:                                                  # nobody has a home point yet
            places.assign(population, scope, kind)
            raise AssertionError("a person with no home point should be named")
        except ValueError as e:
            assert "home point" in str(e)
        population.set_columns("people", {"home_x": doubles([7.0, 2.0]), "home_y": doubles([0.0, 0.0])})
        assert places.assign(population, scope, kind) == 2
        types = column(population, "activities", "type")
        at = [(z, x, y) for t, z, x, y in zip(types, column(population, "activities", "zone"),
                                              column(population, "activities", "x"), column(population, "activities", "y"))
              if t == "work"]
        assert at == [("b", 8.0, 0.0), ("a", 1.0, 0.0)]       # person 1 is young and at 7; person 2 old and at 2
        assert column(population, "legs", "to_x")[0] == 8.0   # the legs follow
        try:
            places.assign(population, scope, '"depot"')
            raise AssertionError("a kind with no place should be an error")
        except ValueError as e:
            assert "depot" in str(e)

def test_a_choice_model_balanced_to_totals():
    pids = list(range(1, 41))
    rows = [(p, s) for p in pids for s in (0, 1)]
    table = {"pid": [p for p, _ in rows], "hid": [p for p, _ in rows], "seq": [s for _, s in rows],
             "hzone": ["a"] * len(rows), "ozone": ["a" if s == 0 else "b" for _, s in rows],
             "dzone": ["b" if s == 0 else "a" for _, s in rows],
             "purp": ["work" if s == 0 else "home" for _, s in rows], "mode": ["car"] * len(rows),
             "tst": [480 if s == 0 else 1020 for _, s in rows], "tet": [510 if s == 0 else 1050 for _, s in rows],
             "freq": [1] * len(rows)}
    population = pam.Population.from_tables(table, people={"pid": pids, "hid": pids})
    wanted = [10, 2, 8, 4, 6, 3, 5, 2]                         # 40 jobs: 4 destinations by 2 modes

    def model(form):
        od = pam.OD(["time", "price"], ["a", "b"], ["a", "b", "c", "d"], ["car", "bus"])
        for mode in ("car", "bus"):
            od.set_matrix("time", mode, doubles([1, 2, 3, 4, 4, 3, 2, 1]))
            if form == "by destination":
                od.set_by_destination("price", mode, doubles([0, 0, 0, 0]))
            else:
                od.set_matrix("price", mode, doubles([0] * 8))
        m = pam.ChoiceMNL(population, od)
        m.configure("-0.1 * od.time(from: person.home.area) + od.price(from: person.home.area)", 'activity.type == "work"')
        m.set_seed(3)
        m.set_batching(8, 2)
        return m

    for form in ("by destination", "full"):
        m = model(form)
        before = from_doubles(m.expected_totals(population))
        assert abs(sum(before) - 40) < 1e-9 and max(abs(a - b) for a, b in zip(before, wanted)) > 1
        passes = m.balance(population, "price", doubles(wanted))
        assert len(passes) == 1 and from_doubles(passes[0][0]) == before and passes[0][1] > 0
        after = from_doubles(m.expected_totals(population))      # everyone lives in one zone: one pass is exact
        assert max(abs(a - b) for a, b in zip(after, wanted)) < 1e-9
        assert m.od().form("price", "car") == form
        m.apply(population)                                       # the choices are made with the new prices

    # a sample of one in two stands for 80 jobs; a fixed price stays at zero; an offset limits the move
    m = model("by destination")
    passes = m.balance(population, "price", doubles([2 * w for w in wanted]), passes=3, weight=2.0, offset=1.0,
                       fixed=("a", "car"))
    assert len(passes) == 3 and passes[0][1] > passes[2][1]
    assert m.od().get("price", "a", "a", "car") == 0.0 and m.od().get("price", "b", "c", "bus") != 0.0
    assert abs(sum(from_doubles(passes[1][0])) - 80) < 1e-9
    for refused in (lambda: m.balance(population, "price", doubles(wanted[1:])),
                    lambda: m.balance(population, "price", doubles(wanted), weight=0.0),
                    lambda: m.balance(population, "price", doubles([0] + wanted[1:])),
                    lambda: m.balance(population, "fare", doubles(wanted)),
                    lambda: m.balance(population, "price", doubles(wanted), fixed=("z", "car"))):
        try:
            refused()
            raise AssertionError("should have been refused")
        except (ValueError, KeyError, IndexError):
            pass

def test_travel_data_saved_and_loaded():
    import math
    n = 60
    names = [f"z{i}" for i in range(n)]
    where = [((i % 10) * 2.0, (i // 10) * 3.0) for i in range(n)]
    distance = [math.dist(a, b) for a in where for b in where]
    time = [4 + 1.2 * d for d in distance]
    od = pam.OD(["time", "near", "total", "unused"], names, names, ["car", "bus"])
    od.set_matrix("time", "car", doubles(time))
    od.set_hierarchical("time", "bus", doubles(time), 1e-4, doubles([c for p in where for c in p]), leaf=16)
    od.set_coded("near", "car", doubles([1.0 if d <= 6 else 0.0 for d in distance]))
    od.set_by_destination("total", "car", doubles(range(n)))
    od.set("time", "z1", "z2", "bus", 50.0)
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, "travel.pamod")
        od.save(path, built_from="skims of 2026")
        assert pam.OD.built_from(path) == "skims of 2026"
        loaded = pam.OD.load(path)
        assert os.path.getsize(path) < od.stored_bytes * 1.1 + 100_000
        try:
            pam.OD.load(os.path.join(d, "missing.pamod"))
            raise AssertionError("a file that is not there should be an error")
        except (OSError, ValueError):
            pass
    assert (loaded.measures, loaded.origins, loaded.destinations, loaded.modes) == (
        od.measures, od.origins, od.destinations, od.modes)
    assert loaded.stored_bytes == od.stored_bytes
    for measure, mode in (("time", "car"), ("time", "bus"), ("near", "car"), ("total", "car")):
        assert loaded.form(measure, mode) == od.form(measure, mode)
        assert loaded.matrix(measure, mode) == od.matrix(measure, mode)
    assert loaded.form("unused", "car") == od.form("unused", "car") and loaded.get("time", "z1", "z2", "bus") == 50.0

def test_draws_by_person_do_not_depend_on_who_else_is_modelled():
    from array import array
    people = 40
    def table(pids):
        rows = [(p, s) for p in pids for s in (0, 1)]
        return {"pid": [p for p, _ in rows], "hid": [p for p, _ in rows], "seq": [s for _, s in rows],
                "hzone": ["a"] * len(rows), "ozone": ["a" if s == 0 else "b" for _, s in rows],
                "dzone": ["b" if s == 0 else "a" for _, s in rows],
                "purp": ["work" if s == 0 else "home" for _, s in rows], "mode": ["car"] * len(rows),
                "tst": [480 if s == 0 else 1020 for _, s in rows], "tet": [510 if s == 0 else 1050 for _, s in rows],
                "freq": [1] * len(rows)}
    def choices(pids, by_person, batching=None):
        population = pam.Population.from_tables(table(pids), people={"pid": pids, "hid": pids})
        od = pam.OD(["time"], ["a", "b"], ["a", "b", "c", "d"], ["car", "bus"])
        for mode in ("car", "bus"):
            od.set_matrix("time", mode, doubles([1, 2, 3, 4, 4, 3, 2, 1]))
        model = pam.ChoiceMNL(population, od)
        model.configure("-0.1 * od.time(from: person.home.area)", 'activity.type == "work"')
        model.set_seed(5)
        model.set_draws_by_person(by_person)
        if batching:
            model.set_batching(*batching)
        destinations, modes = model.selections(population)
        held = [int(pid) for pid in column(population, "people", "pid")]   # the order the population holds them in
        assert sorted(held) == sorted(pids)
        return dict(zip(held, zip(array("I", destinations), array("I", modes))))

    everyone = list(range(1, people + 1))
    whole = choices(everyone, True)
    assert len(set(whole.values())) > 2                        # the draws are not all alike
    assert whole == choices(everyone, True)                    # a seed repeats
    assert whole == choices(everyone, True, batching=(7, 2))   # however it is batched
    assert whole == choices(everyone[::-1], True)              # in another order
    part = choices(everyone[10:25], True)                      # and in parts
    assert part == {pid: whole[pid] for pid in everyone[10:25]}
    in_order = choices(everyone, False)
    assert in_order == choices(everyone, False) and in_order != whole
    assert choices(everyone[10:25], False) != {pid: in_order[pid] for pid in everyone[10:25]}

def test_population_held_as_columns():
    from array import array
    people = {"pid": [1, 2], "hid": [1, 2], "age": [30, None], "region": ["North West", "London"]}
    objects = pam.Population.from_tables(diary(), people=people)
    columns = pam.Population.from_tables(diary(), people=people, columns=True)
    assert (objects.form, columns.form) == ("objects", "columns")
    assert len(columns) == len(objects) == 2 and columns.num_people == 2
    assert columns.sizes() == objects.sizes() == (2, 6, 4) and columns.stats() == objects.stats()
    held = columns.held()
    assert held["form"] == "columns" and held["kept_as_objects"] == 0 and objects.held()["kept_as_objects"] == 2
    assert held["total"] == sum(held[k] for k in ("households", "people", "attributes", "plans", "text")) > 0

    def same(a, b):
        """Two populations are the same in every column, in their summary and in their households."""
        for table, names in (("people", ["household", "pid", "hid", "home_zone", "home_x", "attribute:age",
                                         "attribute:region", "attribute:score", "first_activity", "legs"]),
                             ("activities", ["person", "position", "type", "zone", "x", "y", "start", "end"]),
                             ("legs", ["person", "mode", "purpose", "from_zone", "to_zone", "to_x", "start", "end"])):
            for name in names:
                assert column(a, table, name) == column(b, table, name), (table, name)
                assert column(a, table, name, 1, 3) == column(b, table, name, 1, 3), (table, name)
        assert a.summary() == b.summary() and a.households() == b.households() and a.sizes() == b.sizes()

    same(objects, columns)
    for population in (objects, columns):                      # changed in the same way, they stay the same
        zones = (array("i", [1, 0, 1, 0, 0, -1]).tobytes(), ["a", "b"])
        points = {"x": doubles([1, 2, 3, 4, 5, 6]), "y": doubles([0] * 6)}
        assert population.set_columns("activities", {"zone": zones, **points}) == 6
        assert population.set_columns("activities", {"y": doubles([9, 8])}, start=4) == 2
        assert population.set_columns("people", {"attribute:score": doubles([0.5, 1.5])}) == 2
        chosen = array("q", [3, 0]).tobytes()
        assert population.set_columns("legs", {"mode": (array("i", [0, 1]).tobytes(), ["walk", "boat"])}, rows=chosen) == 2
    same(objects, columns)
    assert column(columns, "legs", "mode") == ["boat", "car", "bus", "walk"]
    assert column(columns, "activities", "y") == [0.0, 0.0, 0.0, 0.0, 9.0, 8.0]

    od = pam.OD(["time"], ["a", "b"], ["a", "b"], ["car", "bus"])
    for mode, minutes in (("car", [5, 20, 20, 5]), ("bus", [9, 30, 30, 9])):
        od.set_matrix("time", mode, doubles(minutes))
    chosen = []
    for population in (objects, columns):                      # a choice model chooses the same for both
        model = pam.ChoiceMNL(population, od)
        model.configure("-0.1 * od.time(from: person.home.area)", 'activity.type == "work"')
        model.set_seed(3)
        model.set_batching(1, 2)
        chosen.append((model.selections(population), model.expected_totals(population)))
        model.apply(population)
    assert chosen[0] == chosen[1]
    same(objects, columns)
    assert columns.held()["kept_as_objects"] == 0              # nothing done needed a household kept as an object

    with tempfile.TemporaryDirectory() as folder:              # and they write the same files
        for name, population in (("objects", objects), ("columns", columns)):
            population.write_tables(os.path.join(folder, name), geojson=False)
            population.write(os.path.join(folder, name + ".xml"))
        names = sorted(os.listdir(os.path.join(folder, "objects")))
        assert names == sorted(os.listdir(os.path.join(folder, "columns"))) and len(names) == 4
        for name in names:
            with open(os.path.join(folder, "objects", name), "rb") as a:
                with open(os.path.join(folder, "columns", name), "rb") as b:
                    assert a.read() == b.read(), name
        plans = []                                             # the plans but for the line that says when they were written
        for name in ("objects.xml", "columns.xml"):
            with open(os.path.join(folder, name), encoding="utf-8") as f:
                plans.append([line for line in f if "Created " not in line])
        assert plans[0] == plans[1] and len(plans[0]) > 20

    def rows(table, hid):
        keep = [i for i, h in enumerate(table["hid"]) if h == hid]
        return {name: [values[i] for i in keep] for name, values in table.items()}

    built = pam.Population.from_tables(rows(diary(), 1), people=rows(people, 1), columns=True)
    assert built.add_tables(rows(diary(), 2), people=rows(people, 2)) == 1 and built.form == "columns"
    whole = pam.Population.from_tables(diary(), people=people)
    for table, name in (("people", "attribute:region"), ("activities", "zone"), ("legs", "mode")):
        assert column(built, table, name) == column(whole, table, name)
    try:
        built.add_tables(rows(diary(), 2))                     # a household that is already there
        raise AssertionError("a household was added twice")
    except ValueError:
        pass

    columns.hold_as("objects")                                 # from one way of holding to the other, and back
    assert columns.form == "objects"
    same(objects, columns)
    objects.hold_as("columns")
    columns.hold_as("columns")
    assert objects.form == columns.form == "columns" and objects.held()["kept_as_objects"] == 0
    same(objects, columns)
    assert objects.sample(1.0, seed=1).form == "objects"       # what works on objects is given objects
    try:
        columns.hold_as("rows")
        raise AssertionError("an unknown way of holding was accepted")
    except ValueError:
        pass


if __name__ == "__main__":
    for name, test in sorted(globals().items()):
        if name.startswith("test_"):
            test()
            print("ok", name)
