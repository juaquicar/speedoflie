#!/usr/bin/env python3
"""Builds docs/index.html (the dossier) from the delay model and template.html.

Usage: python3 tools/dossier/build.py
"""
import json, math, os
here = os.path.dirname(os.path.abspath(__file__))
root = os.path.dirname(os.path.dirname(here))
m = json.load(open(f"{root}/crates/core/data/delay_model.json"))

# Chart: round-trip time against distance. Floor = light in fibre; band = model.
W, H, L, R, T, B = 760, 420, 60, 26, 18, 54
xmax, ymax = 12000.0, 260.0
X = lambda d: L + (W - L - R) * d / xmax
Y = lambda t: H - B - (H - T - B) * min(t, ymax) / ymax
V = 204.19
def interp(knots, d):
    ks = knots
    if d <= ks[0]["dist_km"]: return ks[0]["mu"], ks[0]["sigma"]
    for a, b in zip(ks, ks[1:]):
        if d <= b["dist_km"]:
            f = (math.log(d) - math.log(a["dist_km"])) / (math.log(b["dist_km"]) - math.log(a["dist_km"]))
            return a["mu"] + f * (b["mu"] - a["mu"]), a["sigma"] + f * (b["sigma"] - a["sigma"])
    return ks[-1]["mu"], ks[-1]["sigma"]
ds = [20 + i * (xmax - 20) / 160 for i in range(161)]
k = m["datacenter"]["knots"]
def curve(z):
    pts = []
    for d in ds:
        mu, sg = interp(k, d)
        pts.append((X(d), Y(2 * d / V + math.exp(mu + z * sg))))
    return pts
path = lambda pts: "M" + " L".join(f"{x:.1f},{y:.1f}" for x, y in pts)
lo, mid, hi = curve(-1.2816), curve(0), curve(1.2816)
band = path(hi) + " L" + " L".join(f"{x:.1f},{y:.1f}" for x, y in reversed(lo)) + " Z"
floor = f"M{X(0):.1f},{Y(0):.1f} L{X(xmax):.1f},{Y(2 * xmax / V):.1f}"
vac = f"M{X(0):.1f},{Y(0):.1f} L{X(xmax):.1f},{Y(2 * xmax / 299.79):.1f}"
grid = ""
for t in range(0, 251, 50):
    grid += f'<line x1="{L}" x2="{W-R}" y1="{Y(t):.1f}" y2="{Y(t):.1f}" class="g"/><text x="{L-8}" y="{Y(t)+4:.1f}" class="ax" text-anchor="end">{t}</text>'
for d in range(0, 12001, 2000):
    grid += f'<text x="{X(d):.1f}" y="{H-B+22}" class="ax" text-anchor="middle">{d:,}</text>'
chart = f'''<svg viewBox="0 0 {W} {H}" role="img" aria-label="Round-trip time against distance">
<style>.g{{stroke:#22304a;stroke-width:1}}.ax{{fill:#8d9bb8;font:15px ui-monospace,monospace}}.lb{{font:600 17px Inter,system-ui,sans-serif}}</style>
{grid}
<path d="M{X(0):.1f},{Y(0):.1f} L{X(xmax):.1f},{Y(2*xmax/V):.1f} L{X(xmax):.1f},{H-B} L{X(0):.1f},{H-B} Z" fill="#ff5c6c" opacity=".10"/>
<path d="{band}" fill="#ff9d4d" opacity=".22"/>
<path d="{path(mid)}" fill="none" stroke="#ff9d4d" stroke-width="2.4"/>
<path d="{floor}" fill="none" stroke="#ffcf40" stroke-width="2.4"/>
<path d="{vac}" fill="none" stroke="#8d9bb8" stroke-width="1.4" stroke-dasharray="5 5"/>
<text x="{X(7000):.0f}" y="{Y(22):.0f}" class="lb" fill="#ff8a96"><tspan lang="en">forbidden: faster than light</tspan><tspan lang="es">prohibido: más rápido que la luz</tspan></text>
<text x="{X(5600):.0f}" y="{Y(2*5600/V+9):.0f}" class="lb" fill="#ffcf40" transform="rotate(-11.1 {X(5600):.0f} {Y(2*5600/V+9):.0f})"><tspan lang="en">light in fibre: the proof</tspan><tspan lang="es">luz en fibra: la prueba</tspan></text>
<text x="{X(350):.0f}" y="{Y(232):.0f}" class="lb" fill="#ffb877"><tspan lang="en">real paths: median and 80 % band</tspan><tspan lang="es">rutas reales: mediana y banda del 80 %</tspan></text>
<text x="{(L+W-R)/2:.0f}" y="{H-6}" class="ax" text-anchor="middle"><tspan lang="en">distance between the two ends, km</tspan><tspan lang="es">distancia entre los dos extremos, km</tspan></text>
<text x="14" y="{(T+H-B)/2:.0f}" class="ax" text-anchor="middle" transform="rotate(-90 14 {(T+H-B)/2:.0f})"><tspan lang="en">round trip, ms</tspan><tspan lang="es">ida y vuelta, ms</tspan></text>
</svg>'''
import re
tpl = open(f"{here}/template.html").read()
tpl = re.sub(r"\[\[(.*?)\|\|(.*?)\]\]", r'<span lang="en">\1</span><span lang="es">\2</span>', tpl, flags=re.S)
# Optional video: tools/dossier/video.json = {"es": "<YouTube id>", "en": "<YouTube id>"}
video = ""
vp = f"{here}/video.json"
if os.path.exists(vp):
    ids = json.load(open(vp))
    frame = lambda l: (f'<div class="shot yt" lang="{l}"><iframe src="https://www.youtube-nocookie.com/embed/{ids[l]}" '
                       'title="speedoflie" loading="lazy" allow="accelerometer; encrypted-media; picture-in-picture" allowfullscreen></iframe></div>')
    # With one language only, show it to everybody.
    video = "".join(frame(l) for l in ("en", "es") if l in ids) if len(ids) > 1 else frame(next(iter(ids))).replace(' lang="' + next(iter(ids)) + '"', "")
open(f"{root}/docs/index.html", "w").write(tpl.replace("<!--CHART-->", chart).replace("<!--VIDEO-->", video))
print("ok", len(tpl))
