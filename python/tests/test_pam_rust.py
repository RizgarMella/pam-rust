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

if __name__ == "__main__":
    for name, test in sorted(globals().items()):
        if name.startswith("test_"):
            test()
            print("ok", name)
