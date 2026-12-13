# pam (Rust)

A library and command line tool for building, modifying and reporting on
populations of activity plans: who goes where, when, how and why, over a
day. It began as a port of [PAM](https://github.com/arup-group/pam)
(`cml-pam`), the City Modelling Lab's Population Activity Modeller.

It reads and writes the same files as the Python package (MATSim
population xml, travel diary csv, vehicles xml) and has the same commands,
so it can take its place in a workflow. It is built to run in very little
memory: a 60,000 person population is processed in about 7 MB, where the
Python package needs about 1 GB.

From version 0.3 it no longer aims to reproduce the Python package's
outputs digit for digit. Results are the same in kind, and where they
differ it is listed, with the reason, in [docs/CHANGES.md](docs/CHANGES.md).

## Documentation

- [docs/GUIDE.md](docs/GUIDE.md): what the code models, for people new to
  activity based modelling or to PAM.
- [docs/MODELLING.md](docs/MODELLING.md): how to build a model from the parts
  here, with a whole one in [python/examples/activity_model](python/examples/activity_model).
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how the code is built and why.
- [docs/CHANGES.md](docs/CHANGES.md): what each version changed.
- [docs/BENCHMARKS.md](docs/BENCHMARKS.md): memory and speed against the
  Python package, and at scale.
- [docs/REVIEW.md](docs/REVIEW.md): the earlier code review against the
  Python package (version 0.2).

## Build

```sh
cargo build --release      # library, and the `pam` binary in target/release
cargo test                 # unit, behaviour, reference and damaged-input tests
```

Needs a recent stable Rust (built and tested with 1.97; the code uses
language features that arrived in 1.88). The package is `pam-rust`; in code the library
is `pam` and the program is `pam`. The default build has no C dependencies.
Two optional features add file formats:

```sh
cargo build --release --features gpkg         # GeoPackage (bundles SQLite, needs a C compiler)
cargo build --release --features parquet      # Parquet tables, GeoParquet, parquet network/zone input
cargo build --release --features all-formats  # both
```

## Command line

The commands and options of the Python tool are all here, with more added:

```sh
pam check plans.xml                              # problems to fix before a long run
pam report plots plans.xml report.html           # interactive charts, one page
pam report summary plans.xml -k subpopulation
pam report benchmarks plans.xml out_dir --by purpose,departure_hour
pam report stringify plans.xml
pam crop plans.xml boundary.geojson out_dir
pam combine a.xml b.xml -o combined.xml
pam sample plans.xml out_dir -s 0.1 --seed 1234
pam wipe-all-links plans.xml out.xml
pam wipe-links plans.xml out.xml link-a link-b
pam snap-facilities plans.xml out.xml network.geojson

pam chain plans.xml out.xml --crop_to area.geojson --sample_size 0.1 --seed 1 --wipe_links
pam convert plans.xml population.jsonl.gz        # or a diary .csv in, or tables.parquet out
pam run scenario.toml                            # a whole run from one file
pam regroup plans.xml regrouped.xml -h hid
pam formula "np.log(zones['jobs'])"              # a Python choice expression as a formula
```

- **`check`** reads a population once and reports what would break or
  distort a run (people sharing an id, broken plans, activities with no
  location, missing weights) and what is worth knowing (scattered
  households, the extent of the coordinates, the activities, modes and
  attributes present). It exits with an error if there are problems.
- **`report plots`** writes one HTML page, with nothing to install and
  nothing fetched: what people are doing through the day, when and how
  they travel, how long it takes, and a sample of plans. Charts answer to
  the pointer and the keyboard, each has a table of its numbers, and the
  page follows the light or dark setting of the device. Like the other
  reports it reads a household at a time (11 MB for 60,000 people).
- **`chain`** runs crop, sample, wipe links and snap (whichever are asked
  for) in one pass over the input, with no files in between.
- **`convert`** copies a population between formats, chosen by file name:
  MATSim plans (`.xml`), the lossless save format (`.jsonl`), travel diary
  csv, and, for analysis, a folder of Parquet tables (a name ending
  `.parquet`, with the `parquet` feature). Any command reads a `.jsonl`
  population in place of plans.
- **`run`** carries out a run file: an input, steps in order (crop,
  policies, sample, wipe links, snap), an output and reports. `pam run
  --example` prints one to start from; `--dry_run` checks it. This is how
  policies are applied without writing code.
- **`--by`** on `report benchmarks` adds a benchmark of your own.
- **`--threads N`** (before the command) sets how many threads read and
  write plans: by default every core, up to 8.

### Memory and speed

Commands read plans one household at a time, so memory does not depend on
the size of the population: about 10 to 15 MB, where the Python package
needs 7 to 35 MB for every thousand people. Measured side by side it is
4 to 27 times faster and, at 115 thousand people, uses 109 to 242 times
less memory.
[docs/BENCHMARKS.md](docs/BENCHMARKS.md) has the full side by side
comparison and how to repeat it.

Three things change the picture:

- **Threads.** Reading and writing use every core. Each thread adds about
  3 MB; `--threads 1` uses the least memory (about 8 MB) and is roughly a
  third slower on two cores.
- **Scattered households.** If a household's people are not next to each
  other in the file, the file is first regrouped on disk, in chunks
  (`--regroup_chunk_mb`, default 128). Memory then follows the chunk size
  and not the population: with 32 MB chunks, 1 million people took 48 MB
  and 9 million took 48 MB. It needs free disk of about twice the
  uncompressed input (`--temp_dir` chooses where).
- **Parquet tables** are written in groups of 50,000 rows, which takes
  about 80 MB.

`--in_memory` holds the population in memory instead, and `--no_regroup`
does so only for scattered input. Neither is needed in normal use.

## From Python

`python/` holds a Python module, `pam_rust`, with the same commands as
functions, a streaming callback, and a small in-memory `Population`:

```python
import pam_rust as pam

print(pam.summary("plans.xml", by="subpopulation"))
pam.chain("plans.xml", "scenario.xml.gz", crop_to="area.geojson", sample_size=0.1, seed=1)
pam.convert("plans.xml", "population.parquet")
```

See [python/README.md](python/README.md) to build and install it.

## Library

```rust
use pam::policy::{apply_policies, RemovePersonActivities};
use pam::read::{read_matsim, ReadMatsimOptions};
use pam::write::{write_matsim, WriteMatsimOptions};

fn main() -> pam::Result<()> {
    let opts = ReadMatsimOptions::default().household_key("hid");
    let mut population = read_matsim("plans.xml", &opts)?;
    println!("{population}: {}", population.stats());

    pam::rng::seed_int(1234);
    let policy = RemovePersonActivities(&["work"], 0.5, None)?;
    apply_policies(&mut population, &[&policy])?;

    write_matsim(&mut population, "out/plans.xml", &WriteMatsimOptions::default())?;
    population.to_csv("out", None, None, true)?;
    Ok(())
}
```

`examples/quickstart.rs` goes from a travel diary to MATSim xml,
`examples/plots.rs` writes single figures and the travel map for a plans file, and
`examples/memcheck.rs` reports the memory a plans file takes.

### Working within a memory budget

- **Stream.** `pam::stream::stream_matsim_households` and
  `pam::read::matsim::stream_matsim_persons` hand over one household or
  person at a time; `pam::write::Writer` writes them as they come.
  `SummaryBuilder`, `BenchmarkSet`, `sample_household` and `NetworkSnapper`
  are the per-household forms of the reports, sampling and snapping.
- **Compact model.** Activity types, modes, zones and links are interned
  (`pam::Sym`, 8 bytes each however often they repeat), routes are stored as
  link numbers, and containers are trimmed after reading.
- **Batched choice models.** `ChoiceModel::set_batching(Some(rows), workers)`
  evaluates location and mode choice in batches of home zones and keeps only
  the choices and expected totals, not the utility and probability matrices.
  Results are the same for any batch size or number of workers.
- **Skip what you do not need.** `ReadMatsimOptions` can leave out routes,
  leg attributes, unselected plans or (with `skip_plans`) the plans.

### Saving and loading

`Population::save` / `Population::load` (and the same on `Household` and
`Person`) keep everything, including what MATSim xml drops: household
attributes, zones, weights and names. This takes the place of pickling. The
file is JSON lines, one household per line, gzipped if the name ends `.gz`,
and can be streamed with `pam::store::stream_saved_households`.
`FacilitySampler::export_activity_areas` / `load_activity_areas` save the
zone to facility join.

### Where things are

| Python | Rust |
| --- | --- |
| `pam.core` (`Population`, `Household`, `Person`) | `pam::core` |
| `pam.activity` (`Plan`, `Activity`, `Leg`, `Route`) | `pam::activity` |
| `pam.location`, `pam.vehicles`, `pam.variables`, `pam.utils` | `pam::location`, `pam::vehicles`, `pam::variables`, `pam::time` / `pam::xml` |
| `pam.read` | `pam::read` (`read_matsim`, `stream_matsim_persons`, `load_travel_diary`) |
| `pam.write` | `pam::write` (`write_matsim`, `Writer`, `to_csv`, `write_od_matrices`) |
| `pam.policy` | `pam::policy` (policies, modifiers, probability samplers, filters) |
| `pam.samplers` | `pam::samplers` (`basic`, `population`, `attributes`, `time`, `spatial`, `facility`, `tour`) |
| `pam.scoring`, `pam.optimise` | `pam::scoring`, `pam::optimise` |
| `pam.operations` | `pam::operations` (`combine`, `cropping`, `snap`) |
| `pam.planner` | `pam::planner` (`choice_location`, `od`, `zones`, `ipf`, `clustering`, `encoder`) |
| `pam.array` | `pam::array` |
| `pam.report` | `pam::report` (`summary`, `benchmarks`, `stringify`) |
| `pam.plot` | `pam::plot` (interactive HTML report, SVG figures, HTML travel map) |
| pickling | `pam::store` |
| DTD validation | `pam::validate` |
| GeoPackage, GeoParquet | `pam::geoformats` |
| `random`, `numpy.random` | `pam::rng` |

Python keyword arguments become option structs with defaults
(`ReadMatsimOptions`, `WriteMatsimOptions`, `DiaryOptions`,
`FacilitySamplerOptions`). Python callables (probabilities, filter
conditions, utilities) are closures. DataFrames are replaced by small typed
tables: `pam::read::Frame` for inputs and `pam::table::Table` for outputs.

### Random numbers

Nothing random is hidden. A function that draws random numbers takes the
generator to draw from, and samplers, planners and choice models own one:

```rust
use pam::random::Random;

let mut rng = Random::seeded(1234);          // the same results every run
pam::policy::apply_policies(&mut population, &[&policy], &mut rng)?;
let sampled = pam::samplers::population::sample(&population, 0.1, &mut rng, false)?;
```

`Random::unseeded()` gives different results each run. On the command
line, `--seed` takes a number or any text.

### One pass, several operations

```rust
use pam::pipeline::{Crop, HouseholdSource, Sample, SourceOptions, Step, run};
```

A `HouseholdSource` hands out households one at a time (streaming,
regrouping on disk or holding the population as the input requires), a
chain of `Step`s changes them, and a sink receives them. The commands are
built from this, and so can your own. See `src/pipeline.rs`.

## Tests

`cargo test` runs:

- **Reference tests** (`tests/reference.rs`): a fixed set of operations on
  the inputs in `tests/data`, compared with stored outputs. Any change to
  an output file fails here. To accept an intended change, inspect it and
  run `PAM_UPDATE_REFERENCE=1 cargo test --test reference`.
- **Behaviour tests** (`tests/core.rs`, `tests/smoke.rs`,
  `tests/formats.rs`): the model, save and load, regrouping, streaming
  against in-memory, the optional formats.
- **Damaged input tests** (`tests/robustness.rs`): thousands of broken
  files, none of which may crash, and reading on several threads must
  agree with reading on one.
- **Statistical tests** (`tests/statistics.rs`): random draws, samples and
  policies have the shares and averages they should.

`tools/perf_check.sh` fails if a command uses more memory or time than
its limit, and `.github/workflows/ci.yml` runs all of this on every
change.

## Relationship to the Python package

The file formats and commands are the same. The outputs are not identical
and are not meant to be: random draws differ, and a number of behaviours
that were accidents of the Python implementation have been corrected.
[docs/CHANGES.md](docs/CHANGES.md) has the full list. The ones most likely
to be noticed:

- A seed gives repeatable results, but not the Python package's.
- A seeded sample is a real sample (the Python package gives every
  household the same draw).
- Coordinates are kept as written, not cut to whole units.
- A household id of 0 is a household.
- Sample weights are exact (3.33… for a 30% sample, not 3).

## Licence

MIT, as the original. PAM is copyright Arup; see `LICENSE`.
