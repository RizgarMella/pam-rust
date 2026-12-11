"""Run cml-pam over generated cases; see gen_cases.py and examples/differential.rs.

    python run_python.py CASES_DIR OUT_DIR
"""
import contextlib, io, json, logging, os, random, sys, traceback, warnings
warnings.filterwarnings("ignore")
logging.disable(logging.CRITICAL)
from shapely.geometry import Point, Polygon
from pam import read, write
from pam.policy import RemovePersonActivities, HouseholdQuarantined, MovePersonActivitiesToHome, apply_policies
from pam.report.benchmarks import benchmarks
from pam.report.summary import print_summary
from pam.samplers import population as popsampler
from pam.samplers.time import apply_jitter_to_plan
from pam.operations.cropping import simplify_population
from datetime import timedelta

class GridSampler:
    base = {"a": (1000.0, 1000.0), "b": (5000.0, 1500.5), "c": (9000.25, 7000.0)}
    def __init__(self): self.n = 0
    def sample(self, area, act, **kw):
        self.n += 1
        x, y = self.base.get(area, self.base["c"])
        return Point(x + 10 * len(act) + self.n, y + self.n * 3)

from pam.scoring import CharyparNagelPlanScorer
CFG = {"default": {"mUM": 10, "utilityOfLineSwitch": -1, "performing": 6, "waiting": -1, "waitingPt": -1, "lateArrival": -18, "earlyDeparture": -10,
  "work": {"typicalDuration": "08:00:00", "openingTime": "08:30:00", "closingTime": "17:00:00", "latestStartTime": "09:00:00", "earliestEndTime": "16:15:00", "minimalDuration": "01:00:00"},
  "home": {"typicalDuration": "12:00:00", "minimalDuration": "05:00:00"},
  "shop": {"typicalDuration": "00:30:00", "openingTime": "06:00:00", "closingTime": "20:00:00"},
  "education": {"typicalDuration": "06:00:00", "openingTime": "08:00:00"}, "leisure": {"typicalDuration": "01:00:00"},
  "visit": {"typicalDuration": "02:00:00"}, "escort": {"typicalDuration": "00:10:00"}, "other": {"typicalDuration": "01:00:00"}, "external": {"typicalDuration": "04:00:00"},
  "car": {"constant": -10, "dailyMonetaryConstant": -1, "dailyUtilityConstant": -1, "marginalUtilityOfDistance": -0.001, "marginalUtilityOfTravelling": -1, "monetaryDistanceRate": -0.0001},
  "walk": {"constant": -2, "marginalUtilityOfTravelling": -3}, "bus": {"marginalUtilityOfTravelling": -2, "constant": -1},
  "train": {"marginalUtilityOfTravelling": -1.5, "constant": -0.5, "monetaryDistanceRate": -0.0002}, "pt": {"marginalUtilityOfTravelling": -1.5}, "bike": {}}}
SCORER = CharyparNagelPlanScorer(CFG)
BOUNDARY = Polygon([(0, 0), (6000, 0), (6000, 4000), (0, 4000)])
cases, out = sys.argv[1], sys.argv[2]
for name in sorted(os.listdir(cases)):
    c, o = os.path.join(cases, name), os.path.join(out, name)
    os.makedirs(o, exist_ok=True)
    opt = json.load(open(os.path.join(c, "options.json")))
    def step(tag, fn):
        try:
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                return fn()
        except BaseException as e:
            open(os.path.join(o, tag + ".error"), "w").write(type(e).__name__ + ": " + str(e)[:300])
            return None
    def load():
        return read.load_travel_diary(os.path.join(c, "trips.csv"), os.path.join(c, "persons.csv"), os.path.join(c, "hhs.csv"), tour_based=opt["tour_based"])
    pop = step("load", load)
    if pop is None: continue
    step("csv", lambda: pop.to_csv(os.path.join(o, "csv"), geospatial_format=None))
    if step("locs", lambda: pop.sample_locs(GridSampler()) or True) is None: continue
    step("plans", lambda: write.write_matsim(pop, os.path.join(o, "plans.xml"), comment="c"))
    step("located_csv", lambda: pop.to_csv(os.path.join(o, "located_csv"), geospatial_format=None))
    step("od", lambda: write.write_od_matrices(pop, os.path.join(o, "od")))
    step("od_mode", lambda: write.write_od_matrices(pop, os.path.join(o, "od_mode"), leg_filter="Mode"))
    step("od_attr", lambda: write.write_od_matrices(pop, os.path.join(o, "od_attr"), person_filter="gender"))
    def bm():
        os.makedirs(os.path.join(o, "bm"), exist_ok=True)
        for n_, b in benchmarks(pop):
            b.to_csv(os.path.join(o, "bm", n_), index=False)
    step("bm", bm)
    def summary():
        f = io.StringIO()
        with contextlib.redirect_stdout(f): print_summary(pop, "gender")
        return f.getvalue()
    s = step("summary", summary)
    if s is not None: open(os.path.join(o, "summary.txt"), "w").write(s)
    def roundtrip():
        p2 = read.read_matsim(os.path.join(o, "plans.xml"), household_key="hid", weight=opt["weight"])
        write.write_matsim(p2, os.path.join(o, "rt.xml"))
        p2.to_csv(os.path.join(o, "rt_csv"), geospatial_format=None)
        p3 = read.read_matsim(os.path.join(o, "plans.xml"), household_key="hid", weight=opt["weight"], simplify_pt_trips=True, crop=False)
        write.write_matsim(p3, os.path.join(o, "rt_simplified.xml"))
        return p2
    p2 = step("roundtrip", roundtrip) if os.path.exists(os.path.join(o, "plans.xml")) else None
    def policy():
        p = load(); p.sample_locs(GridSampler())
        random.seed(opt["seed"])
        apply_policies(p, [RemovePersonActivities(["work", "shop"], 0.5), HouseholdQuarantined(0.2), MovePersonActivitiesToHome(["visit", "leisure"], 0.6)], in_place=True)
        p.to_csv(os.path.join(o, "policy_csv"), geospatial_format=None)
        write.write_matsim(p, os.path.join(o, "policy.xml"))
    step("policy", policy)
    def policy2():
        p = load()
        random.seed(opt["seed"] + 7)
        apply_policies(p, [RemovePersonActivities(["work", "education", "escort"], 0.6), MovePersonActivitiesToHome(["shop", "other"], 0.5)], in_place=True)
        p.to_csv(os.path.join(o, "policy2_csv"), geospatial_format=None)
    step("policy2", policy2)
    def sample():
        if p2 is None: raise RuntimeError("no round trip")
        s_ = popsampler.sample(p2, opt["sample"], seed=opt["seed"])
        write.write_matsim(s_, os.path.join(o, "sample.xml"))
    step("sample", sample)
    def crop():
        p = load(); p.sample_locs(GridSampler())
        simplify_population(p, BOUNDARY)
        write.write_matsim(p, os.path.join(o, "cropped.xml"))
    step("crop", crop)
    def jitter():
        p = load(); p.sample_locs(GridSampler())
        random.seed(opt["seed"] + 1)
        for _, _, person in p.people():
            apply_jitter_to_plan(person.plan, timedelta(minutes=25), timedelta(minutes=10))
        write.write_matsim(p, os.path.join(o, "jitter.xml"))
    step("jitter", jitter)
    def score():
        p = load(); p.sample_locs(GridSampler())
        lines = []
        for hid, pid, person in p.people():
            lines.append(f"{hid} {pid} {SCORER.score_plan(person.plan, CFG['default'])!r}")
        os.makedirs(os.path.join(o, "score"), exist_ok=True)
        open(os.path.join(o, "score", "scores.tol.txt"), "w").write("\n".join(lines) + "\n")
    step("score", score)
    def from_to():
        p = read.load_travel_diary(os.path.join(c, "trips_ft.csv"), os.path.join(c, "persons.csv"), os.path.join(c, "hhs.csv"), from_to=True)
        p.to_csv(os.path.join(o, "from_to"), geospatial_format=None)
    step("from_to", from_to)
print("done")
