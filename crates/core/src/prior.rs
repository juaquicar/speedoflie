//! Where targets tend to be, before any measurement.
//!
//! Round-trip times alone cannot tell a server in a city from one in the
//! middle of the ocean at the same distances. Servers are where people and
//! infrastructure are, so the solver can weigh the map by a density built
//! from a list of weighted points (cities, typically).
//!
//! The prior only shapes the *probable* regions. The feasible region is a
//! proof and never looks at it.

use crate::sphere::{LatLon, EARTH_RADIUS_KM};

const W: usize = 720;
const H: usize = 360;

/// A smooth density over the globe, stored as log-density per unit area on
/// a half-degree grid.
#[derive(Clone)]
pub struct Prior {
    log: Vec<f32>,
}

impl std::fmt::Debug for Prior {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Prior({W}x{H})")
    }
}

impl Prior {
    /// Builds a density from weighted points, each smeared with a Gaussian
    /// of `sigma_km`. A fraction `floor` of the mass is spread uniformly
    /// over the whole sphere, so that no place is ever ruled out by the
    /// prior alone.
    pub fn from_points(
        points: impl IntoIterator<Item = (LatLon, f64)>,
        sigma_km: f64,
        floor: f64,
    ) -> Self {
        let km_per_deg = EARTH_RADIUS_KM.to_radians();
        let step = 360.0 / W as f64;
        let mut d = vec![0.0f64; W * H];
        let reach = 3.0 * sigma_km / km_per_deg;
        for (p, w) in points {
            if w.is_nan() || w <= 0.0 {
                continue;
            }
            let cos = p.lat.to_radians().cos().max(0.05);
            let j0 = (((90.0 - p.lat - reach) / step).floor().max(0.0)) as usize;
            let j1 = (((90.0 - p.lat + reach) / step).ceil().min(H as f64 - 1.0)) as usize;
            let di = (reach / cos / step).ceil().min(W as f64 / 2.0) as i64;
            let ic = ((p.lon + 180.0) / step).floor() as i64;
            for j in j0..=j1 {
                let lat = 90.0 - (j as f64 + 0.5) * step;
                let dy = (lat - p.lat) * km_per_deg;
                for o in -di..=di {
                    let i = (ic + o).rem_euclid(W as i64) as usize;
                    let lon = -180.0 + (i as f64 + 0.5) * step;
                    let mut dl = lon - p.lon;
                    dl -= 360.0 * (dl / 360.0).round();
                    let dx = dl * km_per_deg * cos;
                    d[j * W + i] += w * (-(dx * dx + dy * dy) / (2.0 * sigma_km * sigma_km)).exp();
                }
            }
        }
        // Normalise to a density per km^2, then mix in the uniform floor.
        let area = |j: usize| {
            let lat = 90.0 - (j as f64 + 0.5) * step;
            (step * km_per_deg).powi(2) * lat.to_radians().cos()
        };
        let total: f64 = (0..H)
            .map(|j| d[j * W..(j + 1) * W].iter().sum::<f64>() * area(j))
            .sum();
        let uniform = 1.0 / (4.0 * std::f64::consts::PI * EARTH_RADIUS_KM * EARTH_RADIUS_KM);
        let log = d
            .iter()
            .map(|&v| {
                let dens = if total > 0.0 {
                    (1.0 - floor) * v / total
                } else {
                    0.0
                };
                (dens + floor.max(1e-9) * uniform).ln() as f32
            })
            .collect();
        Self { log }
    }

    /// Log-density at a point (bilinear between grid cells).
    pub fn log_at(&self, p: LatLon) -> f64 {
        let step = 360.0 / W as f64;
        let x = (p.lon + 180.0) / step - 0.5;
        let y = ((90.0 - p.lat) / step - 0.5).clamp(0.0, H as f64 - 1.0);
        let (i0, j0) = (x.floor(), y.floor());
        let (fx, fy) = (x - i0, y - j0);
        let j0 = j0 as usize;
        let j1 = (j0 + 1).min(H - 1);
        let i0 = (i0 as i64).rem_euclid(W as i64) as usize;
        let i1 = (i0 + 1) % W;
        let g = |i: usize, j: usize| self.log[j * W + i] as f64;
        (g(i0, j0) * (1.0 - fx) + g(i1, j0) * fx) * (1.0 - fy)
            + (g(i0, j1) * (1.0 - fx) + g(i1, j1) * fx) * fy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_follows_the_points_and_never_reaches_zero() {
        let madrid = LatLon::new(40.4168, -3.7038);
        let tokyo = LatLon::new(35.6762, 139.6503);
        let p = Prior::from_points([(madrid, 3.0), (tokyo, 1.0)], 150.0, 0.02);
        let ocean = LatLon::new(-45.0, -120.0);
        assert!(p.log_at(madrid) > p.log_at(tokyo));
        assert!(p.log_at(tokyo) > p.log_at(ocean) + 5.0);
        assert!(p.log_at(ocean).is_finite());
        // Smooth: 100 km away is still clearly inside the bump.
        assert!(p.log_at(LatLon::new(41.3, -3.7)) > p.log_at(ocean) + 4.0);
    }

    #[test]
    fn works_across_the_antimeridian_and_at_the_poles() {
        let fiji = LatLon::new(-17.0, 179.9);
        let p = Prior::from_points([(fiji, 1.0)], 150.0, 0.02);
        assert!(p.log_at(LatLon::new(-17.0, -179.9)) > p.log_at(LatLon::new(-17.0, 170.0)));
        assert!(p.log_at(LatLon::new(90.0, 0.0)).is_finite());
        assert!(p.log_at(LatLon::new(-90.0, 123.0)).is_finite());
    }
}
