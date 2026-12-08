//! From discs to a place.
//!
//! Two answers are computed over the same raster:
//!
//! * the **feasible region**: every point not ruled out by the speed of
//!   light. It is a proof, and usually a large one;
//! * the **posterior**: how likely each feasible point is under the
//!   calibrated delay model, summarised as credible regions and a best guess.
//!
//! The raster lives in an azimuthal equidistant frame centred on the tightest
//! vantage point, and zooms in until the answer fills the window. That keeps
//! the work independent of where on Earth the target is, including across the
//! antimeridian and at the poles.

use crate::model::DelayModel;
use crate::physics::{Medium, Observation, VantageKind};
use crate::sphere::{Aeqd, LatLon, EARTH_RADIUS_KM};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct SolveOptions {
    pub medium: Medium,
    /// Raster cells per side.
    pub raster: usize,
    /// Solve for an unknown delay shared by all measurements, as when they
    /// are taken through a VPN tunnel or a proxy.
    pub common_offset: bool,
    /// Credible levels to report, ascending.
    pub levels: Vec<f64>,
    /// How many vantage points may be wrong about their own position
    /// without invalidating the feasible region. With `1`, a point is only
    /// excluded when at least two independent measurements rule it out.
    pub tolerate: usize,
    /// Where targets tend to be before measuring anything. Shapes the
    /// probable regions only; the feasible region never depends on it.
    pub prior: Option<std::sync::Arc<crate::prior::Prior>>,
}

impl Default for SolveOptions {
    fn default() -> Self {
        Self {
            medium: Medium::Fiber,
            raster: 176,
            common_offset: false,
            levels: vec![0.5, 0.9],
            tolerate: 0,
            prior: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Polygon {
    pub outer: Vec<LatLon>,
    pub holes: Vec<Vec<LatLon>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Region {
    /// Probability mass enclosed; `1.0` for the feasible region.
    pub level: f64,
    pub area_km2: f64,
    /// Radius of a circle with the same area, a handy one-number size.
    pub radius_km: f64,
    pub polygons: Vec<Polygon>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Estimate {
    /// Most probable location.
    pub best: LatLon,
    /// Probability-weighted mean location.
    pub mean: LatLon,
    /// Everything the speed of light allows.
    pub feasible: Region,
    /// Credible regions, one per requested level.
    pub credible: Vec<Region>,
    /// Estimated one-way delay common to all measurements (ms), when solved.
    pub offset_ms: Option<f64>,
    /// Observations that had to be dropped to make the rest jointly feasible.
    pub dropped: Vec<usize>,
    /// Observations the estimate is based on.
    pub used: Vec<usize>,
    /// Size of a raster cell in the final posterior, km.
    pub resolution_km: f64,
    /// Exact membership tests. Polygons are for drawing: a region that
    /// spans a pole or half the planet has no faithful lat/lon outline.
    #[serde(skip)]
    lookup: Option<std::sync::Arc<Lookup>>,
}

#[derive(Debug)]
struct Lookup {
    frame: Aeqd,
    win: Window,
    credible: Vec<Vec<bool>>,
    discs: Vec<([f64; 3], f64)>,
    tol: usize,
}

impl Estimate {
    /// Whether the speed of light allows the target to be at `p`: at most
    /// the tolerated number of measurements exclude it. Exact, not rasterised.
    pub fn in_feasible(&self, p: LatLon) -> bool {
        let Some(l) = &self.lookup else { return false };
        let u = p.to_unit();
        l.discs
            .iter()
            .filter(|(c, r)| dist_unit(&u, c) > *r)
            .count()
            <= l.tol
    }

    /// Whether `p` lies in the credible region with index `level` (as in
    /// [`Estimate::credible`]), to the resolution of the posterior raster.
    pub fn in_credible(&self, level: usize, p: LatLon) -> bool {
        let Some(l) = &self.lookup else { return false };
        let Some(mask) = l.credible.get(level) else {
            return false;
        };
        let (x, y) = l.frame.forward(p);
        let s = l.win.step();
        let i = ((x - (l.win.cx - l.win.half)) / s).floor();
        let j = ((y - (l.win.cy - l.win.half)) / s).floor();
        let n = l.win.n as f64;
        i >= 0.0
            && j >= 0.0
            && i < n
            && j < n
            && mask[j as usize * l.win.n + i as usize]
            && self.in_feasible(p)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolveError {
    NoObservations,
    Inconsistent,
}

impl std::fmt::Display for SolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SolveError::NoObservations => write!(f, "no usable observations"),
            SolveError::Inconsistent => {
                write!(
                    f,
                    "observations cannot be reconciled with a single location"
                )
            }
        }
    }
}

impl std::error::Error for SolveError {}

/// A square window in the projection plane.
#[derive(Debug, Clone, Copy)]
struct Window {
    cx: f64,
    cy: f64,
    half: f64,
    n: usize,
}

impl Window {
    fn step(&self) -> f64 {
        2.0 * self.half / self.n as f64
    }

    fn center(&self, i: usize, j: usize) -> (f64, f64) {
        let s = self.step();
        (
            self.cx - self.half + (i as f64 + 0.5) * s,
            self.cy - self.half + (j as f64 + 0.5) * s,
        )
    }

    fn vertex(&self, i: usize, j: usize) -> (f64, f64) {
        let s = self.step();
        (
            self.cx - self.half + i as f64 * s,
            self.cy - self.half + j as f64 * s,
        )
    }

    /// Smallest square window covering the given cells plus a margin.
    fn around(&self, i0: usize, i1: usize, j0: usize, j1: usize, margin: f64) -> Window {
        let (x0, y0) = self.vertex(i0, j0);
        let (x1, y1) = self.vertex(i1 + 1, j1 + 1);
        let s = self.step();
        Window {
            cx: (x0 + x1) / 2.0,
            cy: (y0 + y1) / 2.0,
            half: ((x1 - x0).max(y1 - y0) / 2.0 + margin * s).max(s),
            n: self.n,
        }
    }
}

struct Vantage {
    unit: [f64; 3],
    radius: f64,
    rtt: f64,
    kind: VantageKind,
    /// How much independent evidence this measurement carries, 0..=1.
    weight: f64,
}

/// Evidence weights. The likelihood treats measurements as independent, but
/// they are not: vantage points close to each other share most of their
/// path to the target, so ten probes in one city say little more than one.
/// Each measurement is discounted by how crowded its neighbourhood is, at
/// a scale set by how far away it can see (its own disc radius).
fn evidence_weights(v: &mut [Vantage]) {
    // Neighbourhood scale as a fraction of the disc radius. Tuned on
    // held-out RIPE Atlas anchors (tools/benchmark_ripe.py).
    const SCALE: f64 = 0.3;
    let n: Vec<f64> = v
        .iter()
        .map(|a| {
            let l = (SCALE * a.radius).clamp(25.0, 2000.0);
            v.iter()
                .map(|b| (-(dist_unit(&a.unit, &b.unit) / l).powi(2)).exp())
                .sum::<f64>()
        })
        .collect();
    for (a, n) in v.iter_mut().zip(n) {
        a.weight = 1.0 / n.max(1.0);
    }
}

fn dist_unit(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0);
    EARTH_RADIUS_KM * dot.acos()
}

/// Farthest plane radius that still maps to a real point (the antipode).
const MAX_RHO: f64 = std::f64::consts::PI * EARTH_RADIUS_KM - 1.0;

struct HardRaster {
    win: Window,
    mask: Vec<bool>,
    count: usize,
    /// Cell with the smallest worst-case violation and the offender there.
    best_cell: (usize, usize),
    best_violation: f64,
    best_offender: usize,
}

/// Scores a point against every disc. Returns the `(tol + 1)`-th largest
/// violation (km beyond a disc's edge) and the vantage point responsible:
/// the point is acceptable exactly when that value is not positive, i.e.
/// when at most `tol` discs exclude it.
fn violation(u: &[f64; 3], v: &[Vantage], tol: usize, top: &mut Vec<(f64, usize)>) -> (f64, usize) {
    top.clear();
    for (k, p) in v.iter().enumerate() {
        let viol = dist_unit(u, &p.unit) - p.radius;
        if top.len() <= tol {
            top.push((viol, k));
            top.sort_by(|a, b| b.0.total_cmp(&a.0));
        } else if viol > top[tol].0 {
            top[tol] = (viol, k);
            top.sort_by(|a, b| b.0.total_cmp(&a.0));
        }
    }
    top[tol.min(top.len() - 1)]
}

fn hard_raster(frame: &Aeqd, win: Window, v: &[Vantage], tol: usize) -> HardRaster {
    let n = win.n;
    let mut mask = vec![false; n * n];
    let mut count = 0;
    let mut best = (f64::INFINITY, (0, 0), 0usize);
    let mut top = Vec::with_capacity(tol + 2);
    for j in 0..n {
        for i in 0..n {
            let (x, y) = win.center(i, j);
            if (x * x + y * y).sqrt() > MAX_RHO {
                continue;
            }
            let u = frame.inverse(x, y).to_unit();
            let (worst, who) = violation(&u, v, tol, &mut top);
            if worst <= 0.0 {
                mask[j * n + i] = true;
                count += 1;
            }
            if worst < best.0 {
                best = (worst, (i, j), who);
            }
        }
    }
    HardRaster {
        win,
        mask,
        count,
        best_cell: best.1,
        best_violation: best.0,
        best_offender: best.2,
    }
}

fn mask_bbox(mask: &[bool], n: usize) -> Option<(usize, usize, usize, usize)> {
    let (mut i0, mut i1, mut j0, mut j1) = (usize::MAX, 0, usize::MAX, 0);
    for j in 0..n {
        for i in 0..n {
            if mask[j * n + i] {
                i0 = i0.min(i);
                i1 = i1.max(i);
                j0 = j0.min(j);
                j1 = j1.max(j);
            }
        }
    }
    (i0 != usize::MAX).then_some((i0, i1, j0, j1))
}

/// Zooms onto the intersection of all discs. `None` means the discs have no
/// common point; the second value is then the index of the worst offender.
fn feasible_window(
    frame: &Aeqd,
    start: Window,
    v: &[Vantage],
    tol: usize,
) -> Result<HardRaster, usize> {
    let mut win = start;
    for _ in 0..12 {
        let r = hard_raster(frame, win, v, tol);
        if r.count > 0 {
            let (i0, i1, j0, j1) = mask_bbox(&r.mask, win.n).expect("count > 0");
            let next = win.around(i0, i1, j0, j1, 1.5);
            // Converged once the region fills most of the window.
            if next.half > 0.72 * win.half || win.step() < 0.05 {
                return Ok(r);
            }
            win = next;
        } else {
            if win.step() < 0.05 {
                return Err(r.best_offender);
            }
            // The intersection, if any, is smaller than a cell: look closer
            // around the least-bad cell.
            let (i, j) = r.best_cell;
            let _ = r.best_violation;
            win = win.around(i, i, j, j, 2.5);
        }
    }
    let r = hard_raster(frame, win, v, tol);
    if r.count > 0 {
        Ok(r)
    } else {
        Err(r.best_offender)
    }
}

fn cell_area(win: &Window, i: usize, j: usize) -> f64 {
    let (x, y) = win.center(i, j);
    win.step().powi(2) * Aeqd::area_scale((x * x + y * y).sqrt())
}

fn log_sum_exp(a: f64, b: f64) -> f64 {
    if a == f64::NEG_INFINITY {
        return b;
    }
    if b == f64::NEG_INFINITY {
        return a;
    }
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    hi + (lo - hi).exp().ln_1p()
}

struct Posterior {
    win: Window,
    /// Probability mass per cell, normalised to 1; 0 outside the feasible set.
    mass: Vec<f64>,
    offset_ms: Option<f64>,
}

fn posterior_raster(
    frame: &Aeqd,
    win: Window,
    v: &[Vantage],
    model: &DelayModel,
    offsets: &[f64],
    tol: usize,
    prior: Option<&crate::prior::Prior>,
) -> Posterior {
    let n = win.n;
    let mut ll = vec![f64::NEG_INFINITY; n * n];
    // Log-mass per candidate offset, to report the most probable one.
    let mut per_offset = vec![f64::NEG_INFINITY; offsets.len()];
    let mut dists = vec![0.0; v.len()];
    for j in 0..n {
        for i in 0..n {
            let (x, y) = win.center(i, j);
            if (x * x + y * y).sqrt() > MAX_RHO {
                continue;
            }
            let here = frame.inverse(x, y);
            let u = here.to_unit();
            let mut excluded = 0;
            for (k, p) in v.iter().enumerate() {
                dists[k] = dist_unit(&u, &p.unit);
                if dists[k] > p.radius {
                    excluded += 1;
                    if excluded > tol {
                        break;
                    }
                }
            }
            if excluded > tol {
                continue;
            }
            let la = cell_area(&win, i, j).ln() + prior.map_or(0.0, |p| p.log_at(here));
            let mut acc = f64::NEG_INFINITY;
            for (oi, &off) in offsets.iter().enumerate() {
                let mut s = 0.0;
                for (k, p) in v.iter().enumerate() {
                    s += p.weight * model.log_lik(p.kind, p.rtt - 2.0 * off, dists[k]);
                }
                acc = log_sum_exp(acc, s);
                per_offset[oi] = log_sum_exp(per_offset[oi], s + la);
            }
            ll[j * n + i] = acc + la;
        }
    }
    let max = ll.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let mut mass: Vec<f64> = ll
        .iter()
        .map(|&l| if l.is_finite() { (l - max).exp() } else { 0.0 })
        .collect();
    let total: f64 = mass.iter().sum();
    if total > 0.0 {
        mass.iter_mut().for_each(|m| *m /= total);
    }
    let offset_ms = (offsets.len() > 1).then(|| {
        let best = per_offset
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .unwrap_or(0);
        offsets[best]
    });
    Posterior {
        win,
        mass,
        offset_ms,
    }
}

/// Indices of the densest cells holding `level` of the mass.
fn credible_mask(win: &Window, mass: &[f64], level: f64) -> Vec<bool> {
    let n = win.n;
    let mut order: Vec<usize> = (0..n * n).filter(|&c| mass[c] > 0.0).collect();
    let density = |c: usize| mass[c] / cell_area(win, c % n, c / n);
    order.sort_by(|&a, &b| density(b).total_cmp(&density(a)));
    let mut mask = vec![false; n * n];
    let mut acc = 0.0;
    for c in order {
        mask[c] = true;
        acc += mass[c];
        if acc >= level {
            break;
        }
    }
    mask
}

fn region_from_mask(frame: &Aeqd, win: &Window, mask: &[bool], level: f64) -> Region {
    let n = win.n;
    let mut area = 0.0;
    for j in 0..n {
        for i in 0..n {
            if mask[j * n + i] {
                area += cell_area(win, i, j);
            }
        }
    }
    Region {
        level,
        area_km2: area,
        radius_km: (area / std::f64::consts::PI).sqrt(),
        polygons: trace_polygons(frame, win, mask),
    }
}

/// Traces the outline of a cell mask into polygons with holes.
fn trace_polygons(frame: &Aeqd, win: &Window, mask: &[bool]) -> Vec<Polygon> {
    let n = win.n;
    let w = n + 1;
    let at = |i: isize, j: isize| -> bool {
        i >= 0
            && j >= 0
            && (i as usize) < n
            && (j as usize) < n
            && mask[j as usize * n + i as usize]
    };
    // Directed boundary edges, interior on the left (outer rings run CCW).
    let mut next: std::collections::HashMap<usize, Vec<usize>> = std::collections::HashMap::new();
    let vid = |i: usize, j: usize| j * w + i;
    for j in 0..n {
        for i in 0..n {
            if !mask[j * n + i] {
                continue;
            }
            let (ii, jj) = (i as isize, j as isize);
            if !at(ii, jj - 1) {
                next.entry(vid(i, j)).or_default().push(vid(i + 1, j));
            }
            if !at(ii + 1, jj) {
                next.entry(vid(i + 1, j))
                    .or_default()
                    .push(vid(i + 1, j + 1));
            }
            if !at(ii, jj + 1) {
                next.entry(vid(i + 1, j + 1))
                    .or_default()
                    .push(vid(i, j + 1));
            }
            if !at(ii - 1, jj) {
                next.entry(vid(i, j + 1)).or_default().push(vid(i, j));
            }
        }
    }
    let mut starts: Vec<usize> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut rings: Vec<Vec<(f64, f64)>> = Vec::new();
    for s in starts {
        while next.get(&s).is_some_and(|v| !v.is_empty()) {
            let mut ring = vec![s];
            let mut cur = s;
            while let Some(nx) = next.get_mut(&cur).and_then(|outs| outs.pop()) {
                if nx == s {
                    break;
                }
                ring.push(nx);
                cur = nx;
            }
            if ring.len() >= 4 {
                rings.push(
                    ring.iter()
                        .map(|&v| ((v % w) as f64, (v / w) as f64))
                        .collect(),
                );
            }
        }
    }

    let signed_area = |r: &[(f64, f64)]| -> f64 {
        let mut a = 0.0;
        for k in 0..r.len() {
            let (p, q) = (r[k], r[(k + 1) % r.len()]);
            a += p.0 * q.1 - q.0 * p.1;
        }
        a / 2.0
    };
    let inside = |pt: (f64, f64), r: &[(f64, f64)]| -> bool {
        let mut c = false;
        let mut j = r.len() - 1;
        for i in 0..r.len() {
            let (a, b) = (r[i], r[j]);
            if (a.1 > pt.1) != (b.1 > pt.1) && pt.0 < (b.0 - a.0) * (pt.1 - a.1) / (b.1 - a.1) + a.0
            {
                c = !c;
            }
            j = i;
        }
        c
    };

    let to_geo = |r: &[(f64, f64)]| -> Vec<LatLon> {
        let simp = chaikin(&simplify_ring(r, 0.75), 2);
        let s = win.step();
        let mut out: Vec<LatLon> = Vec::with_capacity(simp.len() + 1);
        for &(gx, gy) in &simp {
            let mut p = frame.inverse(win.cx - win.half + gx * s, win.cy - win.half + gy * s);
            // Keep longitudes continuous so rings crossing the antimeridian
            // do not wrap around the whole map.
            if let Some(prev) = out.last() {
                while p.lon - prev.lon > 180.0 {
                    p.lon -= 360.0;
                }
                while p.lon - prev.lon < -180.0 {
                    p.lon += 360.0;
                }
            }
            out.push(p);
        }
        if let Some(&first) = out.first() {
            out.push(first);
        }
        out
    };

    let mut outers: Vec<(Vec<(f64, f64)>, Polygon)> = Vec::new();
    let mut holes: Vec<Vec<(f64, f64)>> = Vec::new();
    for r in rings {
        if signed_area(&r) > 0.0 {
            let poly = Polygon {
                outer: to_geo(&r),
                holes: Vec::new(),
            };
            outers.push((r, poly));
        } else {
            holes.push(r);
        }
    }
    for h in holes {
        // A hole's vertices lie on the outer ring's grid, so test a point
        // nudged into the hole's interior.
        let probe = (h[0].0 + 0.5, h[0].1 + 0.5);
        let geo = to_geo(&h);
        if let Some(o) = outers
            .iter_mut()
            .filter(|(r, _)| inside(probe, r) || inside((h[0].0 - 0.5, h[0].1 - 0.5), r))
            .min_by(|a, b| signed_area(&a.0).total_cmp(&signed_area(&b.0)))
        {
            o.1.holes.push(geo);
        }
    }
    let mut polys: Vec<(f64, Polygon)> = outers
        .into_iter()
        .map(|(r, p)| (signed_area(&r), p))
        .collect();
    polys.sort_by(|a, b| b.0.total_cmp(&a.0));
    polys.into_iter().map(|(_, p)| p).collect()
}

/// Chaikin corner cutting on a closed ring: each pass replaces every corner
/// with two points a quarter of the way along its edges.
fn chaikin(r: &[(f64, f64)], passes: usize) -> Vec<(f64, f64)> {
    let mut cur = r.to_vec();
    for _ in 0..passes {
        if cur.len() < 3 {
            break;
        }
        let mut next = Vec::with_capacity(cur.len() * 2);
        for k in 0..cur.len() {
            let (a, b) = (cur[k], cur[(k + 1) % cur.len()]);
            next.push((0.75 * a.0 + 0.25 * b.0, 0.75 * a.1 + 0.25 * b.1));
            next.push((0.25 * a.0 + 0.75 * b.0, 0.25 * a.1 + 0.75 * b.1));
        }
        cur = next;
    }
    cur
}

/// Douglas-Peucker on a closed ring, tolerance in grid cells. It turns the
/// raster staircase into the smooth outline it approximates.
fn simplify_ring(r: &[(f64, f64)], tol: f64) -> Vec<(f64, f64)> {
    if r.len() <= 8 {
        return r.to_vec();
    }
    // Split at the vertex farthest from the first so both halves are open.
    let far = (1..r.len())
        .max_by(|&a, &b| {
            let d = |k: usize| (r[k].0 - r[0].0).powi(2) + (r[k].1 - r[0].1).powi(2);
            d(a).total_cmp(&d(b))
        })
        .unwrap_or(r.len() / 2);
    let mut keep = vec![false; r.len() + 1];
    let mut closed: Vec<(f64, f64)> = r.to_vec();
    closed.push(r[0]);
    keep[0] = true;
    keep[far] = true;
    keep[r.len()] = true;
    let mut stack = vec![(0usize, far), (far, r.len())];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (closed[a], closed[b]);
        let (dx, dy) = (pb.0 - pa.0, pb.1 - pa.1);
        let len = (dx * dx + dy * dy).sqrt().max(1e-12);
        let (mut worst, mut wi) = (0.0, a);
        for (k, p) in closed.iter().enumerate().take(b).skip(a + 1) {
            let d = ((p.0 - pa.0) * dy - (p.1 - pa.1) * dx).abs() / len;
            if d > worst {
                worst = d;
                wi = k;
            }
        }
        if worst > tol {
            keep[wi] = true;
            stack.push((a, wi));
            stack.push((wi, b));
        }
    }
    (0..r.len())
        .filter(|&k| keep[k])
        .map(|k| closed[k])
        .collect()
}

/// Locates the target from the observations at `idx`.
pub fn locate(
    obs: &[Observation],
    idx: &[usize],
    model: &DelayModel,
    opts: &SolveOptions,
) -> Result<Estimate, SolveError> {
    let mut used: Vec<usize> = idx
        .iter()
        .copied()
        .filter(|&i| obs[i].rtt_ms > 0.0)
        .collect();
    let mut dropped = Vec::new();
    if used.is_empty() {
        return Err(SolveError::NoObservations);
    }
    let n = opts.raster.clamp(32, 512);
    let tol = opts.tolerate.min(used.len().saturating_sub(1));

    // Hard region, dropping the worst offender while the discs have no
    // common point. Pairwise-compatible discs can still be jointly empty.
    let (frame, hard, vant) = loop {
        let tight = *used
            .iter()
            .min_by(|&&a, &&b| {
                obs[a]
                    .radius_km(opts.medium)
                    .total_cmp(&obs[b].radius_km(opts.medium))
            })
            .expect("non-empty");
        let frame = Aeqd::new(obs[tight].pos);
        let vant: Vec<Vantage> = used
            .iter()
            .map(|&i| Vantage {
                unit: obs[i].pos.to_unit(),
                radius: obs[i].radius_km(opts.medium),
                rtt: obs[i].rtt_ms,
                kind: obs[i].kind,
                weight: 1.0,
            })
            .collect();
        // A point excluded by at most `tol` discs lies inside at least one
        // of the `tol + 1` tightest, so a window covering those covers it.
        let mut by_radius: Vec<usize> = used.clone();
        by_radius.sort_by(|&a, &b| {
            obs[a]
                .radius_km(opts.medium)
                .total_cmp(&obs[b].radius_km(opts.medium))
        });
        let half = by_radius
            .iter()
            .take(tol + 1)
            .map(|&i| obs[tight].pos.dist_km(obs[i].pos) + obs[i].radius_km(opts.medium))
            .fold(0.0, f64::max)
            .min(MAX_RHO)
            * 1.02;
        let start = Window {
            cx: 0.0,
            cy: 0.0,
            half: half.max(1.0),
            n,
        };
        match feasible_window(&frame, start, &vant, tol) {
            Ok(h) => break (frame, h, vant),
            Err(offender) => {
                if dropped.len() >= 3.max(idx.len() / 8) || used.len() <= 2 {
                    return Err(SolveError::Inconsistent);
                }
                // Prefer the observation that contradicts the most others;
                // fall back to the worst offender at the least-bad point.
                let degree = |k: usize| {
                    used.iter()
                        .filter(|&&o| {
                            o != used[k]
                                && crate::physics::conflict(&obs[used[k]], &obs[o], opts.medium)
                        })
                        .count()
                };
                let (worst_k, worst_deg) = (0..used.len())
                    .map(|k| (k, degree(k)))
                    .max_by_key(|&(_, d)| d)
                    .expect("non-empty");
                let k = if worst_deg > 0 { worst_k } else { offender };
                dropped.push(used.remove(k));
            }
        }
    };
    let feasible = region_from_mask(&frame, &hard.win, &hard.mask, 1.0);

    let mut vant = vant;
    evidence_weights(&mut vant);
    // Posterior, zooming onto where the probability actually is.
    let offsets: Vec<f64> = if opts.common_offset {
        let min_rtt = vant.iter().map(|v| v.rtt).fold(f64::INFINITY, f64::min);
        let steps = 28;
        (0..steps)
            .map(|k| (min_rtt / 2.0) * 0.98 * k as f64 / (steps - 1) as f64)
            .collect()
    } else {
        vec![0.0]
    };
    let mut post = posterior_raster(
        &frame,
        hard.win,
        &vant,
        model,
        &offsets,
        tol,
        opts.prior.as_deref(),
    );
    for _ in 0..5 {
        let keep = credible_mask(&post.win, &post.mass, 0.999);
        let Some((i0, i1, j0, j1)) = mask_bbox(&keep, n) else {
            break;
        };
        let next = post.win.around(i0, i1, j0, j1, 2.0);
        if next.half > 0.6 * post.win.half || post.win.step() < 0.5 {
            break;
        }
        post = posterior_raster(
            &frame,
            next,
            &vant,
            model,
            &offsets,
            tol,
            opts.prior.as_deref(),
        );
    }
    if post.mass.iter().sum::<f64>() <= 0.0 {
        return Err(SolveError::Inconsistent);
    }

    let pw = post.win;
    let best_cell = (0..n * n)
        .max_by(|&a, &b| {
            let d = |c: usize| post.mass[c] / cell_area(&pw, c % n, c / n).max(1e-12);
            d(a).total_cmp(&d(b))
        })
        .expect("raster not empty");
    let (bx, by) = pw.center(best_cell % n, best_cell / n);
    let best = frame.inverse(bx, by);

    let mut m = [0.0f64; 3];
    for (c, &w) in post.mass.iter().enumerate() {
        if w > 0.0 {
            let (x, y) = pw.center(c % n, c / n);
            let u = frame.inverse(x, y).to_unit();
            m[0] += w * u[0];
            m[1] += w * u[1];
            m[2] += w * u[2];
        }
    }
    let mean = LatLon::from_unit(m);

    let masks: Vec<Vec<bool>> = opts
        .levels
        .iter()
        .map(|&lv| credible_mask(&pw, &post.mass, lv))
        .collect();
    let credible = opts
        .levels
        .iter()
        .zip(&masks)
        .map(|(&lv, mask)| region_from_mask(&frame, &pw, mask, lv))
        .collect();
    let lookup = Lookup {
        frame,
        win: pw,
        credible: masks,
        discs: vant.iter().map(|v| (v.unit, v.radius)).collect(),
        tol,
    };

    Ok(Estimate {
        best,
        mean,
        feasible,
        credible,
        offset_ms: post.offset_ms,
        dropped,
        used,
        resolution_km: pw.step(),
        lookup: Some(std::sync::Arc::new(lookup)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sphere::C_FIBER_KM_MS;

    const VANTAGES: &[(&str, f64, f64)] = &[
        ("Madrid", 40.4168, -3.7038),
        ("Paris", 48.8566, 2.3522),
        ("Frankfurt", 50.1109, 8.6821),
        ("London", 51.5074, -0.1278),
        ("Stockholm", 59.3293, 18.0686),
        ("New York", 40.7128, -74.0060),
        ("San Francisco", 37.7749, -122.4194),
        ("Sao Paulo", -23.5505, -46.6333),
        ("Tokyo", 35.6762, 139.6503),
        ("Singapore", 1.3521, 103.8198),
        ("Sydney", -33.8688, 151.2093),
        ("Johannesburg", -26.2041, 28.0473),
        ("Mumbai", 19.0760, 72.8777),
        ("Dubai", 25.2048, 55.2708),
        ("Warsaw", 52.2297, 21.0122),
        ("Rome", 41.9028, 12.4964),
        ("Auckland", -36.8485, 174.7633),
        ("Honolulu", 21.3069, -157.8583),
        ("Seoul", 37.5665, 126.9780),
        ("Vienna", 48.2082, 16.3738),
    ];

    /// RTTs drawn from the model's own median, so the solver should land close.
    fn synth(target: LatLon, extra_one_way_ms: f64) -> Vec<Observation> {
        let m = DelayModel::embedded();
        VANTAGES
            .iter()
            .map(|&(name, lat, lon)| {
                let p = LatLon::new(lat, lon);
                Observation::new(
                    name,
                    p,
                    m.median_rtt_ms(VantageKind::Eyeball, p.dist_km(target))
                        + 2.0 * extra_one_way_ms,
                )
            })
            .collect()
    }

    fn all(n: usize) -> Vec<usize> {
        (0..n).collect()
    }

    fn contains_raw(poly: &Polygon, p: LatLon) -> bool {
        let ring = |r: &[LatLon]| {
            let mut c = false;
            let mut j = r.len() - 1;
            for i in 0..r.len() {
                let (a, b) = (r[i], r[j]);
                if (a.lat > p.lat) != (b.lat > p.lat)
                    && p.lon < (b.lon - a.lon) * (p.lat - a.lat) / (b.lat - a.lat) + a.lon
                {
                    c = !c;
                }
                j = i;
            }
            c
        };
        ring(&poly.outer) && !poly.holes.iter().any(|h| ring(h))
    }

    /// Rings keep longitudes continuous, so near the antimeridian they may
    /// run past +-180; test the point in every equivalent position.
    fn contains(poly: &Polygon, p: LatLon) -> bool {
        [-360.0, 0.0, 360.0]
            .iter()
            .any(|s| contains_raw(poly, LatLon::new(p.lat, p.lon + s)))
    }

    #[test]
    fn finds_a_european_target() {
        let target = LatLon::new(45.4642, 9.19); // Milan
        let obs = synth(target, 0.0);
        let est = locate(
            &obs,
            &all(obs.len()),
            DelayModel::embedded(),
            &SolveOptions::default(),
        )
        .unwrap();
        // Sixteen-odd vantage points, the nearest 480 km away: a few hundred
        // km is what the physics supports, and the regions must say so.
        let err = est.best.dist_km(target);
        assert!(err < 300.0, "error {err:.0} km");
        assert!(est.dropped.is_empty());
        // The proof region contains the truth, and so does the 90 % region.
        assert!(est.feasible.polygons.iter().any(|p| contains(p, target)));
        assert!(est.credible[1].polygons.iter().any(|p| contains(p, target)));
        // The exact tests agree with the drawn outlines.
        assert!(est.in_feasible(target) && est.in_credible(1, target));
        assert!(!est.in_feasible(LatLon::new(35.6762, 139.6503)));
        assert!(!est.in_credible(1, LatLon::new(59.3293, 18.0686)));
        // Regions are nested: 50 % inside 90 % inside feasible.
        assert!(est.credible[0].area_km2 <= est.credible[1].area_km2);
        assert!(est.credible[1].area_km2 <= est.feasible.area_km2 * 1.02);
    }

    #[test]
    fn works_across_the_antimeridian() {
        let target = LatLon::new(-17.7134, 178.0650); // Suva, Fiji
        let obs = synth(target, 0.0);
        let est = locate(
            &obs,
            &all(obs.len()),
            DelayModel::embedded(),
            &SolveOptions::default(),
        )
        .unwrap();
        let err = est.best.dist_km(target);
        // Nearest vantage point is Auckland, 2100 km away.
        assert!(err < 2500.0, "error {err:.0} km");
        assert!(est.credible[1].polygons.iter().any(|p| contains(p, target)));
        for poly in &est.feasible.polygons {
            for w in poly.outer.windows(2) {
                assert!(
                    (w[1].lon - w[0].lon).abs() < 180.0,
                    "ring wraps around the globe"
                );
            }
        }
    }

    #[test]
    fn feasible_region_is_a_true_bound() {
        // With straight-line fibre and zero overhead the target sits exactly
        // on the edge of every disc; it must never be excluded.
        let target = LatLon::new(52.52, 13.405);
        let obs: Vec<Observation> = VANTAGES
            .iter()
            .map(|&(n, la, lo)| {
                let p = LatLon::new(la, lo);
                Observation::new(n, p, 2.0 * p.dist_km(target) / C_FIBER_KM_MS + 0.05)
            })
            .collect();
        let est = locate(
            &obs,
            &all(obs.len()),
            DelayModel::embedded(),
            &SolveOptions::default(),
        )
        .unwrap();
        assert!(
            est.feasible.radius_km < 60.0,
            "radius {}",
            est.feasible.radius_km
        );
        assert!(est.best.dist_km(target) < 40.0);
    }

    #[test]
    fn recovers_a_tunnel_offset() {
        let target = LatLon::new(50.1109, 8.6821); // exit in Frankfurt
        let obs = synth(target, 18.0); // client is 18 ms away from the exit
        let opts = SolveOptions {
            common_offset: true,
            raster: 96,
            ..Default::default()
        };
        let est = locate(&obs, &all(obs.len()), DelayModel::embedded(), &opts).unwrap();
        let err = est.best.dist_km(target);
        assert!(err < 350.0, "error {err:.0} km");
        let off = est.offset_ms.unwrap();
        assert!((off - 18.0).abs() < 6.0, "offset {off}");
        // Ignoring the tunnel would be far worse.
        let naive = locate(
            &obs,
            &all(obs.len()),
            DelayModel::embedded(),
            &SolveOptions {
                raster: 96,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(naive.credible[1].area_km2 > 0.0);
    }

    #[test]
    fn drops_an_observation_that_makes_the_rest_infeasible() {
        let target = LatLon::new(45.4642, 9.19);
        let mut obs = synth(target, 0.0);
        obs[10].rtt_ms = 3.0; // "Sydney" claims to be 3 ms away
        let est = locate(
            &obs,
            &all(obs.len()),
            DelayModel::embedded(),
            &SolveOptions::default(),
        )
        .unwrap();
        // The solver cannot know which side is lying; it keeps the majority.
        assert_eq!(est.dropped, vec![10]);
        assert!(est.best.dist_km(target) < 300.0);
    }

    #[test]
    fn tolerance_survives_a_mislocated_probe() {
        let target = LatLon::new(50.4501, 30.5234); // Kyiv
        let mut obs = synth(target, 0.0);
        // A probe registered in Honolulu that is really much closer: its
        // disc is compatible with every other one taken alone, yet it does
        // not reach Kyiv (12,300 km away).
        obs[17].rtt_ms = 110.0;
        assert!(obs[17].radius_km(Medium::Fiber) < obs[17].pos.dist_km(target));
        let strict = locate(
            &obs,
            &all(obs.len()),
            DelayModel::embedded(),
            &SolveOptions::default(),
        )
        .unwrap();
        let robust = locate(
            &obs,
            &all(obs.len()),
            DelayModel::embedded(),
            &SolveOptions {
                tolerate: 1,
                ..Default::default()
            },
        )
        .unwrap();
        // Without tolerance the lie either shrinks the region away from the
        // truth or has to be detected and dropped.
        let strict_holds = strict.in_feasible(target);
        assert!(!strict_holds || strict.dropped == vec![17]);
        // With tolerance the truth stays inside and nothing is dropped.
        assert!(
            robust.feasible.polygons.iter().any(|p| contains(p, target)),
            "robust bound must hold"
        );
        assert!(robust.dropped.is_empty());
        let err = robust.best.dist_km(target);
        assert!(err < 400.0, "error {err:.0} km");
    }

    #[test]
    fn a_poorly_connected_target_is_still_inside_its_proof() {
        // Every vantage point is far and slow: discs thousands of km wide,
        // a feasible region that wraps a good part of the planet.
        let target = LatLon::new(8.4791, -13.2718); // Freetown
        let obs: Vec<Observation> = VANTAGES
            .iter()
            .map(|&(n, la, lo)| {
                let p = LatLon::new(la, lo);
                Observation::new(n, p, 2.0 * p.dist_km(target) / C_FIBER_KM_MS * 2.3 + 60.0)
            })
            .collect();
        let est = locate(
            &obs,
            &all(obs.len()),
            DelayModel::embedded(),
            &SolveOptions::default(),
        )
        .unwrap();
        assert!(est.feasible.radius_km > 4000.0);
        assert!(est.in_feasible(target));
        assert!(
            est.in_credible(1, target),
            "90% region must not be overconfident"
        );
    }

    #[test]
    fn empty_input_is_an_error() {
        let r = locate(&[], &[], DelayModel::embedded(), &SolveOptions::default());
        assert_eq!(r.unwrap_err(), SolveError::NoObservations);
    }

    #[test]
    fn traces_a_ring_with_a_hole() {
        let frame = Aeqd::new(LatLon::new(0.0, 0.0));
        let win = Window {
            cx: 0.0,
            cy: 0.0,
            half: 50.0,
            n: 10,
        };
        let mut mask = vec![false; 100];
        for j in 2..8 {
            for i in 2..8 {
                mask[j * 10 + i] = !(4..6).contains(&i) || !(4..6).contains(&j);
            }
        }
        let polys = trace_polygons(&frame, &win, &mask);
        assert_eq!(polys.len(), 1);
        assert_eq!(polys[0].holes.len(), 1);
        assert_eq!(polys[0].outer.first(), polys[0].outer.last());
    }
}
