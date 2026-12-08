#!/usr/bin/env python3
"""Fit the delay model used by speedoflie from a calibration CSV.

Two profiles are fitted: "datacenter" from measurements whose source is an
anchor, "eyeball" from measurements whose source is an ordinary probe on an
access network.

Model: for a path of great-circle length d, the minimum RTT is

    rtt = 2 d / c_fibre + excess,      ln(excess) ~ Normal(mu(d), sigma(d))

The first term is physics. The excess is everything else: routes that are not
great circles, router queues, the last mile. mu and sigma are estimated
robustly (median / MAD) in log-spaced distance bins, forced to be monotone and
stored as a small table that the Rust core interpolates.

Standard library only.  Usage: fit_model.py pairs.csv delay_model.json
"""
import csv, json, math, statistics as st, sys, time

C_FIBRE = 299.792458 / 1.4682  # km per ms
EDGES = [0, 15, 40, 80, 150, 300, 600, 1200, 2400, 4800, 9600, 20100]


def pava(y, w):
    """Weighted isotonic (non-decreasing) regression."""
    blocks = [[v, wt, 1] for v, wt in zip(y, w)]
    i = 0
    while i < len(blocks) - 1:
        if blocks[i][0] > blocks[i + 1][0]:
            a, b = blocks[i], blocks[i + 1]
            wt = a[1] + b[1]
            blocks[i] = [(a[0] * a[1] + b[0] * b[1]) / wt, wt, a[2] + b[2]]
            del blocks[i + 1]
            i = max(i - 1, 0)
        else:
            i += 1
    out = []
    for v, _, n in blocks:
        out += [v] * n
    return out


def fit(pairs, outlier_prob):
    knots = []
    for lo, hi in zip(EDGES, EDGES[1:]):
        sel = [(d, math.log(e)) for d, e in pairs if lo <= d < hi]
        if len(sel) < 40:
            continue
        ln = [x for _, x in sel]
        med = st.median(ln)
        mad = st.median([abs(x - med) for x in ln]) * 1.4826
        knots.append(dict(d=st.median([d for d, _ in sel]), mu=med, sigma=mad, n=len(sel)))
    mu = pava([k["mu"] for k in knots], [k["n"] for k in knots])
    sig = [k["sigma"] for k in knots]
    sig = [st.mean(sig[max(0, i - 1): i + 2]) for i in range(len(sig))]
    return {
        "outlier_prob": outlier_prob,
        "outlier_span_ms": 400.0,
        "knots": [
            {"dist_km": round(k["d"], 1), "mu": round(m, 4), "sigma": round(min(1.3, max(0.35, s)), 4), "n": k["n"]}
            for k, m, s in zip(knots, mu, sig)
        ],
    }


def main():
    src, dst = sys.argv[1], sys.argv[2]
    by_kind = {"datacenter": [], "eyeball": []}
    total = below_fibre = below_vacuum = 0
    for r in csv.DictReader(open(src)):
        d, t = float(r["dist_km"]), float(r["min_rtt_ms"])
        total += 1
        if t < 2 * d / 299.792458:
            below_vacuum += 1
        e = t - 2 * d / C_FIBRE
        if e <= 0:
            below_fibre += 1
            continue
        # Sources that are anchors sit in data centres; the rest are probes
        # on home and office connections.
        by_kind["datacenter" if r["src_is_anchor"] == "1" else "eyeball"].append((d, e))

    model = {
        "version": 2,
        "c_fibre_km_ms": round(C_FIBRE, 4),
        "datacenter": fit(by_kind["datacenter"], 0.03),
        "eyeball": fit(by_kind["eyeball"], 0.10),
        "provenance": {
            "source": "RIPE Atlas anchoring measurements (public), minimum RTT per source/target pair",
            "pairs": total,
            "datacenter_pairs": len(by_kind["datacenter"]),
            "eyeball_pairs": len(by_kind["eyeball"]),
            "fitted": time.strftime("%Y-%m-%d"),
            "below_fibre_bound": below_fibre,
            "below_vacuum_bound": below_vacuum,
        },
    }
    json.dump(model, open(dst, "w"), indent=1)
    print(f"{total} pairs; {below_fibre} ({100 * below_fibre / total:.3f} %) beat light in fibre, "
          f"{below_vacuum} beat light in vacuum (mislocated endpoints)")
    for name in ("datacenter", "eyeball"):
        print(name)
        for k in model[name]["knots"]:
            print(f"  {k['dist_km']:8.1f} km  median excess {math.exp(k['mu']):6.1f} ms  sigma {k['sigma']:.2f}  n={k['n']}")


if __name__ == "__main__":
    main()
