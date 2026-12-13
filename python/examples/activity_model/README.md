# An activity based model, in one file of formulas

A whole model built from the parts of `pam_rust`: people with a day each
go in, and the same people with a zone, a mode and a point for everything
they do come out.

| File | What it is |
| --- | --- |
| `model.toml` | The model: every formula and setting. |
| `run.py` | The order of the steps, about a hundred lines. |
| `town.py` | A made-up town to run it on: nine zones, a few hundred people. |

```
python run.py out
```

Every coefficient is made up. The structure is that of a practical
model, and is the point of the example.

## The steps

**1. Work.** Each worker chooses a zone and a mode together, by
multinomial logit. The utility, for mode *m* and destination *d* from
home *h*, is the sum of:

- whether the mode can be used between *h* and *d*, a constant for the
  mode, and shifts in it by who the person is;
- time, with a sensitivity that depends on the person and is scaled by
  household size and by distance: `b(person) * (size/2.3)^a * (distance/20)^c * time`;
- access and waiting time for public transport, scaled by distance the same way;
- for cycling and walking, distance through a Box-Cox curve,
  `(distance^l - 1) / l`, scaled by age;
- the logarithm of cost, weighted by income, and of the household's cars
  for each adult;
- the logarithm of the jobs in the zone, and a price.

The price shares the jobs out. Each pass adds
`ln((jobs wanted + 1) / (workers expected + 1))` to the price of each zone
and mode, with one held at zero. Then the choices are drawn.

**2. Homes.** Each household gets a point in its zone.

**3. Education.** Each pupil goes to the school nearest home of the level
for their age.

**4. Stops.** Home, work and school are now fixed. Each stop between them
(a shop, a visit, business) is drawn among all zones with the weight
`attraction * impedance`. Impedance is `exp` of time, the logarithm of
cost and whether the modes can be used, with coefficients by purpose and
mode; out and back from one place it counts the way out, and on the way
to somewhere else both legs. On foot and by bike it is distance alone.
Attraction is jobs for business and a measure of your own for the rest.
Where that weight rules every zone out, impedance alone is used, then
attraction alone.

**5. Points.** Everything without a point gets one in its zone.

## Using it for a real place

Replace `town.py` with code that reads your zones, travel data, diary and
facilities, and write your own coefficients in `model.toml`. Travel data
that takes long to build can be saved once (`od.save`) and loaded by each
run. With draws by person, as here, a population can be run in parts and
joined; the parts need only share the prices from step 1.
