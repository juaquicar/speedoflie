#!/usr/bin/env python3
"""Build the reference data embedded in the speedoflie binary.

  anchors.tsv  RIPE Atlas anchors that accept TCP on 443 or 80, with their
               surveyed coordinates. Used as landmarks by `speedoflie me`.
  cities.tsv   Cities over 40k inhabitants plus all capitals (GeoNames, CC BY 4.0), for naming
               places and resolving `--claim "City"`.
  land.bin     Simplified Natural Earth 1:50m coastlines (public domain), for
               the terminal map.

Anchors that appear in speed-of-light violations in the calibration set are
left out: a landmark that breaks physics is not where it says it is.

Standard library only.  Usage: build_data.py OUT_DIR [--pairs pairs.csv]
"""
import argparse, collections, csv, io, json, socket, struct, sys, time, urllib.request, zipfile
from concurrent.futures import ThreadPoolExecutor

UA = {"User-Agent": "speedoflie-build/0.1 (+https://github.com/juaquicar/speedoflie)"}
C_FIBRE = 299.792458 / 1.4682


def get(url):
    with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=180) as r:
        return r.read()


def tcp_port(ip):
    for port in (443, 80):
        for _ in range(2):
            s = socket.socket()
            s.settimeout(4)
            try:
                s.connect((ip, port))
                return port
            except OSError:
                pass
            finally:
                s.close()
    return 0


def build_anchors(out, pairs):
    bad = collections.Counter()
    if pairs:
        probe_of = {}
        for r in csv.DictReader(open(pairs)):
            d, t = float(r["dist_km"]), float(r["min_rtt_ms"])
            if t < 2 * (d - 30) / C_FIBRE:
                bad[("anchor", int(r["dst_anchor"]))] += 1
                bad[("probe", int(r["src_probe"]))] += 1
    rows, url = [], "https://atlas.ripe.net/api/v2/anchors/?format=json&page_size=500"
    while url:
        d = json.loads(get(url))
        rows += d["results"]
        url = d.get("next")
    live = [a for a in rows if not a["is_disabled"] and a.get("ip_v4") and a.get("geometry")]
    skipped = [a for a in live if bad[("anchor", a["id"])] >= 2 or bad[("probe", a["probe"])] >= 2]
    live = [a for a in live if a not in skipped]
    with ThreadPoolExecutor(64) as ex:
        ports = list(ex.map(lambda a: tcp_port(a["ip_v4"]), live))
    n = 0
    with open(f"{out}/anchors.tsv", "w") as f:
        f.write(f"# RIPE Atlas anchors, snapshot {time.strftime('%Y-%m-%d')}. fqdn ip port lat lon country city\n")
        for a, port in sorted(zip(live, ports), key=lambda x: x[0]["fqdn"]):
            if not port:
                continue
            lon, lat = a["geometry"]["coordinates"]
            city = (a.get("city") or "").replace("\t", " ").strip()
            f.write(f"{a['fqdn']}\t{a['ip_v4']}\t{port}\t{lat:.4f}\t{lon:.4f}\t{a['country']}\t{city}\n")
            n += 1
    print(f"anchors: {n} reachable of {len(live)} live; {len(skipped)} excluded for breaking physics", file=sys.stderr)


def build_cities(out):
    z = zipfile.ZipFile(io.BytesIO(get("https://download.geonames.org/export/dump/cities15000.zip")))
    n = 0
    with open(f"{out}/cities.tsv", "w") as f:
        f.write("# GeoNames cities (CC BY 4.0, geonames.org). name ascii country lat lon population\n")
        rows = []
        for line in z.read("cities15000.txt").decode().splitlines():
            c = line.split("\t")
            pop = int(c[14] or 0)
            # Capitals are kept whatever their size (Monaco, Vaduz, ...).
            if pop >= 40000 or c[7] == "PPLC":
                rows.append((pop, c[1], c[2], c[8], float(c[4]), float(c[5])))
        for pop, name, ascii_, cc, lat, lon in sorted(rows, reverse=True):
            f.write(f"{name}\t{ascii_ if ascii_ != name else ''}\t{cc}\t{lat:.3f}\t{lon:.3f}\t{pop}\n")
            n += 1
    print(f"cities: {n}", file=sys.stderr)


def simplify(pts, tol):
    if len(pts) < 3:
        return pts
    keep = [False] * len(pts)
    keep[0] = keep[-1] = True
    stack = [(0, len(pts) - 1)]
    while stack:
        a, b = stack.pop()
        (ax, ay), (bx, by) = pts[a], pts[b]
        dx, dy = bx - ax, by - ay
        ln = (dx * dx + dy * dy) ** 0.5
        worst, wi = 0, a
        for k in range(a + 1, b):
            if ln < 1e-9:  # closed ring: measure from the shared end point
                d = ((pts[k][0] - ax) ** 2 + (pts[k][1] - ay) ** 2) ** 0.5
            else:
                d = abs((pts[k][0] - ax) * dy - (pts[k][1] - ay) * dx) / ln
            if d > worst:
                worst, wi = d, k
        if worst > tol:
            keep[wi] = True
            stack += [(a, wi), (wi, b)]
    return [p for p, k in zip(pts, keep) if k]


def build_land(out):
    g = json.loads(get("https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/ne_50m_land.geojson"))
    rings = []
    for feat in g["features"]:
        geom = feat["geometry"]
        polys = geom["coordinates"] if geom["type"] == "MultiPolygon" else [geom["coordinates"]]
        for poly in polys:
            for ring in poly:
                s = simplify([(x, y) for x, y in ring], 0.04)
                if len(s) >= 4:
                    rings.append(s)
    pts = 0
    with open(f"{out}/land.bin", "wb") as f:
        for r in rings:
            r = r[:65535]
            f.write(struct.pack("<H", len(r)))
            for x, y in r:
                f.write(struct.pack("<hh", round(x * 100), round(y * 100)))
            pts += len(r)
    print(f"land: {len(rings)} rings, {pts} points", file=sys.stderr)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("--pairs")
    ap.add_argument("--only", choices=["anchors", "cities", "land"])
    a = ap.parse_args()
    if a.only in (None, "cities"):
        build_cities(a.out)
    if a.only in (None, "land"):
        build_land(a.out)
    if a.only in (None, "anchors"):
        build_anchors(a.out, a.pairs)


if __name__ == "__main__":
    main()
