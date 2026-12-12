# Subject guide: what the code models and why

This guide explains the ideas behind PAM (the Population Activity Modeller)
and points to where each one lives in the code. It assumes no knowledge of
the code base. For how the code is built, see [ARCHITECTURE.md](ARCHITECTURE.md);
for what the review found, see [REVIEW.md](REVIEW.md).

## 1. What this is for

Transport models used to describe travel as trips: so many journeys from
zone A to zone B by car. Activity based models describe people instead. Each
person has a day made of activities (home, work, shop) joined by journeys,
and travel exists because people need to get from one activity to the next.

PAM builds, changes and reports on such populations. Typical uses:

- turn a travel survey into a synthetic population of daily plans;
- change a population to represent a scenario, for example a share of
  people working from home;
- prepare, sample or crop populations for an agent based simulation
  ([MATSim](https://www.matsim.org));
- compare populations before and after a change.

## 2. The model of a population

Everything is built from six things (`src/core/`, `src/activity/`).

| Thing | What it is | In code |
| --- | --- | --- |
| Population | all households | `Population` |
| Household | people who live together | `Household` |
| Person | one agent, with attributes such as age | `Person` |
| Plan | one person's day | `Plan` |
| Activity | being somewhere doing something, between two times | `Activity` |
| Leg | travelling between two activities by one mode | `Leg` |

A plan is a sequence that starts and ends with an activity and alternates
between activities and legs:

```
home 00:00-08:00 | car 08:00-08:30 | work 08:30-17:00 | car 17:00-17:30 | home 17:30-24:00
```

Three rules make a plan valid (`Plan::validate`):

1. **Sequence**: activity, leg, activity, ... ending with an activity.
2. **Times**: each component starts when the one before ends; the day starts
   at 00:00 and, by convention, ends at 24:00.
3. **Locations**: a leg starts where the activity before it is, and ends
   where the next one is.

A trip that needs several vehicles is several legs joined by short `pt
interaction` activities (walk to the stop, bus, walk from the stop). A
"trip" in a report is the whole chain between two real activities.

### Where things are

A location (`src/location.rs`) can be described three ways, and often by
more than one at once:

- `area`: a zone name. Coarse; enough for trip tables.
- `loc`: a point with x and y coordinates. Needed for maps and simulation.
- `link`: the id of a road network link. Needed by MATSim.

### Weights

A survey interviews a sample. Each surveyed person stands for many real
people, and that number is their weight, called `freq` throughout.

- A leg, a person and a household can each carry a weight.
- If a person has no weight of their own, the average weight of their legs
  is used. If a household has none, the average of its people is used.
- Reports multiply by weight: 3 surveyed car trips with weight 10 are 30
  trips.

A population read with a "sample size" of 0.1 gives everyone a weight of 10.

### Unselected plans

MATSim keeps several candidate plans per person and marks one as selected.
PAM works on the selected plan. The others are dropped unless asked for
(`keep_non_selected`), in which case they are carried along untouched.

## 3. Where populations come from

### 3.1 Travel diaries

A travel survey gives three tables (`src/read/diary.rs`):

- **trips**: one row per journey, with person and household ids, sequence
  number, origin and destination zones, purpose, mode, start and end time
  (minutes from midnight) and weight;
- **persons**: one row per person with their attributes;
- **households**: one row per household with its attributes.

A diary records journeys, not activities, so the activities have to be
inferred. There are three ways:

**Tour based (the default).** The purpose of a journey says what happens at
its destination. The first job is to find home: the activities at the
household's home zone. Then the plan is filled in outwards from each home
activity, forwards first, because that is how a diary is completed. Each
activity gets the purpose of the journey that arrives at it; places already
named keep their name when visited again; whatever is still unnamed is
filled in backwards (`Plan::infer_activities_from_tour_purpose`).

Why this matters: a survey often records the return journey's purpose as
"home" but the outward journey's as "work". A naive reading would label the
first activity of the day by the first journey's purpose and get it wrong.

**Trip based.** Simpler: assume the day starts at home, and that each
journey's purpose names its destination activity. Wrong for people who
start the day elsewhere.

**From-to.** Used when the survey records both the activity left and the
activity reached for each journey (`oact`, `dact`). Nothing is inferred.

People with no journeys are given a day at home.

### 3.2 MATSim plans

MATSim's population file lists people, each with attributes and one or more
plans (`src/read/matsim.rs`). Version 12 files carry attributes inside each
person; version 11 files keep them in a separate attributes file.

Things to know when reading them:

- **Times.** An activity records when it ends; a leg records how long it
  takes. Start times are worked out by walking through the plan.
- **Routes.** A leg may carry a route: a list of network links for a car, a
  description of the service for public transport, or just a distance.
- **Public transport chains** can be merged into single trips
  (`simplify_pt_trips`), keeping the main mode.
- **Days longer than 24 hours** are cut at midnight by default (`crop`).
- **Households** are not a MATSim idea. They are rebuilt from a person
  attribute you name (`household_key`, usually `hid`). A person without it
  becomes a household of one named after themselves.

### 3.3 Synthesis

When there is no survey for the place you are modelling, a population can
be made to fit known totals (`src/planner/ipf.rs`). Iterative proportional
fitting takes a seed population and zone totals for each attribute (so many
men and women, so many in each age band) and finds weights for every
combination of attributes that reproduce all the totals at once. People are
then drawn from the seed in those proportions and placed in each zone.

`src/samplers/attributes.rs` covers the simpler case of drawing attributes
from a joint distribution.

## 4. Giving plans real places

A diary gives zones. Simulation needs points. Samplers turn one into the
other (`src/samplers/spatial.rs`, `src/samplers/facility.rs`).

- **Random point**: any point inside the zone. Quick, and puts homes in
  lakes.
- **Facility**: a point chosen from real facilities of the right kind in
  the zone, so that work happens at workplaces and shopping at shops. The
  sampler first finds which facilities lie in which zone (a spatial join,
  the slow step, which can be saved and reloaded).
- **Weighted facility**: as above, but larger facilities (by floor space,
  say) are chosen more often. It can also respect how far someone could
  plausibly have travelled given the journey's mode and duration, and how
  far a facility is from public transport.

`Population::sample_locs` applies a sampler to every activity. Within a
household, long term activities (home, work, education) of the same type in
the same zone share one location, so that everyone lives in the same place.

Points can then be attached to the nearest road link
(`src/operations/snap.rs`), which MATSim needs.

## 5. Changing a population

### 5.1 Policies

A policy says: for these people, with this probability, change their plans
in this way (`src/policy`). It has three parts.

- **Who it is decided for.** A household policy makes one decision per
  household, a person policy one per person, an activity policy one per
  activity. This matters: "30% of households quarantine" and "30% of people
  stay home" produce different populations.
- **How likely.** A single probability, or one that depends on the person
  (older people more likely), or on the activity. An attribute filter can
  restrict the policy to some people.
- **What happens.** The modifier: remove activities of some types, move a
  tour's activities to home, remove an activity one household member shares
  with another.

When an activity is removed, the hole has to be closed
(`Plan::fill_plan`). The rules, in order:

- if nothing is left, the person stays at home all day;
- if the activities either side are the same activity at the same place
  (home, shop, home with the shop removed), they are merged into one;
- otherwise the two are joined by a single leg, and the time freed is
  given to the last home activity of the day (the person gets home earlier
  or leaves later). A plan with no home activity left becomes a day at home.

The built-in policies:

| Policy | Effect |
| --- | --- |
| `HouseholdQuarantined` | everyone in a chosen household stays home |
| `PersonStayAtHome` | a chosen person stays home |
| `RemoveHouseholdActivities` | remove activity types for whole households |
| `RemovePersonActivities` | remove activity types for chosen people |
| `RemoveIndividualActivities` | decide separately for each activity |
| `MovePersonActivitiesToHome` | activities happen at home instead (working from home) |
| `ReduceSharedHouseholdActivities` | a shared errand is done by one member only |

### 5.2 Sampling

To make a 10% population from a full one, or the reverse
(`src/samplers/population.rs`). Each household is copied a number of times
equal to its weight times the sample size. A fractional result is settled
at random: 2.3 becomes 2 seventy percent of the time and 3 otherwise.
Copies get new ids and a weight of 1 divided by the sample size.

Weights are exact: a 30% sample gives each copy a weight of 3.33…, so the
sample still stands for the whole population. Give a seed for a sample
that can be repeated.

### 5.3 Jitter

Survey times cluster on the hour. `apply_jitter_to_plan`
(`src/samplers/time.rs`) moves activity durations at random within a limit
while keeping journey times and the order of the day.

### 5.4 Cropping to a study area

A regional population contains travel that never touches your study area
(`src/operations/cropping.rs`). Cropping keeps the activities at either end
of every leg that touches the area, and drops movement that is wholly
outside it. New legs join the activities that remain, times are stretched
to fill the day, and outside activities can be renamed "external" and moved
to the point where their leg crosses the boundary. People with nothing left
inside are dropped.

### 5.5 Combining

Populations built separately (residents, freight, visitors) are joined
into one (`src/operations/combine.rs`). Ids are assumed not to clash; if
two households share an id, the later one replaces the earlier.

### 5.6 A whole scenario in one file

The steps above are usually used together: crop to the study area, apply
a policy or two, sample down, write the result and report on it. A run
file says all of that in one place and `pam run` carries it out in one
pass over the population:

```toml
seed = 1234

[input]
path = "plans.xml"

[[step]]
kind = "policy"
policy = "remove_person_activities"   # working from home
activities = ["work"]
probability = 0.3
where = { employment = "office" }

[[step]]
kind = "sample"
size = 0.1

[output]
path = "scenario.xml.gz"

[report]
summary = "summary.txt"
benchmarks = "benchmarks"
```

Keep the run file with the outputs: it is the record of how they were
made, and with its seed it makes them again.

### 5.7 Check before you run

`pam check plans.xml` reads a population once and says what is wrong with
it and what is worth knowing. Run it on anything you did not make
yourself. The problems it looks for are the ones that silently distort
results: two people with the same id (one replaces the other), plans that
are not a chain of activities and legs, activities with nowhere to be,
people with no weight.

## 6. Scoring a plan

MATSim judges a plan by a score: time spent on activities is good, time
spent travelling is bad (`src/scoring.rs`). This is the Charypar-Nagel
utility function.

**Activities.** Each activity type has a typical duration. Doing it for
about that long scores well; the score grows with the logarithm of the
duration, so the first hour of work is worth more than the ninth:

```
score = performing x typical x ( ln(duration / typical) + 1 )
```

Very short activities are penalised by a straight line instead. Only time
inside opening hours counts. There are penalties for waiting before
opening, arriving late, leaving early and staying too short a time.

**Legs.** Each mode has a constant (the bother of using it at all), a cost
per hour and a cost per kilometre, with money converted to utility by the
"marginal utility of money". Changing between public transport services
costs extra, as does waiting for one.

**Per day.** Using a mode at all on a day can carry a fixed cost, such as
owning a car.

Different groups of people (subpopulations) can have different parameters.

### Improving a plan

Given a scorer, a plan can be rescheduled to score better
(`src/optimise`): either by trying every arrangement of activity start
times on a grid, or by random changes kept when they improve. These are
teaching examples rather than production optimisers.

## 7. Choosing where and how

`src/planner/choice_location.rs` chooses a destination zone and a mode for
activities, the classic discrete choice model.

- **Alternatives**: every combination of destination zone and mode.
- **Utility**: a number for each alternative, built from travel times
  between zones (the OD data, `src/planner/od.rs`), what each zone offers
  (`src/planner/zones.rs`: jobs, school places) and the person's own
  attributes.
- **Probability**: the multinomial logit formula turns utilities into
  probabilities; an alternative with a utility 1 higher is about 2.7 times
  as likely.
- **Choice**: one alternative is drawn at random with those probabilities.
- **Scope**: which activities the model applies to, such as work only.

Summing the probabilities gives the expected number choosing each
alternative, which is what you compare with observed totals.

Utilities and scopes are written as formulas. This one gives two modes
(car, then bus) a utility in every zone: bus starts 1 lower, people in
the "poor" subpopulation lean 2 towards bus, each minute of travel costs
0.05 by car and 0.07 by bus, and zones with more jobs attract more.

```text
[0, -1] + [0, 2] * (person.subpopulation == "poor")
    - [0.05, 0.07] * od.time(from: person.home.area)
    + 0.4 * ln(zones.jobs)
```

with the scope `activity.type == "work"`. A list has one value for each
mode and a zones column one for each zone, so the result is a table of
zones by modes. `src/planner/formula.rs` lists everything a formula can
use; `pam formula` rewrites expressions written for the Python package.

The travel data is held one measure and mode at a time, in the form it is
given in: in full (a travel time: a value for each origin and
destination), or by destination (a total or a price at each destination:
one value whatever the origin, which takes one row). A measure the model
does not read need not be given at all, and the model says before it
starts if one it does read is missing. The form is always the caller's
statement and never a guess from the values, so the memory a model takes
does not change when a matrix that was empty is filled.

Two further forms hold a matrix in less memory (`src/planner/matrix.rs`).
Both are read exactly as a matrix in full is, and both are chosen by the
caller for a matrix, never worked out.

- **Hierarchical**, for a matrix that varies smoothly between places, such
  as a travel time. It is given in full, with where each zone is and a
  tolerance, and every value read back is within that tolerance of the one
  given. Zones are grouped by where they are into a tree; the part of the
  matrix between two groups that are well apart is held as the product of
  two thin matrices, and the parts between nearby groups are split further.
  How much it saves depends on the tolerance and on the matrix: a loose
  tolerance on a smooth matrix saves most, a tolerance of zero is exact and
  saves little, and a matrix with noise in it that is larger than the
  tolerance is held correctly and saves nothing. Reading a row takes more
  work than from a matrix in full, because the row is worked out.
- **Coded**, for a matrix with few different values, such as a yes or no.
  It is exact and takes 1 to 16 bits for each origin and destination.

The utilities of every person for every alternative make a large table. For
big populations the model can be run in batches of home zones, keeping only
the choices and totals (`ChoiceModel::set_batching`).

Shorter errands between two fixed activities (the stop at a shop on the way
home) are placed by a separate rule that prefers small detours
(`DiscretionaryTrips`).

## 8. Tours

Goods vehicles do rounds rather than commutes. `src/samplers/tour.rs`
builds them: for a given number of stops, draw a zone for each (optionally only
zones within a travel time of the depot), order the stops into a sensible
route with a nearest-neighbour rule, and write the day as a plan with
travel times from distance and speed. `ValidateTourOD` compares where the
generated stops fall with the densities they were drawn from.

## 9. Looking at a population

| Output | What it shows | Where |
| --- | --- | --- |
| Summary | counts of households, people, activities and legs; attributes; activity and mode totals | `report/summary.rs` |
| Benchmarks | weighted trips by mode, distance band, duration band, departure hour and purpose | `report/benchmarks.rs` |
| OD matrices | journeys from each zone to each zone, optionally by mode, purpose, time or person attribute | `write/matrices.rs` |
| Tables | households, people, legs and activities as csv, and as map layers where there are points | `write/diary.rs` |
| Report page | interactive charts of the day, of travel and of a sample of plans, as one HTML file | `plot/report.rs` |
| Plan plots | a person's or household's day as bars | `plot/plans.rs` |
| Time plots | how many are doing what, or travelling how, through the day | `plot/stats.rs` |
| Travel map | every leg on a map, coloured by mode or purpose | `plot/extra.rs` |
| Text plans | plans drawn in the terminal | `report/stringify.rs` |

**Benchmarks** are the usual check of a model: do the modelled mode shares,
trip lengths and departure times match the survey? They are computed from
trips (public transport chains merged), and weighted.

### Comparing plans with each other

`src/planner/clustering.rs` groups people with similar days. Each plan is
written as a string with one letter per minute (hhhhhh...tttwwww...), the
difference between two plans is the edit distance between their strings,
and plans are clustered on those distances. The result is a handful of
typical days: the 9 to 5 commuter, the school run, the day at home.

`src/array` and `src/planner/encoder.rs` turn plans into tables of numbers,
and back, for use with machine learning.

## 10. Glossary

| Term | Meaning |
| --- | --- |
| Activity | a stay at one place for one purpose |
| Area, zone | a named region used for trip tables |
| Benchmark | a table of weighted trips used to compare populations |
| Closed plan | a plan that starts and ends with the same activity at the same place |
| Facility | a real place where an activity can happen |
| freq | weight: how many real people or trips one record stands for |
| hid, pid | household and person identifiers |
| IPF | iterative proportional fitting: weights that match several totals at once |
| Leg | travel by one mode between two activities |
| Link | a segment of the road network |
| MATSim | the agent based transport simulation these files feed |
| MNL | multinomial logit, the formula from utilities to probabilities |
| OD | origin-destination: a table by zone of origin and zone of destination |
| pt interaction | the short stop between legs of a public transport trip |
| Skim | a table of travel time or cost between zones |
| Subpopulation | a group of people sharing scoring parameters |
| Tour | a chain of activities that starts and ends at home |
| Trip | all the legs between two real activities |
