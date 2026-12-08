//! Turning the solver's output into something a person can act on.

use crate::geoip::Claim;
use crate::places;
use crate::termmap::{Ink, Map};
use serde::Serialize;
use serde_json::{json, Value};
use speedoflie_core::sphere::C_VACUUM_KM_MS;
#[cfg(test)]
use speedoflie_core::VantageKind;
use speedoflie_core::{
    analyse, locate, speed_check, DelayModel, LatLon, Medium, Observation, Region, SolveOptions,
    Topology,
};

#[derive(Debug, Clone, Serialize)]
pub struct Target {
    /// What the user asked for.
    pub input: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    /// Network operator, as reported by the GeoIP databases.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    /// How round-trip times were obtained.
    pub method: String,
    /// Where the measurements were taken from.
    pub vantage: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Used to compute the estimate.
    Used,
    /// Incompatible with the other measurements and set aside.
    Outlier,
    /// Part of the proof that the address is in several places.
    Witness,
}

#[derive(Debug, Clone, Serialize)]
pub struct ObsOut {
    pub id: String,
    pub lat: f64,
    pub lon: f64,
    pub rtt_ms: f64,
    /// The target is provably within this distance of the vantage point.
    pub radius_km: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    pub role: Role,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlaceOut {
    pub name: String,
    pub country: String,
    pub distance_km: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct EstimateOut {
    pub best: LatLon,
    pub mean: LatLon,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceOut>,
    /// Largest cities inside the 90 % region.
    pub cities: Vec<String>,
    pub feasible: Region,
    pub credible: Vec<Region>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset_ms: Option<f64>,
    pub resolution_km: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SiteOut {
    pub place: String,
    pub lat: f64,
    pub lon: f64,
    pub rtt_ms: f64,
    pub radius_km: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnycastOut {
    /// Proven lower bound on the number of physical locations.
    pub min_sites: usize,
    pub conflict_pairs: usize,
    pub sites: Vec<SiteOut>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Inside the 90 % region.
    Consistent,
    /// Physically possible, but not where the evidence points.
    Unlikely,
    /// One vantage point rules it out.
    Contradicted,
    /// Two or more independent vantage points rule it out.
    Impossible,
    /// The address is anycast: it has no single location to check.
    NotApplicable,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClaimOut {
    pub source: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    pub lat: f64,
    pub lon: f64,
    pub verdict: Verdict,
    /// Distance from the claimed place to the best estimate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance_km: Option<f64>,
    /// Speed a signal would need for the claim to hold, as a multiple of c.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_c: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worst_probe: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worst_probe_rtt_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worst_probe_distance_km: Option<f64>,
    /// Vantage points whose measurement the claim violates.
    pub violations: usize,
    /// Whether the claimed place is inside the feasible region.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_feasible: Option<bool>,
    /// Whether it is inside the widest credible region.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_credible: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub tool: &'static str,
    pub version: &'static str,
    pub generated_unix: u64,
    pub mode: String,
    pub target: Target,
    pub medium: Medium,
    /// Vantage points allowed to be wrong before a location is ruled out.
    pub tolerate: usize,
    pub topology: Topology,
    pub headline: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimate: Option<EstimateOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anycast: Option<AnycastOut>,
    pub claims: Vec<ClaimOut>,
    pub observations: Vec<ObsOut>,
    /// Vantage points that got no answer from the target.
    pub silent_probes: usize,
    pub notes: Vec<String>,
}

impl Report {
    /// True when a claim is ruled out by the speed of light.
    pub fn lie_detected(&self) -> bool {
        self.claims.iter().any(|c| c.verdict == Verdict::Impossible)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build(
    mode: &str,
    target: Target,
    obs: &[Observation],
    silent: usize,
    claims: &[Claim],
    opts: &SolveOptions,
    model: &DelayModel,
    mut notes: Vec<String>,
) -> Report {
    let cons = analyse(obs, opts.medium);
    let mut roles = vec![Role::Used; obs.len()];
    for &i in &cons.outliers {
        roles[i] = Role::Outlier;
    }

    let mut estimate = None;
    let mut solved: Option<speedoflie_core::Estimate> = None;
    let mut anycast = None;
    let mut used: Vec<usize> = Vec::new();

    match cons.topology {
        Topology::Anycast => {
            for &i in &cons.witnesses {
                roles[i] = Role::Witness;
            }
            let mut sites: Vec<SiteOut> = cons
                .witnesses
                .iter()
                .map(|&i| SiteOut {
                    place: obs[i].place(),
                    lat: obs[i].pos.lat,
                    lon: obs[i].pos.lon,
                    rtt_ms: obs[i].rtt_ms,
                    radius_km: obs[i].radius_km(opts.medium),
                })
                .collect();
            sites.sort_by(|a, b| a.rtt_ms.total_cmp(&b.rtt_ms));
            anycast = Some(AnycastOut {
                min_sites: cons.min_sites(),
                conflict_pairs: cons.conflict_pairs,
                sites,
            });
        }
        Topology::Unicast => match locate(obs, &cons.inliers, model, opts) {
            Ok(est) => {
                for &i in &est.dropped {
                    roles[i] = Role::Outlier;
                }
                used = est.used.clone();
                // Name the estimate after the largest city in the 50 % region,
                // then the 90 % one: servers live where people do. Only when
                // neither holds a city do we fall back to the nearest one.
                let last = est.credible.len().saturating_sub(1);
                let place = (0..est.credible.len())
                    .find_map(|lv| {
                        places::cities_where(|p| est.in_credible(lv, p), 1)
                            .into_iter()
                            .next()
                    })
                    .map(|c| (c, c.pos.dist_km(est.best)))
                    .or_else(|| places::describe(est.best))
                    .map(|(c, d)| PlaceOut {
                        name: c.name.to_owned(),
                        country: c.country.to_owned(),
                        distance_km: d,
                    });
                // The largest cities in the 90 % region, nearest first.
                let mut cities = places::cities_where(|p| est.in_credible(last, p), 4);
                cities.sort_by(|a, b| a.pos.dist_km(est.best).total_cmp(&b.pos.dist_km(est.best)));
                let cities = cities
                    .into_iter()
                    .map(|c| format!("{}, {}", c.name, c.country))
                    .collect();
                solved = Some(est.clone());
                estimate = Some(EstimateOut {
                    best: est.best,
                    mean: est.mean,
                    place,
                    cities,
                    feasible: est.feasible,
                    credible: est.credible,
                    offset_ms: est.offset_ms,
                    resolution_km: est.resolution_km,
                });
            }
            Err(e) => notes.push(format!("Could not compute a location: {e}.")),
        },
    }

    let outliers: Vec<&Observation> = roles
        .iter()
        .zip(obs)
        .filter(|(r, _)| **r == Role::Outlier)
        .map(|(_, o)| o)
        .collect();
    if !outliers.is_empty() {
        let names: Vec<String> = outliers.iter().take(4).map(|o| o.place()).collect();
        notes.push(format!(
            "{} vantage point{} contradicted the rest and {} set aside ({}{}). Their registered position is probably wrong.",
            outliers.len(),
            if outliers.len() == 1 { "" } else { "s" },
            if outliers.len() == 1 { "was" } else { "were" },
            names.join("; "),
            if outliers.len() > 4 { "; ..." } else { "" }
        ));
    }

    let claims_out: Vec<ClaimOut> = claims
        .iter()
        .map(|c| {
            let base = ClaimOut {
                source: c.source.clone(),
                label: c.label.clone(),
                country: c.country.clone(),
                lat: c.pos.lat,
                lon: c.pos.lon,
                verdict: Verdict::NotApplicable,
                distance_km: None,
                required_c: None,
                worst_probe: None,
                worst_probe_rtt_ms: None,
                worst_probe_distance_km: None,
                violations: 0,
                in_feasible: None,
                in_credible: None,
            };
            let Some(est) = &estimate else { return base };
            let Some(sc) = speed_check(obs, &used, c.pos, opts.medium) else {
                return base;
            };
            let core = solved.as_ref().expect("an estimate implies a solution");
            let in90 = core.in_credible(core.credible.len().saturating_sub(1), c.pos);
            let in_feasible = core.in_feasible(c.pos);
            // "Impossible" is reserved for claims outside the feasible
            // region, which takes at least two independent measurements.
            let needed = (opts.tolerate + 1).max(2);
            let verdict = match sc.violations {
                0 if in90 => Verdict::Consistent,
                0 => Verdict::Unlikely,
                v if v < needed => Verdict::Contradicted,
                _ => Verdict::Impossible,
            };
            ClaimOut {
                verdict,
                distance_km: Some(est.best.dist_km(c.pos)),
                required_c: Some(sc.fraction_of_c),
                worst_probe: Some(obs[sc.worst].place()),
                worst_probe_rtt_ms: Some(obs[sc.worst].rtt_ms),
                worst_probe_distance_km: Some(sc.distance_km),
                violations: sc.violations,
                in_feasible: Some(in_feasible),
                in_credible: Some(in90),
                ..base
            }
        })
        .collect();

    let headline = headline(&estimate, &anycast, &claims_out);
    let observations = obs
        .iter()
        .zip(&roles)
        .map(|(o, &role)| ObsOut {
            id: o.id.clone(),
            lat: o.pos.lat,
            lon: o.pos.lon,
            rtt_ms: o.rtt_ms,
            radius_km: o.radius_km(opts.medium),
            city: o.city.clone(),
            country: o.country.clone(),
            network: o.network.clone(),
            role,
        })
        .collect();

    Report {
        tool: "speedoflie",
        version: env!("CARGO_PKG_VERSION"),
        generated_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        mode: mode.to_owned(),
        target,
        medium: opts.medium,
        tolerate: opts.tolerate,
        topology: cons.topology,
        headline,
        estimate,
        anycast,
        claims: claims_out,
        observations,
        silent_probes: silent,
        notes,
    }
}

fn place_text(e: &EstimateOut) -> String {
    let r90 = e.credible.last().map(|r| r.radius_km).unwrap_or(0.0);
    match &e.place {
        // The named city is inside the region the evidence supports.
        Some(p) if p.distance_km <= r90.max(25.0) * 1.5 => format!("{}, {}", p.name, p.country),
        Some(p) => format!("{:.0} km from {}, {}", p.distance_km, p.name, p.country),
        None => format!("{:.2}, {:.2}", e.best.lat, e.best.lon),
    }
}

fn headline(est: &Option<EstimateOut>, any: &Option<AnycastOut>, claims: &[ClaimOut]) -> String {
    if let Some(a) = any {
        return format!(
            "Anycast. This address answers from at least {} places at once.",
            a.min_sites
        );
    }
    let Some(e) = est else {
        return "No location could be established.".into();
    };
    let here = place_text(e);
    let worst = claims.iter().max_by_key(|c| match c.verdict {
        Verdict::Impossible => 4,
        Verdict::Contradicted => 3,
        Verdict::Unlikely => 2,
        Verdict::Consistent => 1,
        Verdict::NotApplicable => 0,
    });
    let who = |c: &ClaimOut| {
        if c.source == "claim" {
            "The claim".to_owned()
        } else {
            c.source.clone()
        }
    };
    match worst {
        Some(c) if c.verdict == Verdict::Impossible => format!(
            "{} says {}. That is physically impossible; the evidence points to {}.",
            who(c),
            c.label,
            here
        ),
        Some(c) if c.verdict == Verdict::Contradicted => format!(
            "{} says {}. One vantage point rules that out; the evidence points to {}.",
            who(c),
            c.label,
            here
        ),
        Some(c) if c.verdict == Verdict::Unlikely => format!(
            "{} says {}. Possible, but the evidence points to {}, {:.0} km away.",
            who(c),
            c.label,
            here,
            c.distance_km.unwrap_or(0.0)
        ),
        Some(c) if c.verdict == Verdict::Consistent => {
            format!(
                "Physics agrees with {}: the target is around {}.",
                who(c).replace("The claim", "the claim"),
                here
            )
        }
        _ => format!("The target is around {}.", here),
    }
}

// ---------------------------------------------------------------- terminal

pub struct Style {
    pub color: bool,
    pub width: usize,
}

impl Style {
    fn paint(&self, code: &str, s: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_owned()
        }
    }
    fn dim(&self, s: &str) -> String {
        self.paint("38;5;245", s)
    }
    fn bold(&self, s: &str) -> String {
        self.paint("1", s)
    }
}

fn km(v: f64) -> String {
    let r = v.round() as i64;
    let s = r.abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{}{} km", if r < 0 { "-" } else { "" }, out)
}

fn area(v: f64) -> String {
    if v >= 1e6 {
        format!("{:.1} million km²", v / 1e6)
    } else {
        format!("{} km²", km(v).trim_end_matches(" km"))
    }
}

fn coord(p: LatLon) -> String {
    format!(
        "{:.2}°{} {:.2}°{}",
        p.lat.abs(),
        if p.lat >= 0.0 { 'N' } else { 'S' },
        p.lon.abs(),
        if p.lon >= 0.0 { 'E' } else { 'W' }
    )
}

pub fn render_text(r: &Report, st: &Style) -> String {
    let mut o = String::new();
    let label = |s: &str| st.dim(&format!("  {s:<14}"));
    let cont = " ".repeat(16);

    let used = r
        .observations
        .iter()
        .filter(|x| x.role != Role::Outlier)
        .count();
    let mut head = match &r.target.ip {
        Some(ip) if *ip != r.target.input => format!("{} ({})", r.target.input, ip),
        _ => r.target.input.clone(),
    };
    if let Some(op) = &r.target.operator {
        head.push_str(&format!(" · {op}"));
    }
    head.push_str(&format!(" · {} vantage points · {}", used, r.target.method));
    o.push('\n');
    o.push_str(&format!(
        "  {} {}\n\n",
        st.bold("speedoflie"),
        st.dim(&head)
    ));

    match (&r.estimate, &r.anycast) {
        (_, Some(a)) => {
            o.push_str(&format!(
                "{}{}\n",
                label("PHYSICS SAYS"),
                st.paint(
                    "1;38;5;213",
                    &format!("anycast: at least {} physical locations", a.min_sites)
                )
            ));
            o.push_str(&format!(
                "{cont}{}\n",
                st.dim(&format!(
                    "{} pairs of vantage points got answers too fast to come from the same machine",
                    a.conflict_pairs
                ))
            ));
            if !r.claims.is_empty() {
                o.push('\n');
                for c in &r.claims {
                    o.push_str(&format!(
                        "{}{}  {}\n",
                        label("GEOIP SAYS"),
                        c.label,
                        st.dim(&format!(
                            "({}) one pin on a map cannot describe this address",
                            c.source
                        ))
                    ));
                }
            }
        }
        (Some(e), None) => {
            o.push_str(&format!(
                "{}{}  {}\n",
                label("PHYSICS SAYS"),
                st.paint("1;38;5;231", &format!("around {}", place_text(e))),
                st.dim(&coord(e.best))
            ));
            let mut parts = Vec::new();
            for c in &e.credible {
                parts.push(format!(
                    "{:.0}% within {}",
                    c.level * 100.0,
                    km(c.radius_km)
                ));
            }
            if !parts.is_empty() {
                o.push_str(&format!("{cont}{}\n", parts.join(" · ")));
            }
            o.push_str(&format!(
                "{cont}{}\n",
                st.paint(
                    "38;5;220",
                    &format!(
                        "proven to be inside {} (speed of light in {})",
                        area(e.feasible.area_km2),
                        medium_name(r.medium)
                    )
                )
            ));
            if r.tolerate > 0 {
                o.push_str(&format!(
                    "{cont}{}\n",
                    st.dim(&format!("every point outside is ruled out by at least {} independent vantage points", r.tolerate + 1))
                ));
            }
            if let Some(off) = e.offset_ms {
                o.push_str(&format!(
                    "{cont}{}\n",
                    st.dim(&format!(
                        "{:.1} ms of every round trip is spent before the exit: you are at most {} from it",
                        off * 2.0,
                        km(off * r.medium.km_per_ms())
                    ))
                ));
            }
            if e.cities.len() > 1 {
                o.push_str(&format!(
                    "{cont}{}\n",
                    st.dim(&format!("candidates: {}", e.cities.join(" · ")))
                ));
            }
            for c in &r.claims {
                o.push('\n');
                let (mark, code, word) = match c.verdict {
                    Verdict::Consistent => ("✓", "1;38;5;46", "CONSISTENT"),
                    Verdict::Unlikely => ("?", "1;38;5;220", "POSSIBLE, NOT LIKELY"),
                    Verdict::Contradicted => ("✗", "1;38;5;208", "CONTRADICTED"),
                    Verdict::Impossible => ("✗", "1;38;5;196", "IMPOSSIBLE"),
                    Verdict::NotApplicable => ("-", "38;5;245", "NOT CHECKED"),
                };
                let who = if c.source == "claim" {
                    "CLAIM".to_owned()
                } else {
                    "GEOIP SAYS".to_owned()
                };
                let src = if c.source == "claim" {
                    String::new()
                } else {
                    format!(" ({})", c.source)
                };
                o.push_str(&format!(
                    "{}{}{}  {}\n",
                    label(&who),
                    c.label,
                    st.dim(&src),
                    st.paint(code, &format!("{mark} {word}"))
                ));
                match c.verdict {
                    Verdict::Impossible | Verdict::Contradicted => {
                        let need = c.required_c.unwrap_or(0.0);
                        let speed = if need >= 1.0 {
                            format!("{need:.1}× the speed of light")
                        } else {
                            format!(
                                "{:.0}% of the speed of light; fibre manages {:.0}%",
                                need * 100.0,
                                r.medium.km_per_ms() / C_VACUUM_KM_MS * 100.0
                            )
                        };
                        o.push_str(&format!(
                            "{cont}{} answered in {:.1} ms from {} away.\n{cont}For that, the signal would need {}.\n",
                            c.worst_probe.as_deref().unwrap_or("a probe"),
                            c.worst_probe_rtt_ms.unwrap_or(0.0),
                            km(c.worst_probe_distance_km.unwrap_or(0.0)),
                            speed
                        ));
                        if c.violations > 1 {
                            o.push_str(&format!(
                                "{cont}{}\n",
                                st.dim(&format!(
                                    "{} vantage points independently rule it out",
                                    c.violations
                                ))
                            ));
                        }
                    }
                    Verdict::Unlikely => {
                        o.push_str(&format!(
                            "{cont}{}\n",
                            st.dim(&format!("not ruled out by light speed, but {} from the best estimate and outside the 90% region", km(c.distance_km.unwrap_or(0.0))))
                        ));
                    }
                    Verdict::Consistent => {
                        o.push_str(&format!(
                            "{cont}{}\n",
                            st.dim(&format!(
                                "{} from the best estimate, inside the 90% region",
                                km(c.distance_km.unwrap_or(0.0))
                            ))
                        ));
                    }
                    Verdict::NotApplicable => {}
                }
            }
        }
        (None, None) => {
            o.push_str(&format!(
                "{}{}\n",
                label("PHYSICS SAYS"),
                "nothing conclusive"
            ));
        }
    }

    o.push('\n');
    o.push_str(&render_map(r, st));
    o.push('\n');

    // The measurements doing the most work: the tightest discs.
    let mut order: Vec<&ObsOut> = r.observations.iter().collect();
    order.sort_by(|a, b| a.radius_km.total_cmp(&b.radius_km));
    let title = if r.anycast.is_some() {
        "PROOF: EACH OF THESE NEEDS ITS OWN MACHINE"
    } else {
        "TIGHTEST CONSTRAINTS"
    };
    o.push_str(&format!("  {}\n", st.dim(title)));
    o.push_str(&format!(
        "  {}\n",
        st.dim(&format!("{:>9}  {:>12}  {}", "rtt", "target within", "of"))
    ));
    let rows: Vec<&&ObsOut> = if r.anycast.is_some() {
        order
            .iter()
            .filter(|x| x.role == Role::Witness)
            .take(12)
            .collect()
    } else {
        order
            .iter()
            .filter(|x| x.role == Role::Used)
            .take(6)
            .collect()
    };
    for x in rows {
        let place = match (&x.city, &x.country) {
            (Some(c), Some(k)) if !c.is_empty() => format!("{c}, {k}"),
            (_, Some(k)) => k.clone(),
            _ => x.id.clone(),
        };
        let net = x
            .network
            .as_deref()
            .map(|n| format!(" · {n}"))
            .unwrap_or_default();
        o.push_str(&format!(
            "  {:>6.1} ms  {:>13}  {}{}\n",
            x.rtt_ms,
            km(x.radius_km),
            place,
            st.dim(&net)
        ));
    }
    if r.silent_probes > 0 {
        o.push_str(&format!(
            "  {}\n",
            st.dim(&format!(
                "({} vantage points got no answer)",
                r.silent_probes
            ))
        ));
    }
    for n in &r.notes {
        o.push_str(&format!(
            "\n  {} {}\n",
            st.dim("note:"),
            wrap(n, st.width.saturating_sub(10), "        ")
        ));
    }
    o.push('\n');
    o
}

fn medium_name(m: Medium) -> &'static str {
    match m {
        Medium::Fiber => "fibre",
        Medium::Vacuum => "vacuum",
    }
}

fn wrap(s: &str, width: usize, indent: &str) -> String {
    let mut out = String::new();
    let mut line = 0;
    for w in s.split_whitespace() {
        if line > 0 && line + w.chars().count() + 1 > width.max(20) {
            out.push('\n');
            out.push_str(indent);
            line = 0;
        } else if line > 0 {
            out.push(' ');
            line += 1;
        }
        out.push_str(w);
        line += w.chars().count();
    }
    out
}

fn render_map(r: &Report, st: &Style) -> String {
    let w = st.width.saturating_sub(4).clamp(40, 110);
    let h = (w as f64 / 2.9).round() as usize;
    let mut legend: Vec<String> = Vec::new();
    let mut m = match &r.estimate {
        Some(e) => {
            // Frame the feasible region and any claims that are not absurdly far.
            let mut pts: Vec<LatLon> = e
                .feasible
                .polygons
                .iter()
                .flat_map(|p| p.outer.iter().copied())
                .collect();
            pts.push(e.best);
            let lat_c = e.best.lat;
            let (mut lo, mut hi) = (lat_c, lat_c);
            for p in &pts {
                lo = lo.min(p.lat);
                hi = hi.max(p.lat);
            }
            for c in &r.claims {
                if e.best.dist_km(LatLon::new(c.lat, c.lon)) < 6000.0 {
                    lo = lo.min(c.lat);
                    hi = hi.max(c.lat);
                }
            }
            let span = ((hi - lo) * 1.35).max(7.0);
            let center = LatLon::new((lo + hi) / 2.0, e.best.lon);
            let mut m = Map::new(w, h, center, span);
            m.coastlines();
            if let Some(c90) = e.credible.last() {
                m.shade(&c90.polygons, Ink::Credible);
                legend.push(format!("{} 90% region", st.paint("38;5;208", "⣿")));
            }
            m.outline(&e.feasible.polygons, Ink::Feasible);
            legend.push(format!("{} light-speed limit", st.paint("38;5;220", "⠶")));
            for x in r.observations.iter().filter(|x| x.role == Role::Used) {
                m.mark(LatLon::new(x.lat, x.lon), '·', Ink::Probe);
            }
            legend.push(format!("{} vantage point", st.paint("38;5;39", "·")));
            for c in &r.claims {
                let (ch, ink) = match c.verdict {
                    Verdict::Impossible | Verdict::Contradicted => ('✗', Ink::Bad),
                    _ => ('○', Ink::Good),
                };
                m.mark(LatLon::new(c.lat, c.lon), ch, ink);
            }
            if r.claims
                .iter()
                .any(|c| matches!(c.verdict, Verdict::Impossible | Verdict::Contradicted))
            {
                legend.push(format!("{} claimed", st.paint("1;38;5;196", "✗")));
            } else if !r.claims.is_empty() {
                legend.push(format!("{} claimed", st.paint("1;38;5;46", "○")));
            }
            m.mark(e.best, '◉', Ink::Best);
            legend.push(format!("{} best estimate", st.paint("1;38;5;231", "◉")));
            m
        }
        None => {
            let mut m = Map::world(w, h);
            m.coastlines();
            for x in &r.observations {
                if x.role != Role::Witness {
                    m.mark(LatLon::new(x.lat, x.lon), '·', Ink::Probe);
                }
            }
            for x in r.observations.iter().filter(|x| x.role == Role::Witness) {
                m.mark(LatLon::new(x.lat, x.lon), '◆', Ink::Best);
            }
            legend.push(format!(
                "{} a separate machine must be near each of these",
                st.paint("1;38;5;231", "◆")
            ));
            legend.push(format!("{} other vantage point", st.paint("38;5;39", "·")));
            m
        }
    };
    let _ = &mut m;
    format!("{}  {}\n", m.render(st.color, "  "), legend.join("   "))
}

// ------------------------------------------------------------------ export

fn poly_coords(p: &speedoflie_core::Polygon) -> Value {
    let ring = |r: &[LatLon]| -> Value {
        r.iter()
            .map(|q| json!([round6(q.lon), round6(q.lat)]))
            .collect()
    };
    let mut rings = vec![ring(&p.outer)];
    rings.extend(p.holes.iter().map(|h| ring(h)));
    Value::Array(rings)
}

fn round6(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

fn region_feature(kind: &str, r: &Region) -> Value {
    json!({
        "type": "Feature",
        "properties": { "kind": kind, "level": r.level, "area_km2": r.area_km2.round(), "radius_km": (r.radius_km * 10.0).round() / 10.0 },
        "geometry": { "type": "MultiPolygon", "coordinates": r.polygons.iter().map(poly_coords).collect::<Vec<_>>() }
    })
}

/// The report as a GeoJSON FeatureCollection, ready for QGIS or geojson.io.
pub fn to_geojson(r: &Report) -> Value {
    let mut feats: Vec<Value> = Vec::new();
    if let Some(e) = &r.estimate {
        feats.push(region_feature("feasible", &e.feasible));
        for c in e.credible.iter().rev() {
            feats.push(region_feature("credible", c));
        }
        feats.push(json!({
            "type": "Feature",
            "properties": { "kind": "estimate", "place": e.place.as_ref().map(|p| format!("{}, {}", p.name, p.country)) },
            "geometry": { "type": "Point", "coordinates": [round6(e.best.lon), round6(e.best.lat)] }
        }));
    }
    for c in &r.claims {
        feats.push(json!({
            "type": "Feature",
            "properties": { "kind": "claim", "source": c.source, "label": c.label, "verdict": c.verdict, "required_c": c.required_c },
            "geometry": { "type": "Point", "coordinates": [c.lon, c.lat] }
        }));
    }
    for o in &r.observations {
        feats.push(json!({
            "type": "Feature",
            "properties": { "kind": "vantage", "id": o.id, "rtt_ms": o.rtt_ms, "radius_km": o.radius_km.round(), "role": o.role, "network": o.network },
            "geometry": { "type": "Point", "coordinates": [o.lon, o.lat] }
        }));
    }
    json!({ "type": "FeatureCollection", "features": feats })
}

const HTML_TEMPLATE: &str = include_str!("../assets/report.html");

/// A self-contained interactive page with the report embedded.
pub fn to_html(r: &Report) -> String {
    let data = serde_json::to_string(r)
        .unwrap_or_else(|_| "{}".into())
        .replace("</", "<\\/");
    HTML_TEMPLATE.replace("/*__REPORT__*/null", &data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use speedoflie_core::sphere::C_FIBER_KM_MS;

    const V: &[(&str, &str, f64, f64)] = &[
        ("Madrid", "ES", 40.4168, -3.7038),
        ("Paris", "FR", 48.8566, 2.3522),
        ("Frankfurt", "DE", 50.1109, 8.6821),
        ("London", "GB", 51.5074, -0.1278),
        ("Stockholm", "SE", 59.3293, 18.0686),
        ("New York", "US", 40.7128, -74.0060),
        ("Sao Paulo", "BR", -23.5505, -46.6333),
        ("Tokyo", "JP", 35.6762, 139.6503),
        ("Singapore", "SG", 1.3521, 103.8198),
        ("Sydney", "AU", -33.8688, 151.2093),
        ("Warsaw", "PL", 52.2297, 21.0122),
        ("Rome", "IT", 41.9028, 12.4964),
        ("Vienna", "AT", 48.2082, 16.3738),
        ("Zurich", "CH", 47.3769, 8.5417),
    ];

    fn obs_for(target: LatLon) -> Vec<Observation> {
        let m = DelayModel::embedded();
        V.iter()
            .map(|&(c, k, la, lo)| {
                let p = LatLon::new(la, lo);
                let mut o = Observation::new(
                    c,
                    p,
                    m.median_rtt_ms(VantageKind::Eyeball, p.dist_km(target)),
                );
                o.city = Some(c.into());
                o.country = Some(k.into());
                o
            })
            .collect()
    }

    fn target() -> Target {
        Target {
            input: "test.example".into(),
            ip: Some("192.0.2.1".into()),
            operator: None,
            method: "synthetic".into(),
            vantage: "test".into(),
        }
    }

    fn claim(label: &str, lat: f64, lon: f64) -> Claim {
        Claim {
            source: "ipinfo.io".into(),
            label: label.into(),
            country: None,
            pos: LatLon::new(lat, lon),
            ip: None,
            org: None,
        }
    }

    #[test]
    fn a_false_claim_is_called_impossible() {
        let obs = obs_for(LatLon::new(50.1109, 8.6821)); // Frankfurt
        let r = build(
            "locate",
            target(),
            &obs,
            0,
            &[claim("Singapore, SG", 1.3521, 103.8198)],
            &SolveOptions::default(),
            DelayModel::embedded(),
            vec![],
        );
        assert_eq!(r.topology, Topology::Unicast);
        assert_eq!(r.claims[0].verdict, Verdict::Impossible);
        assert!(r.claims[0].required_c.unwrap() > 1.0);
        assert!(r.lie_detected());
        assert!(r.headline.contains("physically impossible"));
        let txt = render_text(
            &r,
            &Style {
                color: false,
                width: 100,
            },
        );
        assert!(txt.contains("IMPOSSIBLE"));
        assert!(txt.contains("× the speed of light"));
        assert!(!txt.contains('\x1b'));
    }

    #[test]
    fn a_true_claim_is_consistent() {
        let obs = obs_for(LatLon::new(50.1109, 8.6821));
        let r = build(
            "locate",
            target(),
            &obs,
            0,
            &[claim("Frankfurt am Main, DE", 50.11, 8.68)],
            &SolveOptions::default(),
            DelayModel::embedded(),
            vec![],
        );
        assert_eq!(r.claims[0].verdict, Verdict::Consistent);
        assert!(!r.lie_detected());
        assert!(r.headline.starts_with("Physics agrees"));
    }

    #[test]
    fn anycast_report_counts_sites() {
        let obs: Vec<Observation> = V
            .iter()
            .map(|&(c, k, la, lo)| {
                let mut o = Observation::new(c, LatLon::new(la, lo), 1.2);
                o.city = Some(c.into());
                o.country = Some(k.into());
                o
            })
            .collect();
        let r = build(
            "locate",
            target(),
            &obs,
            0,
            &[claim("Sydney, AU", -33.87, 151.21)],
            &SolveOptions::default(),
            DelayModel::embedded(),
            vec![],
        );
        assert_eq!(r.topology, Topology::Anycast);
        let a = r.anycast.as_ref().unwrap();
        assert!(a.min_sites >= 10);
        assert_eq!(r.claims[0].verdict, Verdict::NotApplicable);
        assert!(render_text(
            &r,
            &Style {
                color: false,
                width: 100
            }
        )
        .contains("anycast"));
    }

    #[test]
    fn exports_are_well_formed() {
        let obs = obs_for(LatLon::new(48.2082, 16.3738));
        let r = build(
            "locate",
            target(),
            &obs,
            2,
            &[],
            &SolveOptions::default(),
            DelayModel::embedded(),
            vec![],
        );
        let g = to_geojson(&r);
        assert_eq!(g["type"], "FeatureCollection");
        let feats = g["features"].as_array().unwrap();
        assert!(feats.iter().any(|f| f["properties"]["kind"] == "feasible"));
        assert_eq!(
            feats
                .iter()
                .filter(|f| f["properties"]["kind"] == "vantage")
                .count(),
            V.len()
        );
        let html = to_html(&r);
        assert!(html.contains("\"tool\":\"speedoflie\""));
        assert!(!html.contains("/*__REPORT__*/null"));
        let _ = C_FIBER_KM_MS;
    }

    #[test]
    fn number_formatting() {
        assert_eq!(km(1234567.4), "1,234,567 km");
        assert_eq!(km(12.0), "12 km");
        assert_eq!(area(2_500_000.0), "2.5 million km²");
        assert_eq!(coord(LatLon::new(-33.5, 151.25)), "33.50°S 151.25°E");
    }
}
