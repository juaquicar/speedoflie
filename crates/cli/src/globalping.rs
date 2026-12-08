//! Vantage points on demand: the Globalping measurement network.
//!
//! Globalping (globalping.io) runs thousands of community probes and lets
//! anyone ping a target from chosen places, without an account. Each result
//! comes with the probe's city-level position, which is all the solver needs.

use crate::places;
use serde_json::{json, Value};
use speedoflie_core::{LatLon, Observation, VantageKind};
use std::time::{Duration, Instant};

const API: &str = "https://api.globalping.io/v1";
/// Probe positions are city-level; allow for a large metropolitan area.
pub const PROBE_LOC_ERR_KM: f64 = 50.0;

#[derive(Debug, Clone)]
pub struct Site {
    pub city: String,
    pub country: String,
    pub state: Option<String>,
    pub pos: LatLon,
    pub probes: usize,
    /// How many of them sit in data-centre networks.
    pub datacenter: usize,
}

#[derive(Debug, Clone, Copy)]
pub enum Method {
    Icmp,
    Tcp(u16),
}

impl Method {
    pub fn label(self) -> String {
        match self {
            Method::Icmp => "ICMP echo".into(),
            Method::Tcp(p) => format!("TCP handshake, port {p}"),
        }
    }
}

pub struct Client {
    agent: ureq::Agent,
    token: Option<String>,
    pub remaining: Option<u64>,
}

#[derive(Debug)]
pub struct Batch {
    pub observations: Vec<Observation>,
    /// Probes that ran but got no answer.
    pub silent: usize,
}

impl Client {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(30))
            .user_agent(concat!(
                "speedoflie/",
                env!("CARGO_PKG_VERSION"),
                " (+https://github.com/juaquicar/speedoflie)"
            ))
            .build();
        let token = std::env::var("GLOBALPING_TOKEN")
            .ok()
            .filter(|t| !t.trim().is_empty());
        Self {
            agent,
            token,
            remaining: None,
        }
    }

    fn auth(&self, r: ureq::Request) -> ureq::Request {
        match &self.token {
            Some(t) => r.set("Authorization", &format!("Bearer {}", t.trim())),
            None => r,
        }
    }

    /// Every city that currently has at least one connected probe.
    pub fn sites(&self) -> Result<Vec<Site>, String> {
        let probes: Value = self
            .agent
            .get(&format!("{API}/probes"))
            .call()
            .map_err(|e| format!("Globalping probe list: {e}"))?
            .into_json()
            .map_err(|e| format!("Globalping probe list: {e}"))?;
        let mut sites: Vec<Site> = Vec::new();
        let mut index = std::collections::HashMap::new();
        for p in probes
            .as_array()
            .ok_or("Globalping probe list: unexpected format")?
        {
            let loc = &p["location"];
            let (Some(city), Some(country), Some(lat), Some(lon)) = (
                loc["city"].as_str(),
                loc["country"].as_str(),
                loc["latitude"].as_f64(),
                loc["longitude"].as_f64(),
            ) else {
                continue;
            };
            let state = loc["state"].as_str().map(str::to_owned);
            let key = (city.to_owned(), country.to_owned(), state.clone());
            let i = *index.entry(key).or_insert_with(|| {
                sites.push(Site {
                    city: city.into(),
                    country: country.into(),
                    state,
                    pos: LatLon::new(lat, lon),
                    probes: 0,
                    datacenter: 0,
                });
                sites.len() - 1
            });
            sites[i].probes += 1;
            if is_datacenter(&p["tags"]) {
                sites[i].datacenter += 1;
            }
        }
        // Busiest first: ties in the selection then favour well-served cities.
        sites.sort_by(|a, b| b.probes.cmp(&a.probes).then_with(|| a.city.cmp(&b.city)));
        Ok(sites)
    }

    /// Pings `target` from one probe in each of the given sites.
    pub fn ping(
        &mut self,
        target: &str,
        sites: &[&Site],
        method: Method,
        packets: u32,
    ) -> Result<Batch, String> {
        if sites.is_empty() {
            return Ok(Batch {
                observations: Vec::new(),
                silent: 0,
            });
        }
        let locations: Vec<Value> = sites
            .iter()
            .map(|s| {
                let mut l = json!({ "city": s.city, "country": s.country, "limit": 1 });
                if let Some(st) = &s.state {
                    l["state"] = json!(st);
                }
                // Data-centre probes sit next to the backbone: less noise.
                if s.datacenter > 0 {
                    l["tags"] = json!(["datacenter-network"]);
                }
                l
            })
            .collect();
        let mut options = json!({ "packets": packets });
        if let Method::Tcp(port) = method {
            options["protocol"] = json!("TCP");
            options["port"] = json!(port);
        }
        let body = json!({ "type": "ping", "target": target, "locations": locations, "measurementOptions": options });

        let resp = match self
            .auth(self.agent.post(&format!("{API}/measurements")))
            .send_json(body)
        {
            Ok(r) => r,
            Err(ureq::Error::Status(429, r)) => {
                let reset = r
                    .header("x-ratelimit-reset")
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(3600);
                return Err(format!(
                    "Globalping rate limit reached; it resets in {} min. Set GLOBALPING_TOKEN (free at globalping.io) for a higher limit, or lower --probes.",
                    reset.div_ceil(60)
                ));
            }
            Err(ureq::Error::Status(code, r)) => {
                let msg = r
                    .into_json::<Value>()
                    .ok()
                    .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
                    .unwrap_or_default();
                return Err(format!(
                    "Globalping refused the measurement ({code}): {msg}"
                ));
            }
            Err(e) => return Err(format!("Globalping: {e}")),
        };
        self.remaining = resp
            .header("x-ratelimit-remaining")
            .and_then(|v| v.parse().ok());
        let created: Value = resp.into_json().map_err(|e| format!("Globalping: {e}"))?;
        let id = created["id"]
            .as_str()
            .ok_or("Globalping: no measurement id")?
            .to_owned();

        let started = Instant::now();
        let result = loop {
            std::thread::sleep(Duration::from_millis(500));
            let m: Value = self
                .agent
                .get(&format!("{API}/measurements/{id}"))
                .call()
                .map_err(|e| format!("Globalping: {e}"))?
                .into_json()
                .map_err(|e| format!("Globalping: {e}"))?;
            if m["status"].as_str() != Some("in-progress")
                || started.elapsed() > Duration::from_secs(40)
            {
                break m;
            }
        };

        let mut batch = Batch {
            observations: Vec::new(),
            silent: 0,
        };
        for r in result["results"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            let p = &r["probe"];
            let (Some(lat), Some(lon)) = (p["latitude"].as_f64(), p["longitude"].as_f64()) else {
                continue;
            };
            let Some(min) = r["result"]["stats"]["min"].as_f64().filter(|m| *m > 0.0) else {
                batch.silent += 1;
                continue;
            };
            let city = p["city"].as_str().unwrap_or("?");
            let country = p["country"].as_str().unwrap_or("?");
            let mut o = Observation::new(
                format!("{}/{}/AS{}", country, city, p["asn"].as_u64().unwrap_or(0)),
                LatLon::new(lat, lon),
                min,
            )
            .with_loc_err(PROBE_LOC_ERR_KM)
            .with_kind(if is_datacenter(&p["tags"]) {
                VantageKind::Datacenter
            } else {
                VantageKind::Eyeball
            });
            o.city = Some(city.to_owned());
            o.country = Some(country.to_owned());
            o.network = p["network"].as_str().map(str::to_owned);
            batch.observations.push(o);
        }
        Ok(batch)
    }
}

fn is_datacenter(tags: &Value) -> bool {
    tags.as_array()
        .is_some_and(|t| t.iter().any(|x| x.as_str() == Some("datacenter-network")))
}

/// Chooses the next round of probes for a single-site target.
///
/// `wide` of them are spread over everything light speed still allows. That
/// region is a proof, so probing it can never be led astray by a confident
/// but wrong estimate. The rest are spread over the likely region, to
/// sharpen it. Datacentre probes are preferred when there are enough.
pub fn pick_adaptive<'a>(
    sites: &'a [Site],
    feasible: impl Fn(LatLon) -> bool,
    likely: impl Fn(LatLon) -> bool,
    best: LatLon,
    used: &[LatLon],
    k: usize,
    wide: usize,
) -> Vec<&'a Site> {
    let free: Vec<&Site> = sites
        .iter()
        .filter(|s| used.iter().all(|u| u.dist_km(s.pos) > 15.0) && feasible(s.pos))
        .collect();
    let prefer_dc = |pool: Vec<&'a Site>, k: usize| -> Vec<&'a Site> {
        let dc: Vec<&Site> = pool.iter().copied().filter(|s| s.datacenter > 0).collect();
        if dc.len() >= k * 2 {
            dc
        } else {
            pool
        }
    };
    let mut taken: Vec<LatLon> = used.to_vec();
    let mut out: Vec<&Site> = Vec::new();
    let add = |pool: Vec<&'a Site>, n: usize, out: &mut Vec<&'a Site>, taken: &mut Vec<LatLon>| {
        let pool: Vec<&Site> = pool
            .into_iter()
            .filter(|s| taken.iter().all(|u| u.dist_km(s.pos) > 15.0))
            .collect();
        for i in places::spread(&pool, |s| s.pos, taken, n) {
            out.push(pool[i]);
        }
        taken.extend(out.iter().map(|s| s.pos));
    };
    let wide = wide.min(k);
    add(prefer_dc(free.clone(), wide), wide, &mut out, &mut taken);
    let likely_sites: Vec<&Site> = free.iter().copied().filter(|s| likely(s.pos)).collect();
    let n = k - out.len();
    add(prefer_dc(likely_sites, n), n, &mut out, &mut taken);
    if out.len() < k {
        // Not enough probes in the regions: take the closest to the estimate.
        let mut rest: Vec<&Site> = free
            .iter()
            .copied()
            .filter(|s| taken.iter().all(|u| u.dist_km(s.pos) > 15.0))
            .collect();
        rest.sort_by(|a, b| a.pos.dist_km(best).total_cmp(&b.pos.dist_km(best)));
        out.extend(rest.into_iter().take(k - out.len()));
    }
    if out.is_empty() {
        out = pick_near(sites, best, used, k);
    }
    out
}

/// Chooses sites that cover the globe evenly, preferring cities with several
/// probes so that one offline probe does not leave a hole.
pub fn pick_spread<'a>(sites: &'a [Site], used: &[LatLon], k: usize) -> Vec<&'a Site> {
    let solid: Vec<&Site> = sites.iter().filter(|s| s.probes >= 2).collect();
    let pool: Vec<&Site> = if solid.len() >= k * 3 {
        solid
    } else {
        sites.iter().collect()
    };
    places::spread(&pool, |s| s.pos, used, k)
        .into_iter()
        .map(|i| pool[i])
        .collect()
}

/// Chooses the sites closest to the current estimate that are not yet used.
pub fn pick_near<'a>(
    sites: &'a [Site],
    center: LatLon,
    used: &[LatLon],
    k: usize,
) -> Vec<&'a Site> {
    places::nearest(sites, |s| s.pos, center, used, k, 15.0)
        .into_iter()
        .map(|i| &sites[i])
        .collect()
}
