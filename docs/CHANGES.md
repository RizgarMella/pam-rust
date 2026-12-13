# Versions 0.3 to 0.7: its own library, no longer a copy

Up to version 0.2 this crate aimed to give the same output files as the
Python package `cml-pam` 0.4.0, byte for byte, and carried code whose only
job was to imitate Python. From 0.3 the aim is different:

- **Keep what other programs rely on**: the file formats (MATSim plans,
  vehicles and attributes xml, travel diary csv, benchmark and summary
  tables) and the command line.
- **Be numerically correct** rather than identical to Python.
- **Be an ordinary Rust library**: explicit state, established libraries,
  one way of doing each thing.

This file lists what changed, what did not, and what was left alone and why.

## 1. Results that changed, and why

Each of these makes results differ from version 0.2 and from the Python
package. Section 4 says how the changes were checked.

| What | Before | Now | Why |
| --- | --- | --- | --- |
| Random numbers | Python's generator and its streams | A ChaCha generator from the `rand` family | A seed still gives repeatable results, but not Python's |
| Seeded sampling | With a seed, every household got the same random draw, so a 30% sample with a seed kept all households or none | One stream runs across the households | The old behaviour was an accident of reseeding before every draw |
| Seeded point samplers | With a seed, the same point every time for a zone | A sampler owns one stream | As above |
| Sample weights | 1 / sample size cut to a whole number (3 for a 30% sample) | Exact (3.33…) unless it is whole | Cutting lost up to a third of the population's weight |
| Coordinates | Cut to whole units when reading MATSim plans | Kept as written | Cutting moved points by up to a unit, which is destructive in degrees and changed distance bands at their edges |
| Household id 0 | Treated as "no household": each person became their own household | A household like any other | 0 is a valid id |
| Household ids | The number 1 and the text "1" were different households | Ids are text; they are the same household | One rule for ids |
| Snapping | Overwrote each person's household attribute with their person id | Leaves attributes alone | The overwrite destroyed information |
| Missing decimals in xml | `nan` | `NaN` | The form MATSim (Java) reads |
| Decimals in csv and xml | Python's form (`1e-05`, `1e+16`) | Shortest exact form (`1e-5`, `1e16`) | Same numbers; both forms are read by pandas, Java and Rust |
| Weighted totals | Added as pandas does | Added with a correction for lost digits everywhere | 93.42 rather than 93.42000000000002 |
| Activity inference | Visited activities in the order of Python's sets | Visited in plan order | Same in most plans; where a person visits one place several times the labels can differ |
| Fitting (IPF) | Ran all iterations if the first check failed | Stops when converged | The old loop never rechecked |
| Jitter | The latest end of an activity ignored what follows it | Leaves room for later legs and minimum durations | The allowance was computed wrongly |
| `--in_memory` sample messages | Counted households | Counts people, as the streamed path does | Consistency |

Not changed: plan parsing and writing, cropping, policies' effects once a
household is chosen, scoring, benchmarks' structure, summaries' contents,
exact duration arithmetic, and every file layout.

## 2. Design changes

**A pipeline.** `pam::pipeline` reads households from a `HouseholdSource`,
passes them through `Step`s (`Crop`, `Sample`, `WipeLinks`, `Snap`) and
hands them to a sink. The source decides whether to stream, regroup on
disk or hold the population in memory; steps and sinks do not know which.
Every command is now a few lines on top of this, where each used to have
one branch for streaming and another for memory.

**A new command.** `pam chain` runs crop, sample, wipe links and snap in
one pass with no files in between. It gives the same output as running the
commands one after another.

**Explicit random state.** There is no shared generator. Functions that
draw take a `&mut Random`; samplers, planners and choice models own one.
`Random::seeded(n)` repeats; `Random::unseeded()` does not.

**Plain household ids, plain sets, plain number text.** The emulations of
Python's set order, float printing and id typing are gone.

**Errors** are named for what went wrong (`NotFound`, `InvalidValue`,
`InvalidInput`, `OutOfRange`…) rather than after Python exceptions.

## 3. Libraries now used in place of hand-written code

| Was hand-written | Now |
| --- | --- |
| Mersenne Twister and Python's sampling routines (425 lines) | `rand`, `rand_chacha` |
| k-d tree for nearest link | `rstar` |
| Thread handling | `rayon` |
| Edit distance | `rapidfuzz` |
| Eigenvalues for clustering | `nalgebra` (0.4) |
| N-dimensional array for fitting | `ndarray` (0.4) |
| WKB geometry reading and writing | `wkb` |
| Error boilerplate | `thiserror` |
| Temporary folders | `tempfile` |
| Messages printed straight to the terminal | `log` (the command line installs a printer; a program using the library chooses its own) |
| Python float printing (100 lines) | the standard library |
| CPython set emulation (250 lines) | the standard library |

Kept on purpose:

- **Streaming xml reading and writing, and string interning.** The memory
  footprint depends on them.
- **Finished files replace their target only when complete.** `tempfile`
  would create them readable only by their owner.
- **The diary table reader.** Attribute columns are not known in advance,
  so rows cannot be a fixed struct; a column table with type inference is
  the right shape, and a data frame library would be far heavier.
- **DTD validation.** No established Rust library was found for it.

## 4. How the changes were checked

- Before any result was changed, the library swaps were checked against
  the Python package's saved outputs for 1,100 random populations: every
  file identical.
- Each result-changing step was then measured against those same saved
  outputs, and the files that changed were inspected until every kind of
  difference was explained by a row of the table in section 1. On the
  fixed fixtures, the xml outputs differ from the Python package's only in
  coordinates and `NaN` once random steps are set aside.
- The pipeline rewrite was checked by running every command on grouped,
  scattered and version 11 inputs before and after: identical output
  files, apart from the snapping change above.
- `pam chain` gives the same file as crop, then sample, then wipe.
- The stored reference outputs in `tests/reference` are now this crate's
  own. `cargo test` compares against them, so any future change to an
  output shows up.

What this does not establish: that the new random sampling is
statistically right beyond the checks in `src/random.rs` (a seed repeats;
weights give the right shares). Sample a population and compare its totals
before relying on it.

## 5. Version 0.4: the rest of the plan

Nothing in this version changes an existing output file: every command
gives identical files to version 0.3 on grouped, scattered and version 11
inputs.

**One way in and out for every format** (`pam::formats`). MATSim plans,
saved populations (`.jsonl`) and travel diaries (`.csv`) are opened as the
same kind of source and written through the same kind of sink, chosen by
file name. So:

- `pam convert IN OUT` copies a population between any two formats. A
  round trip from MATSim plans through the save format and back gives the
  same plans.
- Every command reads a saved population in place of MATSim plans, and
  `combine`, `chain`, the wipe commands and `convert` write whichever
  format the output name asks for.
- A diary that places trips only by zone cannot become MATSim plans,
  which need a point or link for every activity; the error says so. It
  can be saved or written back as tables.

**User-defined benchmarks.** `pam report benchmarks ... --by
purpose,departure_hour` adds a table of trips counted by any combination
of mode, purpose, departure_hour, arrival_hour, distance and duration
(`BenchmarkSet::add_benchmark` in the library).

**One summary implementation.** The functions that summarise a whole
population used to repeat the logic of the streaming `SummaryBuilder`.
They are now thin wrappers over it.

**More libraries.** `nalgebra` replaces the hand-written eigenvalue
routine in clustering (cluster labels unchanged on the reference inputs),
and `ndarray` replaces the hand-written array in fitting (results equal
to within 1e-12).

## 6. Version 0.5: reach, scale and trust

No existing output file changes in this version either: every command
gives identical files to version 0.4 on grouped, scattered and version 11
inputs, with one thread or several.

### Reach

- **Run files** (`pam run scenario.toml`, `pam::runfile`). One file holds a
  whole run: the input, the steps in order, the output and the reports.
  Policies can now be applied without writing code. A seed in the file
  gives each random step its own repeatable stream. Unknown settings are
  refused, so a misspelt one is not silently ignored.
- **Python** (`python/`, module `pam_rust`). The commands as functions, a
  callback that streams households as dicts, and a small in-memory
  `Population`. Built with `maturin`; one wheel serves every Python from
  3.9. Its tests run against the installed wheel.
- **Packaging.** The package is now `pam-rust` (the name `pam` is taken on
  crates.io by an unrelated library); the library is still `pam` in code
  and the program is still `pam`. `cargo publish --dry-run` passes. A
  release workflow builds the program for Linux, macOS and Windows and the
  Python wheels when a version tag is pushed. It has not been run: it
  needs the repository on GitHub.

### Scale

- **Every core.** Plans are cut into person elements with a plain byte
  scan, parsed in batches on several threads, and delivered in file
  order; writing turns households into xml in batches the same way. On
  two cores commands are about a third faster; the gain grows with cores
  until reading the file itself is the limit. Each thread adds about 3 MB.
- **Regrouping holds nothing per household.** It used to keep a table of
  every household id (about 17 bytes each, so over 1 GB at 60 million
  households). It now sorts on disk in three passes, and the check for
  scattered households spills to disk beyond four million households.
  Measured with 32 MB chunks: 1 million scattered people, 48 MB (it was
  86 MB); 9 million, 48 MB, in 15 minutes. A chunk that turns out bigger
  than expected (a compressed input expanding more than the estimate) is
  split again before it is loaded.
- **Parquet tables** (`pam convert plans.xml tables.parquet`, the `parquet`
  feature): households, people, activities and legs as four Parquet files
  for DuckDB, pandas, polars, R or Spark, written as the population
  streams through.

The 9 million person run found a defect that no smaller test had: the
new reader kept the white space between people, a byte or two each, and
stopped with an error after about four million people. It is fixed and
has a test.

### Trust

- **`pam check`** (`pam::check`): see the README.
- **Statistical tests** (`tests/statistics.rs`): uniform draws are uniform
  and uncorrelated; positions, weighted positions and shuffles have the
  right shares; rounding a weight at random keeps its average; a sample
  keeps the population's total weight, for five combinations of weight
  and sample size; different seeds give unrelated samples; a policy
  reaches the share of people it should. All within five standard
  deviations, with fixed seeds.
- **Threads against one thread**: 300 damaged files (3,000 in the long
  run) must read identically, or fail identically, on four threads and on
  one.
  The 3,000 file run found two files the threaded reader refused and the
  plain one read: a file ending at the last byte of a person's end tag,
  and a person inside a person. Both now read the same and have tests.
- **Continuous testing**: `.github/workflows/ci.yml` runs the tests on
  Linux, macOS and Windows, the lints, the docs, a long damaged-input run,
  and `tools/perf_check.sh`, which fails if a command exceeds a memory or
  time limit. The script passes here; the workflow itself has not been run.
- **Benchmarks**: `tools/benchmark/run.py` generates populations and
  measures both this crate and the Python package. Results are in
  [BENCHMARKS.md](BENCHMARKS.md).

### Also

- `examples/make_population.rs` makes synthetic populations (households
  of one to five, plausible days, routes on a grid network, optionally
  scattered), the same for a given seed.
- Run files take several MATSim inputs (`paths = [...]`).

## 7. Version 0.6: the report page and formulas

### The report page

`pam report plots plans.xml report.html` (and `plots = "report.html"` in a
run file, `pam::plot::PlotReport` in code, `pam_rust.plots` in Python)
writes one self-contained HTML page:

- what people are doing through the day, as shares in 15 minute steps;
- when trips start, by mode; trips by mode; how long trips take;
- time spent on each activity; and the plans of the first 40 people.

Every chart shows its numbers under the pointer or keyboard focus and has
a table view. Colours stay with the activity or mode they stand for
across the page, were checked for colour blind separation in light and
dark, and the layout was looked at in a browser at desktop and phone
widths. The page is built from a stream: 60,000 people took 2.3 seconds
and 11 MB.

### Formulas

Utilities and scopes of choice models were written as Python expressions
because the Python package runs them through `eval`. They are now written
as formulas (`planner/formula.rs`):

| Python expression | Formula |
| --- | --- |
| `act.act == 'work'` | `activity.type == "work"` |
| `person.attributes['age']` | `person.age` |
| `hh.attributes.get('cars', 0)` | `default(household.cars, 0)` |
| `np.log(zones['jobs'])` | `ln(zones.jobs)` |
| `od['time', person.home.area]` | `od.time(from: person.home.area)` |
| `od['time', person.home.area, :, mode]` | `od.time(from: person.home.area, by: mode)` |
| `np.where(c, a, b)`, `a if c else b` | `if(c, a, b)` |
| `x ** 2`, `a // b`, `a & b` | `x ^ 2`, `floor(a / b)`, `a and b` |

What changes for someone writing one: names are checked when the formula
is read (`persn.age` is refused at once, naming what can be used), `and`,
`or` and `if` work on whole columns as well as single values, and travel
data is asked for by what is wanted (`from:`, `to:`, `by:`) and not by
position.

**This changes the library interface**: `Utility::expr`, `Scope::expr`
and `ChoiceModel::configure` now take formulas. A Python expression given
to them is refused with its formula in the message. To bring a model
over, `pam formula "<expression>"` (or `--file` with one on each line,
`formula::from_python` in code, `pam_rust.formula` in Python) rewrites
it; Python with no equivalent is refused, saying which part.

Both forms are read into the same tree and evaluated by the same code.
The choice model reference outputs, made with the Python expressions,
are unchanged with the rewritten formulas.

### Found by running on GitHub for the first time

The first run of the tests on GitHub failed in two places, both fixed:
an example that measures memory did not build on Windows, and a newer
Rust than the one used here flagged one loop.

## 8. Version 0.7: models on a population in memory, from Python

Until now the Python module worked on files, and the choice model, the
travel data and the facility sampler could only be reached from Rust. A
program that builds its own inputs (a demand model that prepares travel
times, matches diaries to households and calibrates against observed
totals) could not use them without writing Rust. Version 0.7 is what such
a program needs. None of it is particular to one program.

### Travel data is held as it is given

`planner/od.rs` held every measure and mode in one array, in full. For
6,856 zones, 15 measures and 4 modes that is 22.6 GB, whatever is in it.
Each measure by a mode is now held on its own, in the form the caller
gives it in:

| Given with | Held as | Size |
| --- | --- | --- |
| `set_matrix` | in full | origins by destinations |
| `set_by_destination` | by destination: one value for each destination, the same from every origin | destinations |
| never given (`OD::unfilled`) | not held | nothing |

A total by destination, or a price at a destination that a calibration
adjusts, is by destination by its meaning. A measure a model never reads
does not have to be given.

The form is the caller's statement. **It is never worked out from the
values.** An earlier design looked for matrices that were all zeros, or
equal to another, and held those once. It was dropped: the memory a run
took would have depended on what the numbers happened to be, so a matrix
that is empty today and filled tomorrow would have changed the footprint
of a run that had not otherwise changed. A matrix given in full is held
in full, zeros or not, and `stored_values` and `dense_values` say what is
held against what the same data would take in full.

Reading what was not given is an error that names the measure and mode,
never a zero. The choice model checks before it evaluates anyone:
`Expression::od_measures` lists the measures a formula names (also
`Utility`, `Scope`, `ChoiceModel::od_measures`, and `pam_rust.measures`),
and `ChoiceModel::check_od` requires those. If a formula names a measure
by something worked out as it runs, or the utility is a function, every
measure is required.

A copy of travel data shares its matrices with the original until one is
written to, so giving the data to a model does not double it.

**This changes the library interface**: `OD::data` is gone. `OD::new`
still takes one array and holds every matrix in full, `at`, `get`,
`from_origin` and `to_destination` read as before, and `to_dense` gives
the array back.

### A population in memory as tables of columns

`pam_rust.Population` could be read, summarised, sampled and written. It
can now be built from tables (`Population.from_tables`), written as travel
diary tables (`write_tables`) and given places by a sampler
(`sample_locations`). And it can be read and changed from Python, as three
tables of columns: people, activities and legs (`python/src/tables.rs`).

```python
kind, data, zones = population.columns("activities", ["zone"])["zone"]
codes = numpy.frombuffer(data, dtype="int32")          # a position in `zones` for each activity
population.set_columns("activities", {"x": x.tobytes(), "y": y.tobytes()}, rows=chosen.tobytes())
```

A row is a position in population order. Numbers cross as bytes of 64 bit
values and every text column (a zone, a type, a mode, an attribute) as 32
bit codes with the list they index, so three million zone names are
twelve megabytes. Columns are read for a range of rows, so a population
of any size can be worked through a part at a time, and no object is made
for a person, an activity or a leg.

This is the whole of the interface for changing a population. A first
version of this work instead added a method for each thing one program
needed done (merge these modes, set a home from an attribute, place an
activity type for listed people). Those were that program's rules under
general names, and the next program would have needed its own. They were
taken out before release: such a rule is a few lines on arrays in the
program it belongs to, and this library does not need to know it.

### Python classes for the engines

What does need the library is the work done for each person at scale
(`python/src/model.rs`):

- `OD`: travel data, as above.
- `ChoiceMNL`: the location and mode choice model on a population and
  travel data, with batching, a seed, the choices made, the sum of the
  probabilities of each alternative and, for small cases, every utility.
- `FacilitySampler`: from a facilities file and a zones file, with
  `sample` and `sample_many` (a point for each of many zones and types).
  `use_facilities_of("business", "work")` lets an activity type with no
  facilities of its own draw from another's (also in Rust,
  `FacilitySampler::use_facilities_of`).

Arrays cross as bytes (`array.tobytes()` in, `numpy.frombuffer` out), so
the module still does not depend on NumPy.

### Checked

Unit tests in `planner/od.rs` for each form, for what is not held and for
copies; tests of the Python classes in `python/tests/test_pam_rust.py`,
including a model refused for a measure that was not given and the same
model run once it is, and columns read, written and refused. The Python package is now built, linted and tested
on every change (`python` job in `.github/workflows/ci.yml`); before, it
was built only for a release.

## 9. Version 0.8: matrices held in less memory

A dataset of travel data for a few thousand zones is tens of matrices of
tens of millions of values each, and until now a matrix given in full took
8 bytes for every origin and destination. Version 0.8 adds two forms that
take less, for the caller to choose matrix by matrix. A matrix in full is
still the default and nothing changes for it.

### Hierarchical matrices

`planner/matrix.rs`, `Hierarchical`, reached through `OD::set_hierarchical`.
For a matrix that varies smoothly between places. The caller gives the
matrix in full, a point for each origin and destination, and a tolerance:
the most any value read back may differ from the value given.

- The origins are split in two by where they are, again and again, into a
  tree of groups, and so are the destinations.
- The block of the matrix between two groups that are well apart is held
  low rank: as the product of two thin matrices. It is built by cross
  approximation with full pivoting, which takes out the row and column of
  the largest remaining error until no value is off by more than the
  tolerance.
- Blocks between groups that are not well apart are split further. A block
  that is not smaller low rank is split too, down to the smallest groups,
  where it is held in full.
- Blocks are held in 32-bit numbers where the tolerance still holds after
  rounding to them, and in 64-bit where it does not. The check is made on
  every block against the values given, so the tolerance is a limit on
  every value and not an average.
- A tolerance of zero holds every value exactly.
- Values given afterwards (`OD::set`, `OD::set_destination`) are held
  exactly, apart from the blocks. That suits a few values. A matrix that
  is changed throughout, such as one updated on every pass of a
  calibration, is better held in full.

What it saves depends on the matrix and the tolerance. Measured beforehand
on eight made-up matrices over 6,856 zones (research runs
`matrix-structure-20261212-114135` and `-120007`, an earlier form of the
same method with 64-bit numbers and a tolerance on the root mean square):
time over a road-like network was 14 times smaller at an error of 0.1% and
4 times smaller at 0.0001%; a time with 1% noise in it was not smaller at
all below the noise. Global low rank and a tree without the test for
"well apart" were measured too and did worse at tight tolerances. The
figures for this implementation on real matrices are still to be measured.

### Coded matrices

`planner/matrix.rs`, `Coded`, reached through `OD::set_coded`. For a matrix
with few different values: the list of values, and for each origin and
destination a position in the list in 1, 2, 4, 8 or 16 bits. Exact. More
than 65,536 different values are refused. A yes-or-no matrix takes one
bit a value, 64 times less than in full.

### One way of reading, whatever the form

- `OD::row` now returns the values held where the matrix is in full or by
  destination, and a new list where the row has to be worked out
  (`Cow<[f64]>`, where it returned `&[f64]`). Code that indexes or iterates
  the row is unchanged.
- `OD::column` is new: the values from every origin to one destination.
- A formula that reads a whole row or column (`od.time(from: ...)`,
  `od.time(to: ...)`) reads it in one piece, where it read value by value.
- `OD::stored_bytes` is new. `OD::stored_values` counts a hierarchical or
  coded matrix as its bytes divided by 8.
- `Form` has two more values, `Hierarchical` and `Coded`.

Python: `OD.set_hierarchical`, `OD.set_coded`, `OD.hierarchical_summary`,
`OD.stored_bytes`; `OD.form` also answers "hierarchical" and "coded".

### Checked

Unit tests in `planner/matrix.rs`: a smooth matrix, a matrix of noise, a
tolerance of zero, an empty and a single-value matrix, each read by value,
by row and by column and compared with the values given; values given
afterwards; coded matrices that grow their list. In `planner/od.rs`: the
two forms read through `OD` against the same matrix in full. In
`python/tests/test_pam_rust.py`: the choice model on hierarchical travel
data gives the same choices and utilities as on the matrix in full at a
tolerance of zero, and utilities and expected totals within the bound the
tolerance implies at 0.000001 and 0.01.

### Tables written a household at a time

`write::to_csv` (Python: `Population.write_tables`) built the four tables
whole, every row a map of column name to value, and then wrote them. The
memory that took grew with the population and was the largest of a run:
about 7 GB for 565,000 people.

It now goes through the population twice. The first time it only notes,
for each table, the columns in the order they are first met and what each
column holds (which decides how a value is written: a whole number as a
decimal in a column that also has decimals or gaps, a time as a date in a
column of midnights). The second time it writes each household's rows to
the csv files, and to the GeoJSON files where a table has geometry, as it
reaches them. Nothing the size of the population is held.

The files are the same, byte for byte. `write/diary.rs` keeps the
whole-table way for GeoPackage and GeoParquet, which are written from a
whole table, and a test writes three populations (two plans files and a
travel diary, with and without coordinate systems and geometry) and an
empty one both ways and compares every file.

### A travel diary taken in a few households at a time

`read_matsim` already builds each person as it reaches them in the plans
file. A travel diary could only be given whole: three tables, linked to
each other before any plan is built. From Python that meant every value of
every column as a Python object and then as a value here, all at once:
about 4 GB on top of the tables for 565,000 people.

`Population::append` moves the households of one population into another,
after those already there, and refuses a household that is in both. With
it a diary is built in parts: the rows of some of the households from each
table, built into a population and appended (Python:
`Population.add_tables`, after `Population.from_tables` for the first
part). Only one part is held as values at a time.

The population is the one the whole tables give when the parts come in
the order households are put in (sorted by id) and each table names the
household of every row. A test in `read/diary.rs` builds the test diary
whole and in parts of one and two households and compares the tables
written from each; one in `python/tests/test_pam_rust.py` compares the
columns. One limit: a column that is worked out for a table (a home zone
copied from another table, say) is typed from the rows of the part, so a
part with gaps in whole numbers holds decimals where a part without holds
whole numbers.

### A population held as columns

A `Population` holds an object for each household, each person and each
activity and leg of their day. Its own account of what it holds
(`Population::held`) is 2,757 bytes a person for a travel diary of 565,000
people, and the process holds about twice that: the allocator adds to each
of the millions of small pieces, and leaves room between them that cannot
be given back.

`core::Columns` holds the same households as columns of values, a row for
each household, person, activity and leg. A column takes little because of
what a population is like:

- a zone, an activity type, a mode, a weight or an attribute has few
  different values, so each is held once and a row holds its position among
  them, in one byte up to 256 values and two up to 65,536;
- a column whose rows all hold the same value holds only that value;
- a time of day is held in whole seconds while every time is one;
- a leg starts and ends where the activities either side of it are, so its
  ends are held only where they are not those, and then as columns of
  their own;
- points are held only once one has been given.

Nothing is lost. A household asked for is made from the columns as the
object it was given as, equal in everything it holds, and a household that
is changed is written back over its rows. What the columns have no place
for (vehicles, plans that were not selected, a route or attributes on a
leg, a day that is not activities and legs in turn, a map as an attribute's
value) is kept as the object it is, in its place in the order.

`core::Households` is what `Population` and `Columns` have in common:
households in an order, gone through or changed one at a time. The choice
model, the linking of plans, the drawing of points, the summary, the table
writer and the Python tables of columns are written on it, so each works on
either and does the same thing: the same code runs on the same objects, a
household at a time. A choice task now carries the position of its
household (`ChoiceIdx::household`) so that a model finds it without a map
from ids. Anything else that needs a `Population` gets one from
`Columns::to_population`.

From Python, `Population.from_tables(..., columns=True)` builds a
population held as columns, `add_tables` adds to it, `hold_as("columns")`
or `hold_as("objects")` changes how one is held, and `form` and `held()`
say how it is held and in how many bytes. Every other method is unchanged.

What it costs is time: a household worked on is made into objects and
written back, so a pass over every household takes longer than a pass over
objects that are already there.

Checked by tests that, for plans with points, plans with routes and
vehicles, and a travel diary: a population read back from columns is the
one given, in everything it holds; a change made a household at a time
gives what it gives on the objects; the tables written are the same files
byte for byte; and, from Python, every column, the choices of a choice
model, the summary and the files written are the same for a population
held either way.

### Draws that belong to the person

A choice model draws one number for each activity it locates. By default
one generator runs across the activities in population order, so what an
activity draws depends on how many come before it: take the population in
another order, or a part of it, and everyone draws differently.

`ChoiceModel::set_draws_by_person` (Python: `set_draws_by_person()`) makes
each activity draw from a generator of its own, keyed by its household,
person and place in the plan (`Random::keyed(seed, key)`). The draw then
depends only on the model's seed, the pass and the activity. A population
modelled in parts gives, person for person, what it gives modelled whole,
so the work can be divided between processes or machines with nothing
shared but the seed.

It is off by default, and the two ways give different draws from the same
seed. Checked from Python: the choices are the same whole, batched on two
threads, in reverse order and for a part of the population, and drawing in
order is shown not to have that property.

### Travel data kept in a file

Travel data is given to an `OD` a matrix at a time, and a hierarchical
matrix is worked out from the matrix in full, which takes time and, while
it is done, the memory of the matrix in full. Every run on the same data
did that again.

`OD::save(path, built_from)` writes a dataset as it is held: the names,
and every matrix in the form it was given in. `OD::load(path)` reads it
back, the same to the last bit, without building anything, so the time is
that of reading the bytes and the memory is what the dataset holds. The
file is about the size of `stored_bytes`. `built_from` is a line of text
kept in the file to say what it was made from, and `OD::built_from(path)`
reads it without the data, so that a run can refuse a file that is not
the one it expects. From Python: `od.save(path, built_from=...)`,
`OD.load(path)`, `OD.built_from(path)`.

The layout is this crate's own (a mark and a version, counts and
little-endian numbers) and is read only by it. A file that is cut short,
is something else, or is from a later version is an error that says so;
a count that is wrong is never a request for that much memory. Checked:
a dataset with every form, a matrix not given and values changed after
building is the same when loaded, in forms, values and bytes held; a
loaded dataset saved again is the same bytes; cut files are refused.

### A choice model balanced to totals

Where the places to go to are limited in number (jobs, school places), a
choice model left to itself sends too many to some and too few to others.
The usual correction is a price for each destination and mode, added to
the utility and moved until the totals the model expects are the totals
wanted. That loop was left to the caller, who had to read the expected
totals, work out the change and write the prices back between uses.

`ChoiceModel::balance` does it. A `Balance` names the measure that holds
the prices, the totals wanted, the number of passes, what each activity
stands for (`weight`: one over the share, for a sample), an `offset` added
to both totals before their ratio is taken, and optionally one destination
and mode whose price stays at zero. Each pass adds
`ln((wanted + offset) / (expected + offset))` to each price and forgets
the choices, so the next use of the model draws with the new prices. It
returns what each pass expected and the most any price moved. The prices
are held in full or by destination; by destination takes one row.

Nothing is chosen for the caller: the offset, the number of passes and
whether a price is fixed are all given. A ratio with no logarithm (nothing
wanted or nothing expected, with no offset) is an error that names the
destination, not a price of infinity. Checked from Python: with everyone
in one zone one pass is exact, in both forms; a weighted sample, an offset
and a fixed price behave as described; wrong sizes and names are refused.

### The nearest place of a kind

Some activities are not chosen among zones: they go to the nearest place
that will do, such as the nearest school of a child's level. `Places`
(`planner::nearest`) holds points, each of a kind and optionally in a
zone, and finds the nearest of a kind to a point. `assign_nearest` puts
each activity in scope at the nearest place, to the person's home point,
of the kind a formula gives for it, and links the plans. Scope and kind
are formulas like any other, so which activities, and which kind for
whom, are written down and not coded:

    scope: activity.type == "education"
    kind:  if(person.age < 11, "primary", "secondary")

Nearest is by straight line. Of places equally near the first given is
taken, so the answer does not depend on the index. A person in scope with
no home point, or a kind with no place, is an error that names them. From
Python: `Places(kinds, x, y, zones=None)`, `places.nearest(kind, x, y)`,
`places.assign(population, scope, kind)`. Checked for a population held
as objects and as columns.

### Stops on the way, by the model's own rules

Between the places of a day that are fixed first (home, work, school) are
stops whose places follow from where the person comes from and goes to.
The model for them carried over from PAM has its weights built in: one
measure for attraction, and fixed shapes for the ratio of the two legs
and for the detour. A model with other ideas (an impedance by purpose and
mode, another attraction for business, a different fallback) could not be
written with it.

`planner::stops::StopChoice` locates the same stops, along the same
chains, with weights that are formulas. A rule is a condition and a list
of weights; for each stop the first rule whose condition holds is used,
and the zone is drawn with the first weight in its list that is above
zero for some zone, so that what to fall back on is written down too. If
none is, every zone is equally likely, and the report counts how often
each of these happened. Formulas there can name `start` (the activity the
chain starts at), `previous` (the activity
the person comes from), `anchor` (the activity the chain ends at), `mode`
and `last_mode`, beside everything else. Nothing about the weights is
built in.

Draws are from one generator in population order or, with `ByPerson`,
from a generator for each person, so that a person's stops depend only on
the seed and on them. The model carried over from PAM is unchanged.
From Python: `StopChoice(od)`, `rule(when, weights)`, `apply(population,
seed, by_person=False, workers=1)`. Checked for a population held as
objects and as columns, both ways of drawing, the fallback, and a stop no
rule is for.

With draws by person the stops can be located on several threads
(`apply_on`), a household at a time in blocks, and the result is the one
a single thread gives: checked on the example model, four threads
against one. Draws in population order stay on one thread.

## 10. Considered and left as they are

- **Terminal tables.** The summary's boxed table is 50 lines with a
  particular centring rule. `tabled` centres differently, so swapping
  would shift cells by a space for no gain in capability.
- **The single SVG figures** (`plot/plans.rs`, `plot/stats.rs`,
  `plot/extra.rs`) are as they were. The report page of version 0.6 is
  the better way to look at a population; the figures remain for
  documents and for code that already uses them.
- **The diary table reader**, for the reason in section 3.
- Summaries still print sets of attribute values as `{'a', 'b'}`.

`tools/python_audit` holds the scripts that compare outputs with the
Python package. They are an audit tool now, not a test: random outputs and
the rows of section 1 will differ.
