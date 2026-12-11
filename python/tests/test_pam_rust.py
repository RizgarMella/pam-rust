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

def test_choice_model_on_a_population_from_tables():
    population = pam.Population.from_tables(diary(), people={"pid": [1, 2], "hid": [1, 2], "age": [30, 40]})
    assert population.num_people == 2
    people = population.people(["age"])
    assert people["home_area"] == ["a", "b"] and people["age"] == [30, 40]
    assert population.activity_counts("work") == [1, 1]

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
    plans = population.plans()
    work = [i for i, name in enumerate(plans["name"]) if name == "work"]
    assert [plans["area"][i] for i in work] == ["b", "b"]
    assert [plans["name"][i - 1] for i in work] == ["car", "car"]
    population.update_leg_locations()
    plans = population.plans()
    assert [plans["area"][i - 1] for i in work] == ["b", "b"]

if __name__ == "__main__":
    for name, test in sorted(globals().items()):
        if name.startswith("test_"):
            test()
            print("ok", name)
