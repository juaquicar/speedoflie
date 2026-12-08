//! What the databases claim.
//!
//! The whole point of the tool is to compare these claims with physics, so
//! by default we ask two public GeoIP services where they think an address
//! is. Both are queried over HTTPS without a key; `--no-geoip` skips them.

use serde_json::Value;
use speedoflie_core::LatLon;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Claim {
    pub source: String,
    pub label: String,
    pub country: Option<String>,
    pub pos: LatLon,
    pub ip: Option<String>,
    pub org: Option<String>,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(6))
        .user_agent(concat!("speedoflie/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn ipinfo(ip: Option<&str>) -> Option<Claim> {
    let url = match ip {
        Some(ip) => format!("https://ipinfo.io/{ip}/json"),
        None => "https://ipinfo.io/json".to_owned(),
    };
    let v: Value = agent().get(&url).call().ok()?.into_json().ok()?;
    let (lat, lon) = v["loc"].as_str()?.split_once(',')?;
    let city = v["city"].as_str().unwrap_or("");
    let country = v["country"].as_str().map(str::to_owned);
    Some(Claim {
        source: "ipinfo.io".into(),
        label: join_place(city, country.as_deref()),
        country,
        pos: LatLon::new(lat.parse().ok()?, lon.parse().ok()?),
        ip: v["ip"].as_str().map(str::to_owned),
        org: v["org"].as_str().map(str::to_owned),
    })
}

fn ipwhois(ip: Option<&str>) -> Option<Claim> {
    let url = format!("https://ipwho.is/{}", ip.unwrap_or(""));
    let v: Value = agent().get(&url).call().ok()?.into_json().ok()?;
    if v["success"].as_bool() == Some(false) {
        return None;
    }
    let city = v["city"].as_str().unwrap_or("");
    let country = v["country_code"].as_str().map(str::to_owned);
    Some(Claim {
        source: "ipwho.is".into(),
        label: join_place(city, country.as_deref()),
        country,
        pos: LatLon::new(v["latitude"].as_f64()?, v["longitude"].as_f64()?),
        ip: v["ip"].as_str().map(str::to_owned),
        org: v["connection"]["org"].as_str().map(str::to_owned),
    })
}

fn join_place(city: &str, country: Option<&str>) -> String {
    match (city.is_empty(), country) {
        (false, Some(c)) => format!("{city}, {c}"),
        (false, None) => city.to_owned(),
        (true, Some(c)) => c.to_owned(),
        (true, None) => "unknown".to_owned(),
    }
}

/// Asks the public databases about `ip`, or about this machine's own public
/// address when `ip` is `None`.
pub fn lookup(ip: Option<&str>) -> Vec<Claim> {
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| ipinfo(ip));
        let b = s.spawn(|| ipwhois(ip));
        (a.join().ok().flatten(), b.join().ok().flatten())
    });
    a.into_iter().chain(b).collect()
}

/// Parses a user-supplied claim: `"lat,lon"` or a city name.
pub fn parse_claim(s: &str) -> Result<Claim, String> {
    if let Some((a, b)) = s.split_once(',') {
        if let (Ok(lat), Ok(lon)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
            if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
                return Err(format!("coordinates out of range: {s}"));
            }
            return Ok(Claim {
                source: "claim".into(),
                label: format!("{lat:.3}, {lon:.3}"),
                country: None,
                pos: LatLon::new(lat, lon),
                ip: None,
                org: None,
            });
        }
    }
    let c = crate::places::find_city(s).ok_or_else(|| {
        format!("unknown place \"{s}\": use a city name, optionally with a country code (\"Valencia, ES\"), or \"lat,lon\"")
    })?;
    Ok(Claim {
        source: "claim".into(),
        label: format!("{}, {}", c.name, c.country),
        country: Some(c.country.to_owned()),
        pos: c.pos,
        ip: None,
        org: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claims() {
        let c = parse_claim("48.85, 2.35").unwrap();
        assert!((c.pos.lat - 48.85).abs() < 1e-9);
        let c = parse_claim("Monaco").unwrap();
        assert_eq!(c.country.as_deref(), Some("MC"));
        assert!(parse_claim("95, 0").is_err());
        assert!(parse_claim("Xyzzyville").is_err());
    }
}
