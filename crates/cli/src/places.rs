//! Embedded reference data: cities and landmark servers.

use speedoflie_core::LatLon;
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct City {
    pub name: &'static str,
    ascii: &'static str,
    pub country: &'static str,
    pub pos: LatLon,
    pub population: u32,
}

/// Where servers tend to be: a density built from the cities, each counted
/// by the square root of its population (a metropolis has more servers
/// than a town, but not a hundred times more) and smeared over 150 km.
pub fn prior() -> std::sync::Arc<speedoflie_core::Prior> {
    static PRIOR: std::sync::OnceLock<std::sync::Arc<speedoflie_core::Prior>> =
        std::sync::OnceLock::new();
    PRIOR
        .get_or_init(|| {
            let pts = cities()
                .iter()
                .map(|c| (c.pos, (c.population.max(1000) as f64).sqrt()));
            std::sync::Arc::new(speedoflie_core::Prior::from_points(pts, 150.0, 0.02))
        })
        .clone()
}

const CITIES_TSV: &str = include_str!("../data/cities.tsv");
const ANCHORS_TSV: &str = include_str!("../data/anchors.tsv");

/// Cities over 40k inhabitants, largest first.
pub fn cities() -> &'static [City] {
    static C: OnceLock<Vec<City>> = OnceLock::new();
    C.get_or_init(|| {
        CITIES_TSV
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let mut f = l.split('\t');
                let name = f.next()?;
                let ascii = f.next()?;
                let country = f.next()?;
                let lat = f.next()?.parse().ok()?;
                let lon = f.next()?.parse().ok()?;
                let population = f.next()?.parse().ok()?;
                Some(City {
                    name,
                    ascii,
                    country,
                    pos: LatLon::new(lat, lon),
                    population,
                })
            })
            .collect()
    })
}

fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Looks a city up by name, optionally followed by a country code
/// ("Paris", "paris, fr", "Valencia ES"). The most populous match wins.
pub fn find_city(query: &str) -> Option<&'static City> {
    let q = query.trim();
    let (name, cc) = match q.rsplit_once([',', ' ']) {
        Some((n, c))
            if c.trim().len() == 2
                && c.trim().chars().all(|ch| ch.is_ascii_alphabetic())
                && !n.trim().is_empty() =>
        {
            (
                n.trim().trim_end_matches(','),
                Some(c.trim().to_ascii_uppercase()),
            )
        }
        _ => (q, None),
    };
    let key = fold(name);
    if key.is_empty() {
        return None;
    }
    let matches = |c: &&City| {
        (fold(c.name) == key || (!c.ascii.is_empty() && fold(c.ascii) == key))
            && cc.as_deref().is_none_or(|k| k == c.country)
    };
    // The list is sorted by population, so the first hit is the largest.
    cities().iter().find(matches).or_else(|| {
        // "New York" is stored as "New York City": accept a unique-ish prefix.
        (cc.is_none() && key.len() >= 5)
            .then(|| {
                cities()
                    .iter()
                    .find(|c| fold(c.name).starts_with(&key) || fold(c.ascii).starts_with(&key))
            })
            .flatten()
    })
}

/// A human reference point for a coordinate: the nearest large city if one
/// is close, otherwise the nearest city of any size.
pub fn describe(p: LatLon) -> Option<(&'static City, f64)> {
    let mut near_big: Option<(&City, f64)> = None;
    let mut near_any: Option<(&City, f64)> = None;
    for c in cities() {
        // Cheap reject before the trigonometry.
        if (c.pos.lat - p.lat).abs() > 12.0 {
            continue;
        }
        let d = c.pos.dist_km(p);
        if near_any.is_none_or(|(_, b)| d < b) {
            near_any = Some((c, d));
        }
        if c.population >= 250_000 && near_big.is_none_or(|(_, b)| d < b) {
            near_big = Some((c, d));
        }
    }
    match (near_big, near_any) {
        (Some(b), Some(a)) if b.1 <= a.1 + 60.0 => Some(b),
        (_, a) => a.or(near_big),
    }
}

/// The largest cities for which `inside` holds, skipping suburbs.
pub fn cities_where(inside: impl Fn(LatLon) -> bool, limit: usize) -> Vec<&'static City> {
    let mut out: Vec<&'static City> = Vec::new();
    for c in cities().iter().filter(|c| inside(c.pos)) {
        if out.iter().all(|o| o.pos.dist_km(c.pos) > 30.0) {
            out.push(c);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct Anchor {
    pub fqdn: &'static str,
    pub ip: &'static str,
    pub port: u16,
    pub pos: LatLon,
    pub country: &'static str,
    pub city: &'static str,
}

/// RIPE Atlas anchors: servers hosted in data centres whose coordinates are
/// supplied by their operators, and which exist to be measured against.
pub fn anchors() -> &'static [Anchor] {
    static A: OnceLock<Vec<Anchor>> = OnceLock::new();
    A.get_or_init(|| {
        ANCHORS_TSV
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let mut f = l.split('\t');
                let fqdn = f.next()?;
                let ip = f.next()?;
                let port = f.next()?.parse().ok()?;
                let lat = f.next()?.parse().ok()?;
                let lon = f.next()?.parse().ok()?;
                let country = f.next()?;
                let city = f.next().unwrap_or("");
                Some(Anchor {
                    fqdn,
                    ip,
                    port,
                    pos: LatLon::new(lat, lon),
                    country,
                    city,
                })
            })
            .collect()
    })
}

/// Farthest-point sampling: picks `k` items that cover the globe as evenly
/// as the candidates allow. `taken` are positions already covered.
pub fn spread<T>(
    items: &[T],
    pos: impl Fn(&T) -> LatLon,
    taken: &[LatLon],
    k: usize,
) -> Vec<usize> {
    let mut min_d: Vec<f64> = items
        .iter()
        .map(|it| {
            taken
                .iter()
                .map(|t| t.dist_km(pos(it)))
                .fold(f64::INFINITY, f64::min)
        })
        .collect();
    let mut out = Vec::new();
    while out.len() < k.min(items.len()) {
        let next = if out.is_empty() && taken.is_empty() {
            0
        } else {
            match (0..items.len()).max_by(|&a, &b| min_d[a].total_cmp(&min_d[b])) {
                Some(i) if min_d[i] > 0.0 => i,
                _ => break,
            }
        };
        out.push(next);
        let p = pos(&items[next]);
        for (i, it) in items.iter().enumerate() {
            min_d[i] = min_d[i].min(p.dist_km(pos(it)));
        }
    }
    out
}

/// Indices of the `k` items nearest to `center`, skipping those within
/// `min_gap_km` of a position already used.
pub fn nearest<T>(
    items: &[T],
    pos: impl Fn(&T) -> LatLon,
    center: LatLon,
    used: &[LatLon],
    k: usize,
    min_gap_km: f64,
) -> Vec<usize> {
    let mut order: Vec<(f64, usize)> = items
        .iter()
        .enumerate()
        .map(|(i, it)| (center.dist_km(pos(it)), i))
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut picked: Vec<LatLon> = used.to_vec();
    let mut out = Vec::new();
    for (_, i) in order {
        if out.len() >= k {
            break;
        }
        let p = pos(&items[i]);
        if picked.iter().all(|u| u.dist_km(p) > min_gap_km) {
            picked.push(p);
            out.push(i);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_loads() {
        assert!(cities().len() > 5000);
        assert!(anchors().len() > 300);
        assert!(anchors().iter().all(|a| a.port == 443 || a.port == 80));
    }

    #[test]
    fn finds_cities_by_name() {
        assert_eq!(find_city("Paris").unwrap().country, "FR");
        assert_eq!(find_city("valencia, es").unwrap().country, "ES");
        assert_eq!(find_city("Valencia VE").unwrap().country, "VE");
        assert_eq!(find_city("São Paulo").unwrap().country, "BR");
        assert_eq!(find_city("sao paulo").unwrap().country, "BR");
        assert_eq!(find_city("New York").unwrap().country, "US");
        assert!(find_city("Nowhereville").is_none());
    }

    #[test]
    fn describes_a_point() {
        let (c, d) = describe(LatLon::new(50.05, 8.6)).unwrap();
        assert_eq!(c.name, "Frankfurt am Main");
        assert!(d < 20.0);
    }

    #[test]
    fn spread_covers_the_globe() {
        let a = anchors();
        let idx = spread(a, |x| x.pos, &[], 24);
        assert_eq!(idx.len(), 24);
        let south = idx.iter().filter(|&&i| a[i].pos.lat < 0.0).count();
        let west = idx.iter().filter(|&&i| a[i].pos.lon < -30.0).count();
        assert!(south >= 4 && west >= 4, "south {south} west {west}");
    }

    #[test]
    fn nearest_respects_the_gap() {
        let a = anchors();
        let c = LatLon::new(50.11, 8.68);
        let idx = nearest(a, |x| x.pos, c, &[], 8, 25.0);
        assert_eq!(idx.len(), 8);
        for (n, &i) in idx.iter().enumerate() {
            for &j in &idx[n + 1..] {
                assert!(a[i].pos.dist_km(a[j].pos) > 25.0);
            }
        }
    }
}
