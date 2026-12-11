"""Run cml-pam over generated plans files; see gen_plans.py and examples/differential_plans.rs.

    python run_python_plans.py CASES_DIR OUT_DIR
"""
import contextlib, io, json, logging, os, random, sys, warnings
warnings.filterwarnings("ignore")
logging.disable(logging.CRITICAL)
from shapely.geometry import Polygon
from pam import read, write
from pam.policy import RemovePersonActivities, HouseholdQuarantined, MovePersonActivitiesToHome, apply_policies
from pam.report.benchmarks import benchmarks
from pam.report.summary import print_summary
from pam.samplers import population as popsampler
from pam.operations.cropping import simplify_population

BOUNDARY = Polygon([(0, 0), (6000, 0), (6000, 4000), (0, 4000)])
VARIANTS = {
    "plain": {},
    "simplified": {"simplify_pt_trips": True},
    "all_plans": {"keep_non_selected": True},
    "raw": {"crop": False, "autocomplete": False},
    "light": {"leg_attributes": False, "leg_route": False},
}
cases, out = sys.argv[1], sys.argv[2]
for name in sorted(os.listdir(cases)):
    c, o = os.path.join(cases, name), os.path.join(out, name)
    os.makedirs(o, exist_ok=True)
    opt = json.load(open(os.path.join(c, "options.json")))
    plans = os.path.join(c, "plans.xml")
    def step(tag, fn):
        try:
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                return fn()
        except BaseException as e:
            open(os.path.join(o, tag + ".error"), "w").write(type(e).__name__ + ": " + str(e)[:300])
            return None
    def load(**kw):
        return read.read_matsim(plans, household_key=opt["household_key"], weight=opt["weight"], **kw)
    for tag, kw in VARIANTS.items():
        def run():
            p = load(**kw)
            os.makedirs(os.path.join(o, tag), exist_ok=True)
            write.write_matsim(p, os.path.join(o, tag, "rt.xml"), keep_non_selected=kw.get("keep_non_selected", False))
            p.to_csv(os.path.join(o, tag, "csv"), geospatial_format=None)
            open(os.path.join(o, tag, "stats.txt"), "w").write(str(p.stats) + " " + str(len(p.households)))
        step(tag, run)
    def bm():
        p = load()
        os.makedirs(os.path.join(o, "bm"), exist_ok=True)
        for n_, b in benchmarks(p):
            b.to_csv(os.path.join(o, "bm", n_), index=False)
    step("bm", bm)
    def summary():
        p = load(); f = io.StringIO()
        with contextlib.redirect_stdout(f): print_summary(p, "subpopulation")
        os.makedirs(os.path.join(o, "summary"), exist_ok=True)
        open(os.path.join(o, "summary", "summary.txt"), "w").write(f.getvalue())
    step("summary", summary)
    def od():
        p = load()
        write.write_od_matrices(p, os.path.join(o, "od", "all"))
        write.write_od_matrices(p, os.path.join(o, "od", "mode"), leg_filter="Mode")
    step("od", od)
    def crop():
        p = load()
        simplify_population(p, BOUNDARY)
        os.makedirs(os.path.join(o, "crop"), exist_ok=True)
        p.to_csv(os.path.join(o, "crop", "csv"), geospatial_format=None)
        write.write_matsim(p, os.path.join(o, "crop", "cropped.xml"))
    step("crop", crop)
    def crop_snap():
        p = load()
        simplify_population(p, BOUNDARY, snap_to_boundary=True, rename_external_activities=True)
        os.makedirs(os.path.join(o, "crop_snap"), exist_ok=True)
        p.to_csv(os.path.join(o, "crop_snap", "csv"), geospatial_format=None)
    step("crop_snap", crop_snap)
    def sample():
        s_ = popsampler.sample(load(), opt["sample"], seed=opt["seed"])
        os.makedirs(os.path.join(o, "sample"), exist_ok=True)
        write.write_matsim(s_, os.path.join(o, "sample", "sample.xml"))
    step("sample", sample)
    def policy():
        p = load()
        random.seed(opt["seed"])
        apply_policies(p, [RemovePersonActivities(["work", "shop"], 0.5), HouseholdQuarantined(0.2), MovePersonActivitiesToHome(["visit", "leisure"], 0.6)], in_place=True)
        os.makedirs(os.path.join(o, "policy"), exist_ok=True)
        p.to_csv(os.path.join(o, "policy", "csv"), geospatial_format=None)
        write.write_matsim(p, os.path.join(o, "policy", "policy.xml"))
    step("policy", policy)
print("done")
