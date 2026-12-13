# Building a model

How to put a model of where people go, and how, together from the parts
of this library. [GUIDE.md](GUIDE.md) explains the subject; this is the
manual. The examples are Python (`import pam_rust as pam`); every part is
also in the Rust library under the name given in each section, and
[python/examples/activity_model](../python/examples/activity_model) is a
whole model, written as one file of formulas and a short runner.

## 1. The shape of a model

A model starts from people with a day each (a diary: home, work, a shop,
home) and decides the things the diary does not say:

| Question | Part | Section |
| --- | --- | --- |
| Which zone is the main activity in, and by what mode? | `ChoiceMNL` | 5 |
| How are limited places (jobs) shared out? | `ChoiceMNL.balance` | 6 |
| Which is the nearest place of the right kind (a school)? | `Places` | 7 |
| Where are the stops between fixed places? | `StopChoice` | 8 |
| Which point within a zone? | `FacilitySampler` | 9 |

None of these has a model built in. Each takes formulas, which are the
model, and data, which is yours. The order of steps, and what feeds what,
is ordinary code or a file you read: nothing here needs a framework.

## 2. A population

```python
population = pam.Population.from_tables(trips, people=people, columns=True)
```

`trips` is a travel diary as a dict of column to list: `pid`, `hid`,
`seq`, `hzone`, `ozone`, `dzone`, `purp`, `mode`, `tst`, `tet` (minutes)
and `freq`. `people` has `pid`, `hid` and any other columns, which become
the attributes formulas read. `add_tables` adds more, so a large
population can be given in parts. `pam.read(path)` reads one from a file.

With `columns=True` the population is held as columns and takes a tenth
of the memory or less; everything works the same on both forms.

Python sees three tables, never an object for each person:

```python
kind, data, categories = population.columns("activities", ["zone"])["zone"]
population.set_columns("activities", {"x": xs, "y": ys}, rows=which)
```

Numbers come as bytes of 64 bit values (`numpy.frombuffer`, or `array`
from the standard library), text as 32 bit codes into a list, -1 for
missing. The docstrings of `columns` and `set_columns` list every column.
This is the way to apply a rule of your own that no part here covers.

## 3. Travel data

```python
od = pam.OD(["time", "cost", "price"], zones, zones, ["car", "bus"])
od.set_matrix("time", "car", data)             # in full: origins by destinations
od.set_by_destination("price", "car", data)    # one value for each destination
od.set_hierarchical("time", "bus", data, 0.01, xy)   # within 0.01 of what was given
od.set_coded("cost", "bus", data)              # exact, for few different values
```

A measure is anything with a value between zones by mode: a time, a
cost, whether a mode can be used, a price that balancing moves, the pull
of a destination. Each measure and mode is held in the form it is given
in, and one that was never given is an error to read, not a zero. The
four forms read identically; they differ in memory (see GUIDE.md, 7).

Prepared travel data can be kept and read back as it was held, which
takes seconds where building it takes minutes:

```python
od.save("travel.pamod", built_from="times of 2026, within 0.01")
od = pam.OD.load("travel.pamod")
pam.OD.built_from("travel.pamod")      # check a file is the one you mean
```

`od.row`, `od.column`, `od.get` and `od.set` read and change values
without the matrix leaving Rust. (Rust: `planner::od::OD`.)

## 4. Formulas

A formula is arithmetic over what is known when something is decided.

| Written | Meaning |
| --- | --- |
| `person.age`, `person["age band"]` | an attribute of the person |
| `person.home.area`, `household.cars` | home location; household attributes |
| `activity.type`, `activity.location.area` | the activity being decided |
| `zones.jobs` | a column of the zones table: a value for each zone |
| `od.time(from: a)`, `od.time(to: b, by: "car")` | travel data; what is left out is "every one" |
| `mode` | the mode, where one is fixed |
| `[0, -1, 2]` | a value for each mode |

Operators `+ - * / % ^`, comparisons, `in`, `and or not`; functions `ln
exp sqrt abs min max if default has` and more. A comparison is 1 or 0 in
arithmetic, so `[0, 2] * (person.income == "low")` adds 2 to the second
mode for people on a low income. A missing attribute is an error, never a
quiet zero; `default(person.age, 0)` says what to use instead.

The full list is in `src/planner/formula.rs`. `pam.formula(text)`
rewrites an expression written for the Python package PAM, and
`pam.measures(text)` lists the travel data a formula reads.

## 5. Choosing a zone and a mode

```python
model = pam.ChoiceMNL(population, od, zone_names=zones, zones={"jobs": jobs})
model.configure(utility, 'activity.type == "work"')
model.set_seed(1)
model.set_draws_by_person()
model.set_batching(256, workers=8)
model.apply(population)
```

The utility formula gives a number for every zone and mode; the scope
formula says which activities are decided. Probabilities are multinomial
logit, one alternative is drawn, and the activity takes the zone and the
trips of its chain take the mode (`apply_location`, `apply_mode` and
`apply_mode_to` change what is applied).

- `set_draws_by_person`: each person's random number depends only on the
  seed and on who they are, not on who else is modelled. Run a part of a
  population and each person chooses as they would in the whole.
- `set_batching`: work through home zones in batches on several threads,
  keeping totals and choices only. Results do not depend on the batch
  size or the number of threads.
- `expected_totals(population)`: the sum of probabilities for each
  alternative, to compare with counts. `selections` gives the choices.
- `set_od(od)` gives the model changed travel data; choices are drawn
  again.

(Rust: `planner::choice_location::ChoiceModel`.)

## 6. Sharing out limited places

Jobs are limited: if a zone attracts more workers than it has jobs, a
price there has to rise. Put a measure in the utility as a price, and:

```python
passes = model.balance(population, "price", targets, passes=5,
                       weight=1.0, offset=1.0, fixed=(zones[0], "car"))
model.apply(population)
```

Each pass adds `ln((wanted + offset) / (expected + offset))` to the price
of each destination and mode. `weight` scales expected totals (one over
the share, for a sample). `fixed` holds one price at zero, since only
differences between prices matter. Each pass reports what was expected
before it and the most any price moved; `model.od()` has the prices, and
`od.save` keeps them for runs that use them without balancing again.

## 7. The nearest place

```python
schools = pam.Places(kinds, x, y, zones=school_zones)
schools.assign(population, 'activity.type == "education"',
               'if(person.age < 11, "primary", "secondary")')
```

Each activity in scope goes to the nearest place, to the person's home
point, of the kind the second formula gives. A person with no home point,
or a kind with no place, is an error naming the person. (Rust:
`planner::nearest`.)

## 8. Stops between fixed places

Home, work and school are fixed first (the anchors; `set_anchors`
changes the list). Between them are stops, and where a stop is depends on
where the person comes from and is going.

```python
stops = pam.StopChoice(od)
stops.rule('activity.type == "shop" and mode == "car"', [
    "od.pull(from: previous.location.area, by: mode)"
    " * exp(-0.02 * od.time(from: previous.location.area, by: mode)"
    "       - 0.02 * od.time(to: anchor.location.area, by: last_mode))",
    "exp(-0.02 * od.time(from: previous.location.area, by: mode))",
])
stops.rule("true", ["od.pull(from: previous.location.area, by: mode)"])
report = stops.apply(population, seed=1, by_person=True)
```

A rule is a condition and a list of weights, each a number for every
zone. For each stop the first rule whose condition holds is used, and the
zone is drawn with the first weight that is above zero somewhere: the
list is the model's own statement of what to fall back on. If no weight
is, every zone is equally likely, and the report says how often that and
each fallback happened. A stop no rule is for is an error.

These formulas can also name `start` (the activity the chain starts at),
`previous` (the activity the person comes from: that one, or the stop
just placed), `anchor` (where the chain
ends), `mode` (to the stop), `last_mode` (into the anchor) and `stop_number` (1
for the first stop of a chain). Stops along a chain are placed in order. (Rust: `planner::stops`.)

With `by_person=True`, `workers=8` uses eight threads and gives exactly
what one gives. Draws taken in population order cannot be shared out, so
without `by_person` more than one worker is refused.

## 9. Points within zones

```python
sampler = pam.FacilitySampler("facilities.geojson", "zones.geojson", zone_id_field="zone", seed=1)
population.sample_locations(sampler, location_override=False)
```

Facilities are points with an activity type; each activity gets a point
of its type in its zone, a household one home point, and with
`location_override=False` an activity that has a point keeps it.
`sampler.sample_many` draws points for lists of zones and types, for a
step of your own.

## 10. Writing, and repeatable runs

```python
population.write("plans.xml.gz")
population.write_tables("tables", geojson=False)
```

Every random step takes a seed. With draws by person in the choice and
stop models, the same seed gives the same person the same choices in any
run that gives them the same inputs, whatever else is in the run: a
population can be modelled in parts, on separate machines, and joined.
What the parts must share is anything worked out over everyone, which
here is only the prices of section 6.

## 11. Runs on files

For changes to a population that need no model (crop to an area, sample,
apply a policy, convert, report), `pam.run("run.toml")` and the `pam`
command stream a population of any size through a list of steps in a few
megabytes. See the README and `src/runfile.rs`.

## 12. Checking a model

- `pam.measures(formula)` and `model.measures()`: what data a model reads.
- `model.utilities(population)`: every utility, for small cases.
- `expected_totals` against counts, and the passes `balance` reports.
- The report of `StopChoice.apply`: stops by rule and by fallback.
- `pam.check(path)`, `pam.summary(path)`, `pam.plots(path, "report.html")`
  on what was written.
