//! What a round-trip time *proves*.
//!
//! A packet that came back after `rtt` milliseconds cannot have travelled
//! further than `rtt / 2 * v` one way. That turns every measurement into a
//! disc on the globe which must contain the target. No database, no trust.
//!
//! When discs from different vantage points do not overlap, a single machine
//! cannot be answering all of them: either a vantage point is not where it
//! says it is, or the address is anycast and lives in several places at once.

use crate::sphere::{LatLon, C_FIBER_KM_MS, C_VACUUM_KM_MS};
use serde::{Deserialize, Serialize};

/// The propagation medium assumed for hard bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Medium {
    /// Light in glass, ~0.68 c. Essentially every long-haul link on Earth.
    #[default]
    Fiber,
    /// Light in vacuum. Use it when you want a bound that even microwave
    /// relays, hollow-core fibre or laser links cannot break.
    Vacuum,
}

impl Medium {
    pub fn km_per_ms(self) -> f64 {
        match self {
            Medium::Fiber => C_FIBER_KM_MS,
            Medium::Vacuum => C_VACUUM_KM_MS,
        }
    }
}

/// What kind of network a vantage point sits in. It decides which delay
/// profile applies: a server in a data centre is a few hundred microseconds
/// from the backbone, a home connection can be tens of milliseconds away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VantageKind {
    Datacenter,
    #[default]
    Eyeball,
}

/// One latency measurement from a vantage point of known position.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Observation {
    /// Stable label for the vantage point.
    pub id: String,
    pub pos: LatLon,
    /// Minimum round-trip time observed, in milliseconds.
    pub rtt_ms: f64,
    /// How far the vantage point may really be from `pos`, in km. It widens
    /// the disc so that a sloppy probe location never produces a false proof.
    #[serde(default)]
    pub loc_err_km: f64,
    #[serde(default)]
    pub kind: VantageKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
}

impl Observation {
    pub fn new(id: impl Into<String>, pos: LatLon, rtt_ms: f64) -> Self {
        Self {
            id: id.into(),
            pos,
            rtt_ms,
            loc_err_km: 0.0,
            kind: VantageKind::default(),
            city: None,
            country: None,
            network: None,
        }
    }

    pub fn with_loc_err(mut self, km: f64) -> Self {
        self.loc_err_km = km;
        self
    }

    pub fn with_kind(mut self, kind: VantageKind) -> Self {
        self.kind = kind;
        self
    }

    /// Radius of the disc that must contain the target, in km.
    pub fn radius_km(&self, medium: Medium) -> f64 {
        self.rtt_ms / 2.0 * medium.km_per_ms() + self.loc_err_km
    }

    pub fn place(&self) -> String {
        match (&self.city, &self.country) {
            (Some(c), Some(k)) => format!("{c}, {k}"),
            (Some(c), None) => c.clone(),
            (None, Some(k)) => k.clone(),
            (None, None) => self.id.clone(),
        }
    }
}

/// True when no single point on Earth can satisfy both observations.
pub fn conflict(a: &Observation, b: &Observation, medium: Medium) -> bool {
    a.pos.dist_km(b.pos) > a.radius_km(medium) + b.radius_km(medium)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Topology {
    /// All measurements are compatible with one physical location.
    Unicast,
    /// The measurements cannot be explained by one location.
    Anycast,
}

/// Result of checking the observations against each other.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Consistency {
    pub topology: Topology,
    /// Indices of observations kept for localisation.
    pub inliers: Vec<usize>,
    /// Indices discarded as incompatible with the rest (unicast only).
    pub outliers: Vec<usize>,
    /// Number of mutually exclusive pairs found.
    pub conflict_pairs: usize,
    /// A set of observations that are *pairwise* incompatible. Each one needs
    /// its own physical instance, so its size is a proven lower bound on the
    /// number of sites answering for the address.
    pub witnesses: Vec<usize>,
}

impl Consistency {
    pub fn min_sites(&self) -> usize {
        self.witnesses.len().max(1)
    }
}

/// Builds the conflict graph and decides between "one place with a few bad
/// vantage points" and "several places".
pub fn analyse(obs: &[Observation], medium: Medium) -> Consistency {
    let n = obs.len();
    let radius: Vec<f64> = obs.iter().map(|o| o.radius_km(medium)).collect();
    let mut adj = vec![vec![false; n]; n];
    let mut pairs = 0;
    for i in 0..n {
        for j in (i + 1)..n {
            if obs[i].pos.dist_km(obs[j].pos) > radius[i] + radius[j] {
                adj[i][j] = true;
                adj[j][i] = true;
                pairs += 1;
            }
        }
    }

    // Largest clique found greedily. Tight discs conflict with the most
    // others, so seeding from the smallest radii works well in practice, and
    // whatever we find is a valid proof regardless of optimality.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| radius[a].total_cmp(&radius[b]));
    let mut witnesses: Vec<usize> = Vec::new();
    for &seed in order.iter().take(12) {
        let mut clique = vec![seed];
        for &c in &order {
            if c != seed && clique.iter().all(|&m| adj[m][c]) {
                clique.push(c);
            }
        }
        if clique.len() > witnesses.len() {
            witnesses = clique;
        }
    }
    if pairs == 0 {
        witnesses.clear();
    }

    // Greedy vertex cover: how many observations must go before the rest
    // agree with each other?
    let mut alive = vec![true; n];
    let mut removed = Vec::new();
    loop {
        let mut best = (0usize, usize::MAX);
        for i in 0..n {
            if !alive[i] {
                continue;
            }
            let deg = (0..n).filter(|&j| alive[j] && adj[i][j]).count();
            if deg > best.0 {
                best = (deg, i);
            }
        }
        if best.0 == 0 {
            break;
        }
        alive[best.1] = false;
        removed.push(best.1);
    }

    // A couple of mislocated probes is normal on any public platform. A
    // consistent story that needs many of them to be wrong is not.
    let tolerated = 2usize.max(n.div_ceil(12));
    let anycast = removed.len() > tolerated || witnesses.len() >= 4;
    if anycast {
        Consistency {
            topology: Topology::Anycast,
            inliers: (0..n).collect(),
            outliers: Vec::new(),
            conflict_pairs: pairs,
            witnesses,
        }
    } else {
        removed.sort_unstable();
        Consistency {
            topology: Topology::Unicast,
            inliers: (0..n).filter(|&i| alive[i]).collect(),
            outliers: removed,
            conflict_pairs: pairs,
            witnesses: Vec::new(),
        }
    }
}

/// How fast a signal would have to travel for the target to be at `claim`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedCheck {
    /// Index of the observation that is hardest to reconcile with the claim.
    pub worst: usize,
    /// Distance from that vantage point to the claimed location, km.
    pub distance_km: f64,
    /// One-way speed needed, km/ms.
    pub required_km_ms: f64,
    /// The same as a fraction of the speed of light in vacuum.
    pub fraction_of_c: f64,
    /// Observations the claim violates under the chosen medium.
    pub violations: usize,
}

impl SpeedCheck {
    pub fn impossible_in(&self, medium: Medium) -> bool {
        self.required_km_ms > medium.km_per_ms()
    }
}

/// Evaluates a claimed location against the observations at indices `use_idx`.
pub fn speed_check(
    obs: &[Observation],
    use_idx: &[usize],
    claim: LatLon,
    medium: Medium,
) -> Option<SpeedCheck> {
    let mut best: Option<SpeedCheck> = None;
    let mut violations = 0;
    for &i in use_idx {
        let o = &obs[i];
        if o.rtt_ms <= 0.0 {
            continue;
        }
        let d = (o.pos.dist_km(claim) - o.loc_err_km).max(0.0);
        let v = d / (o.rtt_ms / 2.0);
        if v > medium.km_per_ms() {
            violations += 1;
        }
        if best.as_ref().is_none_or(|b| v > b.required_km_ms) {
            best = Some(SpeedCheck {
                worst: i,
                distance_km: o.pos.dist_km(claim),
                required_km_ms: v,
                fraction_of_c: v / C_VACUUM_KM_MS,
                violations: 0,
            });
        }
    }
    best.map(|mut b| {
        b.violations = violations;
        b
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const CITIES: &[(&str, f64, f64)] = &[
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
    ];

    /// Synthetic RTT: fibre path 1.5x longer than the great circle + 1 ms.
    pub(crate) fn synth(target: LatLon) -> Vec<Observation> {
        CITIES
            .iter()
            .map(|&(name, lat, lon)| {
                let p = LatLon::new(lat, lon);
                let rtt = 2.0 * p.dist_km(target) * 1.5 / C_FIBER_KM_MS + 1.0;
                Observation::new(name, p, rtt)
            })
            .collect()
    }

    #[test]
    fn radius_follows_the_medium() {
        let o = Observation::new("x", LatLon::new(0.0, 0.0), 10.0);
        assert!((o.radius_km(Medium::Fiber) - 1020.95).abs() < 0.1);
        assert!((o.radius_km(Medium::Vacuum) - 1498.96).abs() < 0.1);
        assert!((o.clone().with_loc_err(50.0).radius_km(Medium::Fiber) - 1070.95).abs() < 0.1);
    }

    #[test]
    fn honest_unicast_has_no_conflicts() {
        let c = analyse(&synth(LatLon::new(45.4642, 9.19)), Medium::Fiber);
        assert_eq!(c.topology, Topology::Unicast);
        assert_eq!(c.conflict_pairs, 0);
        assert!(c.outliers.is_empty());
        assert_eq!(c.min_sites(), 1);
    }

    #[test]
    fn one_lying_probe_is_dropped_not_called_anycast() {
        let mut obs = synth(LatLon::new(45.4642, 9.19)); // Milan
                                                         // A probe that claims to be in Sydney but is really next to the target.
        obs[10].rtt_ms = 2.0;
        let c = analyse(&obs, Medium::Fiber);
        assert_eq!(c.topology, Topology::Unicast);
        assert_eq!(c.outliers, vec![10]);
    }

    #[test]
    fn anycast_is_proven_with_a_site_count() {
        // Every vantage point reaches a local instance in ~1.5 ms.
        let obs: Vec<Observation> = CITIES
            .iter()
            .map(|&(n, la, lo)| Observation::new(n, LatLon::new(la, lo), 1.5))
            .collect();
        let c = analyse(&obs, Medium::Fiber);
        assert_eq!(c.topology, Topology::Anycast);
        // 1.5 ms is a 153 km disc; all sixteen cities are further apart.
        assert_eq!(c.min_sites(), CITIES.len());
        // The witnesses really are pairwise incompatible.
        for (a, &i) in c.witnesses.iter().enumerate() {
            for &j in &c.witnesses[a + 1..] {
                assert!(conflict(&obs[i], &obs[j], Medium::Fiber));
            }
        }
    }

    #[test]
    fn faster_than_light_claims_are_caught() {
        let obs = synth(LatLon::new(50.1109, 8.6821)); // really Frankfurt
        let idx: Vec<usize> = (0..obs.len()).collect();
        // Claim: the server is in Tokyo.
        let s = speed_check(&obs, &idx, LatLon::new(35.6762, 139.6503), Medium::Fiber).unwrap();
        assert!(s.fraction_of_c > 1.0, "needs {} c", s.fraction_of_c);
        assert!(s.impossible_in(Medium::Vacuum));
        assert_eq!(obs[s.worst].id, "Frankfurt");
        // The true location never needs more than fibre speed.
        let s = speed_check(&obs, &idx, LatLon::new(50.1109, 8.6821), Medium::Fiber).unwrap();
        assert!(!s.impossible_in(Medium::Fiber));
        assert_eq!(s.violations, 0);
    }
}
