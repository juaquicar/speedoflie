#!/usr/bin/env python3
"""Large offline accuracy benchmark on RIPE Atlas ground truth.

The calibration set (tools/calibrate/fetch_ripe.py) holds, for each target
anchor, the minimum RTT from several hundred vantage points of known position.
This script holds some targets out, fits the delay model on the others, and
then locates every held-out target the way the CLI does: a first round of
vantage points spread over the globe, then rounds placed inside the region
that is still possible. Nothing about a held-out target leaks into the model.

Usage: benchmark_ripe.py pairs.csv [--budget 40] [--holdout 4] [--out results.json]
"""
import argparse, collections, csv, json, math, os, random, statistics as st, subprocess, sys, tempfile

EXTRA = []  # extra arguments for `speedoflie solve`, set by --solver-args
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "release", "speedoflie")


def km(a, b):
    la1, lo1, la2, lo2 = map(math.radians, (a[0], a[1], b[0], b[1]))
    h = math.sin((la2 - la1) / 2) ** 2 + math.cos(la1) * math.cos(la2) * math.sin((lo2 - lo1) / 2) ** 2
    return 2 * 6371.0088 * math.asin(min(1, math.sqrt(h)))


def inside(polys, lat, lon):
    def ring(r, x, y):
        c, j = False, len(r) - 1
        for i in range(len(r)):
            xi, yi, xj, yj = r[i]["lon"], r[i]["lat"], r[j]["lon"], r[j]["lat"]
            if (yi > y) != (yj > y) and x < (xj - xi) * (y - yi) / (yj - yi) + xi:
                c = not c
            j = i
        return c
    return any(ring(p["outer"], lon + s, lat) and not any(ring(h, lon + s, lat) for h in p["holes"])
               for s in (-360, 0, 360) for p in polys)


def spread(pool, taken, k):
    """Farthest-point sampling over (lat, lon) tuples in pool[i]['pos']."""
    out, md = [], [min((km(t, p["pos"]) for t in taken), default=float("inf")) for p in pool]
    while len(out) < min(k, len(pool)):
        i = 0 if (not out and not taken) else max(range(len(pool)), key=lambda j: md[j])
        if md[i] <= 0:
            break
        out.append(pool[i])
        md = [min(m, km(pool[i]["pos"], p["pos"])) for m, p in zip(md, pool)]
    return out


def solve(obs, model, tolerate, truth=None):
    with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
        json.dump({"observations": [dict(id=o["id"], pos=dict(lat=o["pos"][0], lon=o["pos"][1]), rtt_ms=o["rtt"],
                                         loc_err_km=o["loc_err"], kind=o["kind"]) for o in obs]}, f)
    cmd = [BIN, "solve", f.name, "--json", "--model", model, "--tolerate", str(tolerate)] + EXTRA
    if truth:
        # Passing the truth as a claim gets exact in/out answers from the solver.
        cmd += [f"--claim={truth[0]},{truth[1]}"]
    try:
        p = subprocess.run(cmd, capture_output=True, text=True)
    finally:
        os.unlink(f.name)
    return json.loads(p.stdout) if p.returncode == 0 else None


def feasible(used, pos, tolerate, v=299.792458 / 1.4682):
    return sum(1 for u in used if km(u["pos"], pos) > u["rtt"] / 2 * v + u["loc_err"]) <= tolerate


def locate(pool, model, budget, tolerate, rng):
    """Round 1 spreads over the globe. Each later round spends half its
    probes across everything light speed still allows (never wrong, so it
    cannot be led astray) and half across the 90 % region (to sharpen)."""
    rng.shuffle(pool)
    k1 = max(8, budget * 2 // 5)
    used = spread(pool, [], k1)
    left = budget - len(used)
    rep = solve(used, model, tolerate)
    rounds = 4
    for rnd in range(rounds):
        if left < 1 or not rep or "estimate" not in rep:
            break
        k = min(left, -(-left // (rounds - rnd)))
        e = rep["estimate"]
        taken = [u["pos"] for u in used]
        ids = {u["id"] for u in used}
        free = [p for p in pool if p["id"] not in ids and all(km(p["pos"], t) > 15 for t in taken)]
        best = (e["best"]["lat"], e["best"]["lon"])
        c90 = e["credible"][-1]
        feas = [p for p in free if feasible(used, p["pos"], tolerate)]
        cred = [p for p in feas if inside(c90["polygons"], *p["pos"])] if c90["radius_km"] < 2500 else []
        wide = 0 if rnd == rounds - 1 and len(cred) >= k else (k + 1) // 2
        new = spread(feas, taken, wide)
        have = {n["id"] for n in new}
        new += spread([p for p in cred if p["id"] not in have], taken + [n["pos"] for n in new], k - len(new))
        if len(new) < k:
            have = {n["id"] for n in new}
            rest = sorted((p for p in (feas or free) if p["id"] not in have), key=lambda p: km(p["pos"], best))
            new += rest[: k - len(new)]
        if not new:
            break
        used += new
        left -= len(new)
        rep = solve(used, model, tolerate)
    return rep, used


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("pairs")
    ap.add_argument("--budget", type=int, default=40)
    ap.add_argument("--holdout", type=int, default=4, help="hold out every Nth target")
    ap.add_argument("--tolerate", type=int, default=1)
    ap.add_argument("--kinds", choices=["all", "datacenter", "eyeball"], default="all")
    ap.add_argument("--out")
    ap.add_argument("--dump", help="directory to save each target's measurements")
    ap.add_argument("--only", type=int, nargs="*", help="only these target ids")
    ap.add_argument("--solver-args", default="", help='extra arguments for the solver, e.g. "--no-prior"')
    a = ap.parse_args()
    EXTRA.extend(a.solver_args.split())

    rows = list(csv.DictReader(open(a.pairs)))
    targets = sorted({int(r["dst_anchor"]) for r in rows})
    test = set(targets[:: a.holdout])
    tmp = tempfile.mkdtemp()
    train_csv, model = os.path.join(tmp, "train.csv"), os.path.join(tmp, "model.json")
    with open(train_csv, "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=rows[0].keys())
        w.writeheader()
        w.writerows(r for r in rows if int(r["dst_anchor"]) not in test)
    subprocess.run([sys.executable, os.path.join(ROOT, "tools", "calibrate", "fit_model.py"), train_csv, model],
                   check=True, capture_output=True)

    pools, truth = collections.defaultdict(dict), {}
    for r in rows:
        t = int(r["dst_anchor"])
        if t not in test:
            continue
        truth[t] = (float(r["dst_lat"]), float(r["dst_lon"]), r["dst_cc"])
        kind = "datacenter" if r["src_is_anchor"] == "1" else "eyeball"
        if a.kinds != "all" and kind != a.kinds:
            continue
        pid = r["src_probe"]
        rtt = float(r["min_rtt_ms"])
        if pid not in pools[t] or rtt < pools[t][pid]["rtt"]:
            pools[t][pid] = dict(id=pid, pos=(float(r["src_lat"]), float(r["src_lon"])), rtt=rtt, kind=kind,
                                 loc_err=5.0 if kind == "datacenter" else 15.0)

    rng = random.Random(3)
    res = []
    for n, t in enumerate(sorted(pools)):
        pool = list(pools[t].values())
        if len(pool) < a.budget * 2 or (a.only and t not in a.only):
            continue
        rep, used = locate(pool, model, a.budget, a.tolerate, rng)
        lat, lon, cc = truth[t]
        rep = solve(used, model, a.tolerate, truth=(lat, lon)) or rep
        if a.dump:
            os.makedirs(a.dump, exist_ok=True)
            json.dump({"target": f"anchor {t} {cc}", "truth": {"lat": lat, "lon": lon}, "observations": [
                dict(id=o["id"], pos=dict(lat=o["pos"][0], lon=o["pos"][1]), rtt_ms=o["rtt"], loc_err_km=o["loc_err"], kind=o["kind"])
                for o in used]}, open(os.path.join(a.dump, f"{t}.json"), "w"), indent=1)
        if not rep or rep.get("topology") != "unicast" or "estimate" not in rep:
            res.append(dict(target=t, cc=cc, ok=False, topology=(rep or {}).get("topology")))
            print(f"[{n + 1}/{len(pools)}] anchor {t} {cc}: {(rep or {}).get('topology', 'failed')}", flush=True)
            continue
        e = rep["estimate"]
        r = dict(target=t, cc=cc, ok=True,
                 err_km=km((e["best"]["lat"], e["best"]["lon"]), (lat, lon)),
                 r50_km=e["credible"][0]["radius_km"], r90_km=e["credible"][-1]["radius_km"],
                 in50=inside(e["credible"][0]["polygons"], lat, lon) if e["credible"][0]["radius_km"] < 2500 else None,
                 in90=bool(rep["claims"][0].get("in_credible")), proof=bool(rep["claims"][0].get("in_feasible")),
                 feasible_km2=e["feasible"]["area_km2"],
                 nearest_km=min(km(u["pos"], (lat, lon)) for u in used), pool=len(pool))
        res.append(r)
        print(f"[{n + 1}/{len(pools)}] anchor {t} {cc}: error {r['err_km']:.0f} km, 90% r {r['r90_km']:.0f} km, "
              f"nearest vantage {r['nearest_km']:.0f} km, in90={r['in90']} proof={r['proof']}", flush=True)

    good = [r for r in res if r["ok"]]
    errs = sorted(r["err_km"] for r in good)
    q = lambda p: errs[min(len(errs) - 1, int(p * len(errs)))]
    summary = dict(
        targets=len(res), located=len(good), budget=a.budget, vantage_kinds=a.kinds,
        median_error_km=round(st.median(errs), 1), p25_km=round(q(.25), 1), p75_km=round(q(.75), 1), p90_km=round(q(.9), 1),
        within_50km=round(100 * sum(e <= 50 for e in errs) / len(errs)), within_100km=round(100 * sum(e <= 100 for e in errs) / len(errs)),
        within_250km=round(100 * sum(e <= 250 for e in errs) / len(errs)),
        coverage_50=round(100 * sum(bool(r["in50"]) for r in good if r["in50"] is not None) / max(1, sum(r["in50"] is not None for r in good))), coverage_90=round(100 * sum(r["in90"] for r in good) / len(good)),
        proof_holds=round(100 * sum(r["proof"] for r in good) / len(good), 1),
        median_feasible_km2=round(st.median(r["feasible_km2"] for r in good)),
        median_r90_km=round(st.median(r["r90_km"] for r in good)),
    )
    print(json.dumps(summary, indent=1))
    if a.out:
        json.dump(dict(summary=summary, rows=res), open(a.out, "w"), indent=1)


if __name__ == "__main__":
    main()
