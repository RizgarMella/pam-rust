# Code review: method, findings and current state

> **This describes version 0.2**, when the aim was to give the same output
> files as the Python package. It is kept as the record of that review.
> From version 0.3 that is no longer the aim, some of the code described
> here has gone, and results differ in the ways listed in
> [CHANGES.md](CHANGES.md).

A review of the whole crate against two questions: does it give the same
answers as the Python package (`cml-pam` 0.4.0), and can a bad input crash
it or corrupt an output? This records how that was tested, what was found
and fixed, and what is still different or untested.

## 1. Summary

- The fixed test fixtures used before this review were too small to show
  several real differences from Python. Random testing found them.
- 14 defects were found and fixed. Five of them changed results: households
  merged wrongly, different activities inferred from diaries, truncated
  files read as complete, wrong sampling when two ids read the same, and
  missing rows in benchmarks.
- After the fixes, a final run on 1,125 fresh random populations gave
  54,660 output files, every one identical to the Python package's, and
  200 command line runs with identical results (section 5). No damaged
  input causes a crash.
- Plan scores differ from Python in the last digit for about 12% of plans
  (relative difference at most 1.4e-14). This is not fixed (section 4).

## 2. Method

Three techniques, in order of how much they found.

**Differential testing against Python.** Generators make random
populations: travel diaries and MATSim plans files, varied on purpose
(empty days, days past midnight, numeric and text ids including 0, every
kind of route, public transport chains, unselected plans, missing weights
and values). Each case goes through the same pipeline in Python and in
Rust, and every output file is compared byte for byte. The pipeline covers
reading with every option, writing, csv tables, OD matrices, benchmarks,
summaries, seeded policies, seeded sampling, cropping, jitter, scoring and
all three diary parsers. The command line tools are compared the same way.
See [ARCHITECTURE.md](ARCHITECTURE.md), section 8, for how to run it.

**Primitive checks against Python.** Functions that imitate Python were
compared with Python directly on many random values: number formatting
(330,000 values), duration arithmetic (240,000 cases) and set iteration
order (28,000 programs).

**Damaged inputs.** The test files are damaged at random (lines removed,
swapped, cut short; values replaced by empty text, `NaN`, `inf`, huge
numbers, impossible times) and everything is run on the result: all
readers, reports, policies, sampling, cropping, save and load, regrouping,
and every command. A panic is a failure. For the commands, the streamed
and in-memory paths must also agree on every such input.

Reading the code found less than these did, but it did find the output
safety problems (items 10 and 11 below), which no comparison with Python
could show.

## 3. Defects found and fixed

### Changed results

**1. Households merged wrongly when ids are numbers including 0.**
Reading MATSim plans by household, the Python package treats a household
id of 0 as "no household" and makes each such person a household named
after their own person id. That name is text, so in Python person "1" and
household number 1 are different households. Here ids were all text, so
the person was merged into household 1. With ids numbered from 0 this
happens to everyone in household 0. *Fix:* households with typed ids are
keyed apart (`core::household_map_key`). Found by differential testing, in
about half of the first 300 random diaries.

**2. Different activities inferred from travel diaries.** The tour based
parser walks each plan using sets of plan positions, and Python's result
depends on the order its sets iterate in, which is not sorted order for
small sets (`{2, 8}` gives 8 then 2). For people at the same zone several
times a day, a different order names activities differently, for example
"work" where Python has "home". 13 of the first 300 random diaries had at
least one person affected. *Fix:* `pyset::PySet` reproduces CPython's set, and
is checked against it.

**3. A truncated plans file was read as a complete, shorter population.**
The xml reader stopped at the end of the data without checking that
elements were closed. A file cut off by a failed copy lost people
silently. An empty file gave an empty population. *Fix:* both are now
errors.

**4. Sampling differed between streaming and in-memory** when two
households had ids that read the same (item 1). Sampling renames
households, so in Python one copy replaces the other; the streamed path
wrote both. *Fix:* the scan detects such ids and the command then holds
the population in memory. Found by comparing the command line tools.

**5. Benchmarks missed rows and printed totals differently.** A mode whose
trips all fell outside every duration or distance band was left out, where
pandas lists its bands as zeros. With no weights at all, totals printed as
`0.0` where pandas prints `0`. *Fix:* both corrected.

### Changed the last digits

**6. Number formatting.** For numbers exactly between two shortest decimal
forms, Python rounds to even and Rust's formatting did not: about 1 float
in 2,700, wrong in the final digit. *Fix:* `pyfmt::float_str`.

**7. Duration arithmetic.** Multiplying or dividing a duration by a
decimal, or building one from decimal minutes, was a microsecond off in up
to 1 case in 300, because Python does this with exact fractions. *Fix:*
exact integer arithmetic in `time.rs`.

**8. Sums of weights.** Python 3.12 and later, and pandas, add decimals
with a correction for lost digits. Plain addition differed in the last
digit of weighted totals. *Fix:* `Num::sum` and the benchmark totals use
the same methods.

### Wrong output in corner cases

**9. Small formatting differences.** An empty table was written with a
header of `""""""` instead of `""`. A coordinate between -1 and 0 was
written as `-0.0` instead of `0.0`. OD matrices by mode were not written
for modes whose legs have no zones (Python writes them empty). *Fix:* all
three corrected.

### Safety of outputs and inputs

**10. A failed run left a partial output that looked complete.** Streamed
commands wrote straight to the destination, so an error half way left a
valid-looking file with half the population. For the same reason, giving
the same path as input and output destroyed the input. *Fix:* outputs are
written under a temporary name and moved into place only when complete.

**11. Errors finishing a gzip file were ignored**, so a full disk could
leave a corrupt `.gz` with no error. *Fix:* the compressed stream is
finished explicitly and failures are reported.

**12. Panics on malformed plans.** Removing or moving an activity in a
plan that does not alternate activities and legs (as a damaged file can
produce) indexed out of range. *Fix:* the editing functions check the plan
first and return an error. Comparisons of coordinates no longer panic on
`NaN`.

**13. Non-finite coordinates were accepted** (`x="NaN"`, `x="inf"`) and
flowed into later geometry. Python rejects them. *Fix:* an error.

**14. A sample size of zero** gave a weight of the largest possible
integer instead of an error. *Fix:* sample sizes must be positive.

### Performance defect

Comparing two populations for equality took time proportional to the
square of the number of households, as the Python algorithm does: over 10
minutes for 45,000 households. It now takes under a second with the same
result.

## 4. Known differences that remain

These are deliberate or unresolved. The README has the full list; the ones
that matter for results:

- **Plan scores, last digit.** Python sums score components with its
  corrected sum, and the correction behaves differently for whole numbers
  than for decimals. Reproducing that needs every scoring parameter to
  remember whether it was written as a whole number. Not done. Measured on
  5,553 plans: 678 differ in the last digit or two, by at most 1.4e-14
  relative.
- **Where Python fails, this does not always fail.** Python raises on a
  population with no trips at all (benchmarks, OD by mode), on merging
  public transport legs without locations or distances, and on snapping to
  a boundary in most random cases. This port returns a result in those
  cases. They were not compared, because there is nothing to compare with.
- **Reprojected coordinates** differ from Python's by about 1e-7 degrees.
- **Versions.** The comparisons were made against Python 3.13 and pandas
  2.3. The set order, the corrected sum and some pandas formatting are
  version dependent: an older Python (before 3.12) gives different last
  digits in weighted sums from the same package.
- **Seeded sampling gives everyone the same draw**, in both
  implementations. It is a property of the Python package, kept for
  parity, and makes a seeded 10% sample either empty or complete.
- **Household id 0 means "no household"**, in both. Kept for parity.
  Number households from 1.
- **Coordinates are cut to whole numbers on reading**, in both. Do not
  read plans in degrees.

## 5. What was compared

Final run, on cases not used while fixing (counts are output files):

| Test | Cases | Identical | Different |
| --- | --- | --- | --- |
| travel diaries, library | 600 | 28,867 files | 0 |
| MATSim plans, library | 500 | 25,793 files | 0 |
| command line tools, 8 commands each | 25 | 200 runs | 0 |

A file is only compared where both implementations produced it. Python
failed on 850 steps where this port returned a result (section 4), and
both failed in the same way on 1,409 steps, mostly writing MATSim xml
after a policy has left an activity without a location, and summarising a
population in which someone has no weight.

Earlier runs during the review, after the fixes then in place:

| Run | Cases | Files identical | Files different |
| --- | --- | --- | --- |
| diaries | 500 | 21,575 | 0 |
| diaries | 1,000 | 43,144 | 0 |
| diaries, with scoring and the from-to parser | 400 | 19,255 | 0 |
| plans | 300 | 15,516 | 0 |
| plans | 800 | 41,397 | 0 |

Robustness: 8,000 rounds of damaged input per reader with no panic, and
200 damaged or degenerate files through every command with the streamed
and in-memory paths in agreement.

## 6. Not covered by the differential tests

Compared with Python only on the fixed fixtures in `tests/parity.rs`, not
on random inputs:

- location and mode choice, discretionary trips, IPF, clustering, encoders
- facility, tour, geometry and attribute samplers
- grid search and random rescheduling
- version 11 plans, vehicles and electric vehicles
- point locations from a diary (`include_loc`)

Not compared with Python at all:

- plots and the travel map (looked at, not measured)
- save and load, regrouping, DTD validation (tested for their own
  correctness, having no Python counterpart)
- spectral clustering (an independent implementation)
- GeoPackage and GeoParquet (checked with GeoPandas instead)

Extending the random generators to the first list is the natural next
step. Given that random testing found five result-changing defects in the
parts it did cover, the parts it did not cover should be treated as less
certain.

## 7. Refactoring done

- Household identity (id plus kind of id) is computed in one place and
  used by the reader, the streaming grouper, the scan and the regrouper.
- Plan editing returns errors instead of asserting.
- xml output goes through one writer with atomic replacement.
- Snapping to a network is a reusable `NetworkSnapper`, shared by the
  streamed and in-memory paths.
- Automatic lint fixes applied across the crate.

A later readability pass, which changed no behaviour (the tests, the
comparison with Python on the 1,100 saved random populations, and a
comparison of every command's output before and after all gave identical
results):

- The two largest files were split into folders: `core` into population,
  household, person and travel records; `activity` into activity, leg,
  route, component and a `plan` folder (trips, validation, inference,
  editing).
- The command line program was split into its arguments, one function per
  command, and a short dispatcher (it was one 332-line function).
- The longest functions were broken into named steps: the travel diary
  loader and population builder, the MATSim plan parser, the diary csv
  writer, the GeoPackage and GeoParquet writers, the xml element reader,
  the facility sampler constructor, the regrouper (now visibly two
  passes), and activity inference (three copies of one step became one).
- The linter reports no warnings, and the code is formatted by `rustfmt`
  with the settings in `rustfmt.toml`.
- Every public item has a doc comment, and the compiler now warns if one
  is added without.

## 8. Documentation state

- [GUIDE.md](GUIDE.md): the subject matter.
- [ARCHITECTURE.md](ARCHITECTURE.md): the design.
- Doc comments: 814 public items had none at the start of the review;
  all are now documented (`cargo doc --open` shows them as a reference).
