#!/usr/bin/env python3
"""Download a delay/distance calibration set from public RIPE Atlas data.

RIPE Atlas anchors are servers whose position is known to within a building.
Every anchor is pinged every four minutes by the other anchors ("mesh") and by
a few hundred ordinary probes. The results are public, so no API key is needed.

For each sampled target we keep the *minimum* RTT seen from every source during
a time window, paired with the great-circle distance between the two. That is
the raw material for the delay model fitted by fit_model.py.

Standard library only.  Usage: fetch_ripe.py OUT.csv [--targets N] [--hours H]
"""
import argparse, bz2, csv, json, math, random, re, sys, time, urllib.request
from concurrent.futures import ThreadPoolExecutor

API = "https://atlas.ripe.net/api/v2"
UA = {"User-Agent": "speedoflie-calibration/0.1 (+https://github.com/juaquicar/speedoflie)"}


def get(url, raw=False, tries=4):
    for i in range(tries):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=120) as r:
                data = r.read()
            return data if raw else json.loads(data)
        except Exception as e:  # noqa: BLE001 - retry anything transient
            if i == tries - 1:
                raise
            time.sleep(2 ** i)


def paged(url):
    while url:
        d = get(url)
        yield from d["results"]
        url = d.get("next")


def haversine_km(a, b):
    la1, lo1, la2, lo2 = map(math.radians, (a[0], a[1], b[0], b[1]))
    h = math.sin((la2 - la1) / 2) ** 2 + math.cos(la1) * math.cos(la2) * math.sin((lo2 - lo1) / 2) ** 2
    return 2 * 6371.0088 * math.asin(min(1.0, math.sqrt(h)))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--targets", type=int, default=160)
    ap.add_argument("--hours", type=float, default=2.0)
    ap.add_argument("--seed", type=int, default=7)
    a = ap.parse_args()

    print("anchors...", file=sys.stderr)
    anchors = {}
    for x in paged(f"{API}/anchors/?format=json&page_size=500"):
        if x["is_disabled"] or not x.get("geometry") or not x.get("ip_v4"):
            continue
        lon, lat = x["geometry"]["coordinates"]
        anchors[x["id"]] = dict(lat=lat, lon=lon, probe=x["probe"], country=x["country"], city=x["city"])
    print(f"  {len(anchors)} live IPv4 anchors", file=sys.stderr)

    print("probes archive...", file=sys.stderr)
    meta = json.loads(bz2.decompress(get("https://ftp.ripe.net/ripe/atlas/probes/archive/meta-latest", raw=True)))
    probes = {}
    for p in meta["objects"]:
        if p.get("latitude") is None or p.get("longitude") is None:
            continue
        probes[p["id"]] = (p["latitude"], p["longitude"], bool(p.get("is_anchor")), p.get("country_code") or "")
    print(f"  {len(probes)} located probes", file=sys.stderr)

    print("anchoring ping measurements...", file=sys.stderr)
    by_anchor = {}
    for m in paged(f"{API}/anchor-measurements/?format=json&page_size=500&type=ping&is_active=true"):
        aid = int(re.search(r"/anchors/(\d+)", m["target"]).group(1))
        mid = int(re.search(r"/measurements/(\d+)", m["measurement"]).group(1))
        if aid in anchors:
            by_anchor.setdefault(aid, []).append((mid, m["is_mesh"]))

    rng = random.Random(a.seed)
    # Stratify by country so Europe does not drown out the rest of the world.
    by_country = {}
    for aid in by_anchor:
        by_country.setdefault(anchors[aid]["country"], []).append(aid)
    for v in by_country.values():
        rng.shuffle(v)
    chosen, countries = [], sorted(by_country)
    rng.shuffle(countries)
    while len(chosen) < a.targets and any(by_country.values()):
        for c in countries:
            if by_country[c] and len(chosen) < a.targets:
                chosen.append(by_country[c].pop())
    print(f"  {len(chosen)} targets in {len({anchors[i]['country'] for i in chosen})} countries", file=sys.stderr)

    stop = int(time.time()) - 3600
    start = stop - int(a.hours * 3600)

    def fetch(job):
        aid, mid, mesh = job
        try:
            meas = get(f"{API}/measurements/{mid}/?format=json&fields=af")
            if meas.get("af") != 4:
                return []
            res = get(f"{API}/measurements/{mid}/results/?format=json&start={start}&stop={stop}")
        except Exception as e:  # noqa: BLE001
            print(f"  skip {mid}: {e}", file=sys.stderr)
            return []
        best = {}
        for r in res:
            mn = r.get("min", -1)
            if mn is None or mn <= 0:
                continue
            pid = r["prb_id"]
            if pid not in best or mn < best[pid]:
                best[pid] = mn
        dst = anchors[aid]
        rows = []
        for pid, rtt in best.items():
            if pid not in probes or pid == dst["probe"]:
                continue
            la, lo, is_anchor, cc = probes[pid]
            d = haversine_km((la, lo), (dst["lat"], dst["lon"]))
            rows.append((pid, f"{la:.4f}", f"{lo:.4f}", int(is_anchor), cc, aid, f"{dst['lat']:.4f}",
                         f"{dst['lon']:.4f}", dst["country"], f"{d:.2f}", f"{rtt:.4f}", int(mesh)))
        return rows

    jobs = [(aid, mid, mesh) for aid in chosen for mid, mesh in by_anchor[aid]]
    n = 0
    with open(a.out, "w", newline="") as f, ThreadPoolExecutor(4) as ex:
        w = csv.writer(f)
        w.writerow("src_probe src_lat src_lon src_is_anchor src_cc dst_anchor dst_lat dst_lon dst_cc dist_km min_rtt_ms mesh".split())
        for i, rows in enumerate(ex.map(fetch, jobs)):
            w.writerows(rows)
            n += len(rows)
            if i % 20 == 0:
                print(f"  {i}/{len(jobs)} measurements, {n} pairs", file=sys.stderr)
    print(f"done: {n} pairs -> {a.out}", file=sys.stderr)


if __name__ == "__main__":
    main()
