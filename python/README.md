# pam-rust for Python

The Rust `pam` (population activity modelling in very little memory) as a
Python module. Its functions work on files and stream the population
through one household at a time, so a population of any size can be
processed on a laptop. Its classes hold a population in memory and apply
models to it (see "Models on a population in memory").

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

## Models on a population in memory

For a program that builds its own inputs and applies models between
reading a population and writing it. Arrays cross as bytes of 64 bit
floats, so NumPy is optional: `array.tobytes()` in, `numpy.frombuffer` out.

```python
population = pam.Population.from_tables(           # dicts of column -> list
    {c: trips[c].tolist() for c in trips}, people={c: people[c].tolist() for c in people})

od = pam.OD(["time", "price"], zones, zones, ["car", "bus"])    # nothing held yet
for mode in ("car", "bus"):
    od.set_matrix("time", mode, times[mode].tobytes())          # in full: origins by destinations
    od.set_by_destination("price", mode, price[mode].tobytes()) # one value for each destination

model = pam.ChoiceMNL(population, od, zone_names=zones, zones={"jobs": jobs})
model.configure("-0.05 * od.time(from: person.home.area) + od.price(from: person.home.area)"
                " + 0.4 * ln(zones.jobs)", 'activity.type == "work"')
model.set_seed(1)
model.set_batching(256, workers=8)                 # totals and choices only: little memory
model.apply(population)                            # refused, by name, if a measure it reads is not held
expected = numpy.frombuffer(model.expected_totals(population)).reshape(len(zones), 2)

od.set_by_destination("price", "car", new_price.tobytes())
model.set_od(od)                                   # use the changed data; choices are drawn again
model.apply(population)

sampler = pam.FacilitySampler("facilities.parquet", "zones.parquet", zone_id_field="zone")
sampler.use_facilities_of("business", "work")
population.sample_locations(sampler)
population.write("plans.xml.gz")
population.write_tables("tables", crs="EPSG:27700", to_crs="EPSG:4326")
```

`od.stored_values` against `od.dense_values` says how much is held. A
measure is held in the form it was given in, never one worked out from
its values, and one that was not given is an error to read, not a zero.
`pam.measures(formula)` lists the measures a formula reads.

To add a model of your own in Rust that works on the same objects, depend
on this crate as a library and call `pam_rust::register` from your module.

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
