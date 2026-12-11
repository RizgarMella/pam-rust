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

if __name__ == "__main__":
    for name, test in sorted(globals().items()):
        if name.startswith("test_"):
            test()
            print("ok", name)
