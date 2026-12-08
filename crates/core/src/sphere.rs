//! Geometry on a spherical Earth.
//!
//! A sphere is accurate to about 0.3 % against the WGS84 ellipsoid, which is
//! an order of magnitude better than anything latency can resolve.

use serde::{Deserialize, Serialize};

/// Mean Earth radius (IUGG), km.
pub const EARTH_RADIUS_KM: f64 = 6371.0088;
/// Speed of light in vacuum, km per millisecond. Nothing beats this.
pub const C_VACUUM_KM_MS: f64 = 299.792_458;
/// Group index of standard single-mode fibre (G.652) around 1550 nm.
pub const FIBER_GROUP_INDEX: f64 = 1.4682;
/// Speed of light in optical fibre, km per millisecond (~0.68 c).
pub const C_FIBER_KM_MS: f64 = C_VACUUM_KM_MS / FIBER_GROUP_INDEX;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LatLon {
    pub lat: f64,
    pub lon: f64,
}

impl LatLon {
    pub const fn new(lat: f64, lon: f64) -> Self {
        Self { lat, lon }
    }

    /// Great-circle distance in km (haversine).
    pub fn dist_km(self, o: LatLon) -> f64 {
        let (la1, la2) = (self.lat.to_radians(), o.lat.to_radians());
        let dla = la2 - la1;
        let dlo = (o.lon - self.lon).to_radians();
        let h = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
        2.0 * EARTH_RADIUS_KM * h.sqrt().min(1.0).asin()
    }

    /// Point reached travelling `dist_km` from here on initial bearing
    /// `bearing_deg` (clockwise from north).
    pub fn destination(self, bearing_deg: f64, dist_km: f64) -> LatLon {
        let d = dist_km / EARTH_RADIUS_KM;
        let b = bearing_deg.to_radians();
        let la1 = self.lat.to_radians();
        let la2 = (la1.sin() * d.cos() + la1.cos() * d.sin() * b.cos())
            .clamp(-1.0, 1.0)
            .asin();
        let lo2 = self.lon.to_radians()
            + (b.sin() * d.sin() * la1.cos()).atan2(d.cos() - la1.sin() * la2.sin());
        LatLon::new(la2.to_degrees(), wrap_lon(lo2.to_degrees()))
    }

    /// Unit vector in Earth-centred coordinates.
    pub fn to_unit(self) -> [f64; 3] {
        let (la, lo) = (self.lat.to_radians(), self.lon.to_radians());
        [la.cos() * lo.cos(), la.cos() * lo.sin(), la.sin()]
    }

    pub fn from_unit(v: [f64; 3]) -> LatLon {
        let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        LatLon::new(
            (v[2] / n).clamp(-1.0, 1.0).asin().to_degrees(),
            v[1].atan2(v[0]).to_degrees(),
        )
    }
}

pub fn wrap_lon(lon: f64) -> f64 {
    let mut l = (lon + 180.0) % 360.0;
    if l < 0.0 {
        l += 360.0;
    }
    l - 180.0
}

/// Azimuthal equidistant projection centred on a point.
///
/// Distances and bearings from the centre are exact, there is no
/// antimeridian and no pole, so it is the natural frame for rasterising a
/// region known to lie within some radius of a probe.
#[derive(Debug, Clone, Copy)]
pub struct Aeqd {
    center: LatLon,
    sin_lat0: f64,
    cos_lat0: f64,
}

impl Aeqd {
    pub fn new(center: LatLon) -> Self {
        let la = center.lat.to_radians();
        Self {
            center,
            sin_lat0: la.sin(),
            cos_lat0: la.cos(),
        }
    }

    pub fn center(&self) -> LatLon {
        self.center
    }

    /// Plane coordinates in km (x east, y north) to geographic.
    pub fn inverse(&self, x: f64, y: f64) -> LatLon {
        let rho = (x * x + y * y).sqrt();
        if rho < 1e-9 {
            return self.center;
        }
        let c = rho / EARTH_RADIUS_KM;
        let (sc, cc) = c.sin_cos();
        let lat = (cc * self.sin_lat0 + y * sc * self.cos_lat0 / rho)
            .clamp(-1.0, 1.0)
            .asin();
        let lon = self.center.lon.to_radians()
            + (x * sc).atan2(rho * self.cos_lat0 * cc - y * self.sin_lat0 * sc);
        LatLon::new(lat.to_degrees(), wrap_lon(lon.to_degrees()))
    }

    /// Geographic to plane coordinates in km.
    pub fn forward(&self, p: LatLon) -> (f64, f64) {
        let la = p.lat.to_radians();
        let dlo = (p.lon - self.center.lon).to_radians();
        let cos_c =
            (self.sin_lat0 * la.sin() + self.cos_lat0 * la.cos() * dlo.cos()).clamp(-1.0, 1.0);
        let c = cos_c.acos();
        let k = if c < 1e-12 { 1.0 } else { c / c.sin() };
        (
            EARTH_RADIUS_KM * k * la.cos() * dlo.sin(),
            EARTH_RADIUS_KM * k * (self.cos_lat0 * la.sin() - self.sin_lat0 * la.cos() * dlo.cos()),
        )
    }

    /// Ratio of true area to plane area at plane radius `rho_km`.
    pub fn area_scale(rho_km: f64) -> f64 {
        let c = rho_km / EARTH_RADIUS_KM;
        if c < 1e-6 {
            1.0
        } else {
            c.sin().max(0.0) / c
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MADRID: LatLon = LatLon::new(40.4168, -3.7038);
    const TOKYO: LatLon = LatLon::new(35.6762, 139.6503);
    const SYDNEY: LatLon = LatLon::new(-33.8688, 151.2093);

    #[test]
    fn known_distances() {
        assert!((MADRID.dist_km(TOKYO) - 10_765.0).abs() < 25.0);
        assert!((TOKYO.dist_km(SYDNEY) - 7_823.0).abs() < 25.0);
        assert_eq!(MADRID.dist_km(MADRID), 0.0);
    }

    #[test]
    fn destination_inverts_distance() {
        for b in [0.0, 37.0, 90.0, 181.0, 300.0] {
            let p = MADRID.destination(b, 1234.5);
            assert!((MADRID.dist_km(p) - 1234.5).abs() < 1e-6);
        }
    }

    #[test]
    fn aeqd_roundtrip_preserves_distance_from_centre() {
        let pr = Aeqd::new(MADRID);
        for p in [
            TOKYO,
            SYDNEY,
            LatLon::new(89.0, 10.0),
            LatLon::new(40.5, -3.6),
        ] {
            let (x, y) = pr.forward(p);
            assert!(((x * x + y * y).sqrt() - MADRID.dist_km(p)).abs() < 1e-6);
            let q = pr.inverse(x, y);
            assert!(p.dist_km(q) < 1e-6, "{p:?} -> {q:?}");
        }
    }

    #[test]
    fn fibre_is_about_two_thirds_c() {
        assert!((C_FIBER_KM_MS - 204.19).abs() < 0.01);
    }

    #[test]
    fn unit_vector_roundtrip() {
        let q = LatLon::from_unit(SYDNEY.to_unit());
        assert!(SYDNEY.dist_km(q) < 1e-9);
    }
}
