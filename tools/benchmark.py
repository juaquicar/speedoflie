#!/usr/bin/env python3
"""Measure how well speedoflie locates servers whose position is known.

Targets are RIPE Atlas anchors (ground truth from their operators), chosen
across continents. Each is located with `speedoflie locate` through Globalping
and the raw measurements are saved, so results can be recomputed offline with
`--replay` after changing the solver or the model.

Usage:
  benchmark.py run   OUT_DIR [--targets N] [--probes N]   # needs network
  benchmark.py score OUT_DIR                              # offline replay
"""
import argparse, json, math, os, random, statistics as st, subprocess, sys, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "release", "speedoflie")
ANCHORS = os.path.join(ROOT, "crates", "cli", "data", "anchors.tsv")


def km(a, b):
    la1, lo1, la2, lo2 = map(math.radians, (a[0], a[1], b[0], b[1]))
    h = math.sin((la2 - la1) / 2) ** 2 + math.cos(la1) * math.cos(la2) * math.sin((lo2 - lo1) / 2) ** 2
    return 2 * 6371.0088 * math.asin(min(1, math.sqrt(h)))


def continent(cc, lat, lon):
    if cc in "US CA MX PA CR GT DO PR".split(): return "North America"
    if cc in "BR AR CL CO PE UY EC BO PY VE".split(): return "South America"
    if cc in "AU NZ NC FJ".split(): return "Oceania"
    if cc in "ZA KE NG GH TZ UG MU MA TN EG SN RW AO MZ CD BF BJ".split(): return "Africa"
    if lon > 40 and lat < 60 or cc in "TR IL AE SA QA KW BH OM JO".split(): return "Asia"
    return "Europe"


def targets(n, seed=11):
    rows = []
    for line in open(ANCHORS):
        if line.startswith("#"): continue
        fqdn, ip, port, lat, lon, cc, city = line.rstrip("\n").split("\t")
        rows.append(dict(fqdn=fqdn, ip=ip, lat=float(lat), lon=float(lon), cc=cc, city=city))
    rng = random.Random(seed)
    groups = {}
    for r in rows:
        groups.setdefault(continent(r["cc"], r["lat"], r["lon"]), []).append(r)
    for g in groups.values():
        rng.shuffle(g)
    out, names = [], sorted(groups)
    while len(out) < n and any(groups.values()):
        for c in names:
            if groups[c] and len(out) < n:
                # One anchor per country per continent pass keeps it varied.
                r = groups[c].pop()
                if sum(1 for o in out if o["cc"] == r["cc"]) < 2:
                    r["continent"] = c
                    out.append(r)
    return out


def point_in(polys, lat, lon):
    def ring(r, x, y):
        c, j = False, len(r) - 1
        for i in range(len(r)):
            (xi, yi), (xj, yj) = (r[i]["lon"], r[i]["lat"]), (r[j]["lon"], r[j]["lat"])
            if (yi > y) != (yj > y) and x < (xj - xi) * (y - yi) / (yj - yi) + xi:
                c = not c
            j = i
        return c
    for s in (-360, 0, 360):
        for p in polys:
            if ring(p["outer"], lon + s, lat) and not any(ring(h, lon + s, lat) for h in p["holes"]):
                return True
    return False


def evaluate(rep, t):
    if rep.get("topology") != "unicast" or "estimate" not in rep:
        return dict(ok=False, topology=rep.get("topology"))
    e = rep["estimate"]
    truth = (t["lat"], t["lon"])
    c50, c90 = e["credible"][0], e["credible"][-1]
    return dict(
        ok=True,
        err_km=km((e["best"]["lat"], e["best"]["lon"]), truth),
        mean_err_km=km((e["mean"]["lat"], e["mean"]["lon"]), truth),
        r50_km=c50["radius_km"], r90_km=c90["radius_km"],
        in50=point_in(c50["polygons"], *truth), in90=point_in(c90["polygons"], *truth),
        in_feasible=point_in(e["feasible"]["polygons"], *truth),
        feasible_km2=e["feasible"]["area_km2"],
        place=(e.get("place") or {}).get("name"),
        nearest_probe_km=min(km((o["lat"], o["lon"]), truth) for o in rep["observations"] if o["role"] == "used"),
        probes=sum(1 for o in rep["observations"] if o["role"] == "used"),
    )


def run(a):
    os.makedirs(a.out, exist_ok=True)
    ts = targets(a.targets)
    json.dump(ts, open(os.path.join(a.out, "targets.json"), "w"), indent=1)
    for i, t in enumerate(ts):
        obs = os.path.join(a.out, f"{t['fqdn']}.obs.json")
        if os.path.exists(obs):
            continue
        while True:
            p = subprocess.run([BIN, "locate", t["ip"], "-n", str(a.probes), "--no-geoip", "--json", "--save", obs],
                               capture_output=True, text=True)
            if p.returncode == 0:
                print(f"[{i + 1}/{len(ts)}] {t['fqdn']} ok", flush=True)
                break
            if "rate limit" in p.stderr:
                print(f"[{i + 1}/{len(ts)}] rate limited, sleeping 10 min", flush=True)
                time.sleep(600)
                continue
            print(f"[{i + 1}/{len(ts)}] {t['fqdn']} failed: {p.stderr.strip()[:160]}", flush=True)
            break


def score(a):
    ts = json.load(open(os.path.join(a.out, "targets.json")))
    rows = []
    for t in ts:
        obs = os.path.join(a.out, f"{t['fqdn']}.obs.json")
        if not os.path.exists(obs):
            continue
        p = subprocess.run([BIN, "solve", obs, "--json"], capture_output=True, text=True)
        if p.returncode != 0:
            print(f"{t['fqdn']}: {p.stderr.strip()[:120]}")
            continue
        r = evaluate(json.loads(p.stdout), t)
        r.update(fqdn=t["fqdn"], city=t["city"], cc=t["cc"], continent=t["continent"])
        rows.append(r)
    good = [r for r in rows if r["ok"]]
    print(f"{'target':<34} {'truth':<22} {'error':>8} {'90% r':>8} {'near probe':>10}  in50 in90 proof  estimate")
    for r in sorted(good, key=lambda r: r["err_km"]):
        print(f"{r['fqdn'].replace('.anchors.atlas.ripe.net', ''):<34} {(r['city'] + ', ' + r['cc'])[:22]:<22} {r['err_km']:6.0f}km {r['r90_km']:6.0f}km {r['nearest_probe_km']:8.0f}km  "
              f"{'yes' if r['in50'] else ' no'}  {'yes' if r['in90'] else ' no'}  {'yes' if r['in_feasible'] else ' NO'}   {r['place']}")
    for r in rows:
        if not r["ok"]:
            print(f"{r['fqdn']}: classified {r['topology']}")
    if good:
        errs = sorted(r["err_km"] for r in good)
        q = lambda p: errs[min(len(errs) - 1, int(p * len(errs)))]
        summary = dict(
            targets=len(good), median_error_km=round(st.median(errs)), p75_error_km=round(q(.75)), p90_error_km=round(q(.9)),
            mean_estimator_median_km=round(st.median(r["mean_err_km"] for r in good)),
            within_100km=sum(e <= 100 for e in errs), within_250km=sum(e <= 250 for e in errs),
            coverage_50=sum(r["in50"] for r in good), coverage_90=sum(r["in90"] for r in good),
            proof_holds=sum(r["in_feasible"] for r in good), misclassified=len(rows) - len(good),
        )
        print(json.dumps(summary, indent=1))
        json.dump(dict(summary=summary, rows=rows), open(os.path.join(a.out, "results.json"), "w"), indent=1)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run"); r.add_argument("out"); r.add_argument("--targets", type=int, default=24); r.add_argument("--probes", type=int, default=40)
    s = sub.add_parser("score"); s.add_argument("out")
    a = ap.parse_args()
    (run if a.cmd == "run" else score)(a)
