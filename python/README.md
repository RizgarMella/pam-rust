# pam-rust for Python

The Rust `pam` (population activity modelling in very little memory) as a
Python module. Every function works on files and streams the population
through one household at a time, so a population of any size can be
processed on a laptop.

```
pip install maturin
cd python
maturin build --release          # makes a wheel in python/target/wheels
pip install target/wheels/pam_rust-*.whl
```

```python
import pam_rust as pam

print(pam.summary("plans.xml", by="subpopulation"))

report = pam.check("plans.xml")              # problems and things worth knowing
if not report["clean"]:
    print(report["text"])

pam.sample("plans.xml", "sample.xml", 0.1, seed=1)
pam.crop("plans.xml", "study_area.geojson", "cropped.xml")
pam.chain("plans.xml", "scenario.xml.gz",    # several steps, one pass
          crop_to="study_area.geojson", sample_size=0.1, wipe_links=True, seed=1)
pam.apply_policy("plans.xml", "wfh.xml", "remove_person_activities", 0.3,
                 activities=["work"], where={"employment": "office"}, seed=1)
pam.convert("plans.xml", "population.parquet")   # tables for pandas, polars, DuckDB
pam.benchmarks("plans.xml", "benchmarks", by=[["purpose", "departure_hour"]])
pam.run("scenario.toml")                     # a whole run from a run file
pam.plots("plans.xml", "report.html")        # interactive charts, one page
pam.formula("np.log(zones['jobs'])")         # -> "ln(zones.jobs)"
```

File names choose the format: MATSim plans (`.xml`, `.xml.gz`), the
lossless save format (`.jsonl`, `.jsonl.gz`), travel diary csv, and (output
only) a folder of Parquet tables (a name ending `.parquet`).

To look inside a population without loading it:

```python
def count_cyclists(household):
    for person in household["people"]:
        if any(part["kind"] == "leg" and part["mode"] == "bike" for part in person["plan"]):
            cyclists.append(person["pid"])

cyclists = []
pam.each_household("plans.xml", count_cyclists)
```

For small populations and interactive work, `pam.read("plans.xml")` gives
a `Population` held in memory, with `stats()`, `summary()`, `households()`,
`sample()` and `write()`.

This module is not the Python package `pam` (`cml-pam`) and does not
have its object model. It reads and writes the same files. Results
differ from that package in the ways listed in `docs/CHANGES.md`.

Run the tests with `python tests/test_pam_rust.py` once the module is
installed.
