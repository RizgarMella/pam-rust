# Technical guide: how the code is built

This explains the structure of the crate and the reasoning behind its main
design decisions. For what the code models, see [GUIDE.md](GUIDE.md); for
the review findings, see [REVIEW.md](REVIEW.md).

## 1. Goals, in priority order

1. **Serve the same programs.** The file formats and the command line are
   those of the Python package, so the tool can replace it in a workflow.
2. **Correct numbers.** Exact arithmetic on times, accurate totals, real
   random sampling. Not "whatever Python gives".
3. **Low memory.** Large runs must not need memory in proportion to the
   population.
4. **No crashes on bad input.** Operations return an error.
5. Speed, after the above.

Up to version 0.2 the first goal was "the same output files as the Python
package", and several modules existed only to imitate Python. They are
gone; [CHANGES.md](CHANGES.md) lists what that changed.

## 2. Layout

```
src/
  lib.rs            module list and re-exports
  bin/pam/          the command line tool: main.rs (dispatch), args.rs
                    (commands and flags), commands.rs (one function each)
  error.rs          PamError and Result
  variables.rs      constants (start and end of day, speeds, band labels)

  -- the model --
  core/             population.rs, household.rs, person.rs, and travel.rs
                    (trips as flat records for reports)
  activity/         Activity (mod.rs), leg.rs, route.rs, component.rs, and
                    plan/: the Plan itself (mod.rs) with trips.rs,
                    validate.rs, infer.rs and edit.rs for what is done to it
  location.rs       Location, Point
  time.rs           Time and Delta (microseconds), exact arithmetic
  value.rs          Value (attribute values), Num (weights), Attributes
  vehicles.rs       vehicle types, vehicles, electric vehicle specs
  sym.rs            interned strings, compact string maps, link numbers

  -- input and output --
  xml.rs            streaming xml reader, lxml-compatible writer
  read/             matsim.rs, diary.rs, frame.rs (csv tables as pandas reads them)
  write/            matsim.rs, diary.rs (csv and map layers), matrices.rs
  table.rs          output tables, formatted as pandas writes them
  geom.rs           GeoJSON and shapefile input, projections, GeoJSON output
  geoformats.rs     GeoPackage and GeoParquet (optional features)
  store.rs          lossless save and load
  stream.rs         household streaming, scanning, regrouping
  validate.rs       DTD validation

  -- operations --
  policy/           policies, modifiers, probabilities, filters
  samplers/         population, attributes, time, spatial, facility, tour
  operations/       combine, cropping, snap
  scoring.rs        Charypar-Nagel plan scoring
  optimise/         grid search, random rescheduling
  planner/          choice models, OD data, zones, IPF, clustering, encoders, expr
  array/            plans as arrays
  report/           summary, benchmarks, stringify
  plot/             the interactive report page, SVG figures and the HTML travel map

  -- shared --
  pipeline.rs       household sources, steps and running them (section 4)
  formats.rs        one source and sink interface for MATSim, saved and diary populations
  runfile.rs        run files: a whole run described in TOML
  check.rs          the population check
  parquet_tables.rs Parquet tables for analysis (feature `parquet`)
  stream.rs         scanning, streaming and regrouping plans files
  random.rs         the random number generator
  text.rs           number and name formatting

tests/              see section 8
examples/           quickstart, plots, make_population (synthetic populations),
                    measure (time and peak memory of a command), profile
python/             the Python module pam_rust (PyO3, built with maturin)
tools/              perf_check.sh, benchmark/ (against the Python package),
                    python_audit/ (output comparison with the Python package)
docs/               this file, GUIDE.md, REVIEW.md
```

## 3. The data model and memory

### 3.1 Shape

`Population` holds `IndexMap<String, Household>`; a household holds
`IndexMap<String, Person>`; a person holds a `Plan`, whose `day` is a
`Vec<PlanComponent>`, an enum of `Activity` and `Leg`. Insertion-ordered
maps are used throughout so that output order follows input order.

Ids are text. A household id read from a numeric attribute or column is
remembered as a number only so that it can be written back as one.

### 3.2 Where the memory went, and what was done

Measured on 60,000 people with routes and unselected plans, the first
version of the port held 612 MB. A population is mostly plan components,
and each component was mostly strings: the activity type, the mode, the
zone, the link, and for a leg a route of link ids and a map of attributes.
The same few hundred strings were stored millions of times.

| Change | Held memory |
| --- | --- |
| starting point | 612 MB |
| intern repeated strings; routes as link numbers; compact attribute maps | 257 MB |
| trim spare capacity after reading | 198 MB |
| size household maps exactly | 173 MB |

- **`Sym`** (`sym.rs`) is an interned string: a pointer to the one copy of
  that string, 8 bytes, compared by address. Activity types, modes, zones
  and link ids are `Sym`. Interned strings are never freed, which is the
  right trade for a vocabulary and the wrong one for unique values, so
  person ids and free text are ordinary strings.
- **Routes** store link ids as 4 byte numbers into a shared table
  (`RouteText::Links`).
- **`StrMap`** holds a few key-value strings in one allocation, for leg and
  route attributes.
- **`Attributes`** is a vector of `(Sym, Value)`: attribute names repeat for
  every person, values do not.
- Reading ends with `shrink_to_fit`, and a household's map is sized for the
  people it holds.

Component sizes now: `Activity` 96 bytes, `Leg` 184, `Location` 40.

The interning tables grow with the number of distinct names, mainly link
ids, at about 135 bytes each. That follows the size of the network, not of
the population.

## 4. Streaming

### 4.1 The idea

Most commands need one household at a time: read it, change it, write it,
forget it. Memory is then flat however large the file is. The pieces:

- `xml::for_each_element` reads a file as a stream of events and builds a
  small tree only for each element asked for (each `person`).
- `read::matsim::stream_matsim_persons` turns each into a `Person`.
- `stream::stream_matsim_households` groups consecutive people with the
  same household id.
- `write::Writer` writes people as they arrive.
- The reports and samplers have forms that take one household at a time:
  `SummaryBuilder`, `BenchmarkSet`, `sample_household`, `NetworkSnapper`.

### 4.2 When streaming is not safe

Grouping consecutive people only works if a household's people are next to
each other. `stream::scan` makes a cheap first pass (ids only, 8 bytes per
run of people) and reports whether that holds.

If it does not, `stream::regroup_households` rewrites the file so that it
does, without holding it:

1. **Pass 1.** Read each person; note the order in which households first
   appear (a hash and a rank per household, about 16 bytes); append the
   person's xml to one of several temporary chunk files, chosen by the
   household's rank. All of a household's people land in the same chunk.
2. **Pass 2.** Load one chunk, group its people by household in order of
   first appearance, append them to the output, delete the chunk; repeat.

Households come out in order of first appearance with people in file
order, which is exactly the order the population would have if read whole.
So the streamed result is the same as the in-memory one. Person records are
copied as xml, not interpreted, so nothing about them changes.

Memory is one chunk. Chunks hold equal numbers of households and the
target size is a setting (`--regroup_chunk_mb`, default 128). Measured on a
scattered file of 1,000,000 people (1.24 GB): 317 MB peak with the default,
86 MB with 32 MB chunks, against 2,605 MB held in memory.

The command line does this automatically (`prepare` in `bin/pam/commands.rs`).
`--in_memory` and `--no_regroup` turn it off. If the same household id
appears in two input files of `combine`, the population is held in memory,
as the result then depends on merging across files.

### 4.2a Regrouping without a table of households

Scattered households are regrouped on disk (`stream::regroup_households`)
in three passes, none of which holds anything for each household:

1. Every person is copied to one of several chunk files, chosen by a hash
   of their household id, with their position in the input. A household's
   people all land in the same chunk.
2. Each chunk is loaded on its own (this is the memory used), its people
   are put together by household, and it is written back as households in
   order of first appearance. A chunk much bigger than its target is first
   split again on a different part of the hash.
3. The chunks are merged, always taking the household that appeared first.

The result is in the order a whole read would give, which matters:
seeded sampling depends on the order households arrive in. The check for
scattered households (`stream::scan`) keeps one 8 byte hash per household,
in memory up to four million and sorted on disk beyond that.

### 4.2b Several threads

Reading (`read::matsim::stream_matsim_persons`) cuts the file into the
text of whole `<person>` elements (`xml::PersonBlocks`), which needs no
parsing: outside comments and CDATA, `</person>` can only be the end tag.
Batches of about 256 KB are parsed on the thread pool and the people are
delivered in file order. Whatever lies outside the people is kept aside
and checked at the end, so a file that is cut short or malformed around
its people is still refused. Writing (`write::Writer::add_owned`) holds
back 128 households at a time and turns them into xml together.

With one thread neither happens: the original element-by-element reader
and writer are used, and they are the reference the threaded path is
tested against (`tests/robustness.rs`). The interning tables take a read
lock for the common case of a string already present, so threads do not
queue for them.

### 4.3 Outputs are complete or absent

`xml::XmlWriter` writes to a temporary name beside the destination and
renames it into place when finished. If a run fails part way, the
temporary file is removed and nothing is left that looks like a result. A
side effect: a file can be rewritten in place while it is being streamed.

## 5. Numbers, randomness and order

**Times** are whole microseconds, so adding and subtracting them is exact.
Multiplying or dividing a duration by a decimal is the one place rounding
is needed; `time.rs` does it with exact fractions, to the nearest
microsecond.

**Totals of weights** (`value::Sum`) add whole numbers exactly and decimals
with a correction for the digits floating point addition drops, so a total
does not drift as a population grows.

**Decimals are written** with the fewest digits that read back as exactly
the same number, always with a decimal point or exponent (`text.rs`).

**Random numbers** (`random.rs`) come from a ChaCha generator. There is no
shared generator: functions take a `&mut Random`, and long-lived objects
(samplers, planners, choice models) own one. Parallel work draws its
random numbers before it splits, so results do not depend on the number
of threads.

**Order.** Households, people and attributes keep the order they were
read in (`IndexMap`), and sets of plan positions are kept sorted, so the
same input always gives the same output.

**Ids** are text. A household id read from a numeric attribute keeps its
type only for writing the attribute back.

## 6. Errors

One error type, `PamError` (`error.rs`, derived with `thiserror`), with a
variant for each kind of failure (`NotFound`, `InvalidValue`,
`InvalidInput`, `OutOfRange`, `Io`, `Xml`, and the plan validation errors)
and a message saying what and where. Library code does not print: warnings
go through the `log` crate, and the command line decides how to show them.

## 7. Other design notes

- **Option structs.** Python keyword arguments became structs with
  defaults: `ReadMatsimOptions`, `WriteMatsimOptions`, `DiaryOptions`,
  `FacilitySamplerOptions`.
- **Closures for behaviour.** Probabilities, filters, utilities and scopes
  that Python takes as functions are closures. Utilities and scopes can
  also be given as text: formulas (`planner/formula.rs`), a small language
  of this crate's own in which a utility reads
  `0.4 * ln(zones.jobs) - 0.05 * od.time(from: person.home.area)`.
  Mistakes in a formula are reported when it is read, by name, and not
  part way through a run. The Python package evaluates Python text with
  `eval`; `planner/expr.rs` still reads that form, into the same tree, so
  that `formula::from_python` (and `pam formula`) can rewrite an existing
  model and the two forms can be shown to give the same numbers.
- **Tables.** `read::Frame` is a column table that infers types as pandas
  does on reading; `table::Table` is a row table that formats as pandas
  does on writing.
- **Threads.** Used in two places only, both with results independent of
  the number of threads: batches of the choice model, and rows of the plan
  distance matrix. The random generators are process-wide and locked.
- **Optional features.** `gpkg` (GeoPackage, bundles SQLite) and
  `geoparquet` (GeoParquet output, parquet input). Without them the
  functions exist and return an error naming the feature.
- **Plots.** The report page (`plot/report.rs`) is one HTML file: the
  numbers are gathered a household at a time, embedded as JSON, and drawn
  by about 300 lines of script in the page (`plot/report.html`), with no
  library and nothing fetched from the internet, so it opens anywhere and
  can be emailed. Single figures are generated as SVG text.

## 8. Tests

| Where | What | How |
| --- | --- | --- |
| unit tests in `src/` | number text, exact durations, random draws, interning, DTDs, expressions | assertions |
| `tests/core.rs` | behaviour of the model | assertions |
| `tests/reference.rs` | every kind of output file | compared with stored copies in `tests/reference`; `PAM_UPDATE_REFERENCE=1` replaces them after an intended change |
| `tests/smoke.rs` | save and load, regrouping, plots, complete-or-absent outputs, streaming against in-memory | assertions and round trips |
| `tests/formats.rs` | GeoPackage and GeoParquet | round trips, and files written by GeoPandas |
| `tests/robustness.rs` | damaged inputs | thousands of seeded broken files; none may crash, and streamed and in-memory runs must agree |

`tools/python_audit` can still compare outputs with the Python package on
random populations. Since version 0.3 it is an audit, not a test: the
differences listed in [CHANGES.md](CHANGES.md) are expected.

## 9. Adding a command

A command is a source, some steps and a sink (`src/pipeline.rs`):

1. Write the operation as a `Step`: a struct with
   `fn apply(&mut self, household, out)` that passes on zero or more
   households. Keep any state the operation needs (a generator, a
   boundary, counters) in the struct.
2. In `src/bin/pam/commands.rs`, open the input with `open(...)` (which
   streams, regroups or holds as the options say) and call
   `write_through(&mut source, &mut [&mut step], ...)`, or `source.for_each`
   with your own sink.
3. Add the arguments in `args.rs` and a line in `main.rs`.

The step then also works in `pam chain` and in a program using the
library, and needs no separate in-memory version.
