//! How long the Internet really takes.
//!
//! The speed of light gives a bound, not an estimate: real paths are longer
//! than great circles and routers add delay. This module holds the empirical
//! model that turns "17 ms from Paris" into a probability over distances.
//!
//! ```text
//! rtt = 2 d / c_fibre + excess,     ln(excess) ~ Normal(mu(d), sigma(d))
//! ```
//!
//! `mu` and `sigma` come from tens of thousands of measurements between RIPE
//! Atlas nodes of known position (see `tools/calibrate`). A small uniform
//! component keeps one congested or mislocated probe from vetoing a location.

use crate::physics::VantageKind;
use crate::sphere::C_FIBER_KM_MS;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Knot {
    pub dist_km: f64,
    /// Median of ln(excess delay in ms).
    pub mu: f64,
    /// Robust standard deviation of ln(excess).
    pub sigma: f64,
    #[serde(default)]
    pub n: u64,
}

/// Delay behaviour of one class of vantage point.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    /// Weight of the "anything can happen" component: detours through
    /// another continent, congested Wi-Fi, a cellular uplink.
    pub outlier_prob: f64,
    pub outlier_span_ms: f64,
    pub knots: Vec<Knot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelayModel {
    pub version: u32,
    /// Vantage points hosted in data centres.
    pub datacenter: Profile,
    /// Vantage points on access networks: homes, offices, mobile.
    pub eyeball: Profile,
    #[serde(default)]
    pub provenance: serde_json::Value,
}

const EMBEDDED: &str = include_str!("../data/delay_model.json");

impl Profile {
    fn validate(&self, name: &str) -> Result<(), String> {
        if self.knots.len() < 2 {
            return Err(format!(
                "delay model: profile {name} needs at least two knots"
            ));
        }
        if self.knots.windows(2).any(|w| w[1].dist_km <= w[0].dist_km) {
            return Err(format!(
                "delay model: {name} knots must be sorted by distance"
            ));
        }
        if self
            .knots
            .iter()
            .any(|k| k.sigma <= 0.0 || !k.mu.is_finite())
        {
            return Err(format!("delay model: {name} has invalid parameters"));
        }
        if !(0.0..1.0).contains(&self.outlier_prob) || self.outlier_span_ms <= 0.0 {
            return Err(format!("delay model: {name} outlier settings are invalid"));
        }
        Ok(())
    }

    /// `(mu, sigma)` at a distance, interpolated in log-distance.
    pub fn params(&self, dist_km: f64) -> (f64, f64) {
        let k = &self.knots;
        let x = (1.0 + dist_km.max(0.0)).ln();
        let pos = k.partition_point(|n| n.dist_km <= dist_km);
        if pos == 0 {
            return (k[0].mu, k[0].sigma);
        }
        if pos == k.len() {
            let l = &k[k.len() - 1];
            return (l.mu, l.sigma);
        }
        let (a, b) = (&k[pos - 1], &k[pos]);
        let (xa, xb) = ((1.0 + a.dist_km).ln(), (1.0 + b.dist_km).ln());
        let t = (x - xa) / (xb - xa);
        (a.mu + (b.mu - a.mu) * t, a.sigma + (b.sigma - a.sigma) * t)
    }

    /// Log-density of observing `rtt_ms` when the target is `dist_km` away.
    pub fn log_lik(&self, rtt_ms: f64, dist_km: f64) -> f64 {
        let floor = (self.outlier_prob / self.outlier_span_ms).ln();
        let excess = rtt_ms - 2.0 * dist_km / C_FIBER_KM_MS;
        if excess <= 0.0 {
            // Faster than light in fibre: the vantage point is not where it
            // claims to be, so it says nothing about the target. Hard limits
            // are enforced separately by the feasible region.
            return floor;
        }
        let (mu, sigma) = self.params(dist_km);
        let z = (excess.ln() - mu) / sigma;
        let core = (1.0 - self.outlier_prob).ln()
            - (excess * sigma * (2.0 * std::f64::consts::PI).sqrt()).ln()
            - 0.5 * z * z;
        let (hi, lo) = if core > floor {
            (core, floor)
        } else {
            (floor, core)
        };
        hi + (lo - hi).exp().ln_1p()
    }

    /// Typical (median) round-trip time for a path of this length.
    pub fn median_rtt_ms(&self, dist_km: f64) -> f64 {
        2.0 * dist_km / C_FIBER_KM_MS + self.params(dist_km).0.exp()
    }
}

impl DelayModel {
    /// The model shipped with the crate.
    pub fn embedded() -> &'static DelayModel {
        static M: OnceLock<DelayModel> = OnceLock::new();
        M.get_or_init(|| DelayModel::from_json(EMBEDDED).expect("embedded delay model is valid"))
    }

    pub fn from_json(s: &str) -> Result<DelayModel, String> {
        let m: DelayModel = serde_json::from_str(s).map_err(|e| format!("delay model: {e}"))?;
        m.datacenter.validate("datacenter")?;
        m.eyeball.validate("eyeball")?;
        Ok(m)
    }

    pub fn profile(&self, kind: VantageKind) -> &Profile {
        match kind {
            VantageKind::Datacenter => &self.datacenter,
            VantageKind::Eyeball => &self.eyeball,
        }
    }

    pub fn log_lik(&self, kind: VantageKind, rtt_ms: f64, dist_km: f64) -> f64 {
        self.profile(kind).log_lik(rtt_ms, dist_km)
    }

    pub fn median_rtt_ms(&self, kind: VantageKind, dist_km: f64) -> f64 {
        self.profile(kind).median_rtt_ms(dist_km)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_model_loads_and_is_monotone() {
        let m = DelayModel::embedded();
        for p in [&m.datacenter, &m.eyeball] {
            assert!(p.knots.len() >= 6);
            assert!(p.knots.windows(2).all(|w| w[1].mu >= w[0].mu));
            // Sanity: 1000 km typically costs 20-45 ms round trip.
            let r = p.median_rtt_ms(1000.0);
            assert!((18.0..48.0).contains(&r), "median rtt at 1000 km = {r}");
        }
        // Access networks add delay at short range.
        assert!(m.eyeball.median_rtt_ms(5.0) > m.datacenter.median_rtt_ms(5.0));
    }

    #[test]
    fn likelihood_peaks_at_a_plausible_distance() {
        let m = &DelayModel::embedded().datacenter;
        let rtt = 30.0;
        let best = (0..3000)
            .map(|d| d as f64)
            .max_by(|a, b| m.log_lik(rtt, *a).total_cmp(&m.log_lik(rtt, *b)))
            .unwrap();
        // 30 ms allows 3063 km in fibre; reality is far shorter.
        assert!((400.0..2400.0).contains(&best), "mode at {best} km");
        // Beyond the physical bound the likelihood collapses.
        assert!(m.log_lik(rtt, 3500.0) < m.log_lik(rtt, best) - 3.0);
    }

    #[test]
    fn rejects_broken_models() {
        assert!(DelayModel::from_json("{}").is_err());
        let knots = r#"[{"dist_km":10,"mu":1,"sigma":0.5},{"dist_km":5,"mu":2,"sigma":0.5}]"#;
        let good = r#"[{"dist_km":5,"mu":1,"sigma":0.5},{"dist_km":10,"mu":2,"sigma":0.5}]"#;
        let mk = |a: &str, b: &str| {
            format!(
                r#"{{"version":2,"datacenter":{{"outlier_prob":0.03,"outlier_span_ms":400,"knots":{a}}},"eyeball":{{"outlier_prob":0.1,"outlier_span_ms":400,"knots":{b}}}}}"#
            )
        };
        assert!(DelayModel::from_json(&mk(good, good)).is_ok());
        assert!(DelayModel::from_json(&mk(knots, good)).is_err());
        assert!(DelayModel::from_json(&mk(good, knots)).is_err());
    }
}
