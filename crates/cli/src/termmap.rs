//! A map in the terminal, drawn with braille dots.
//!
//! Every character cell holds a 2x4 dot matrix, which gives enough
//! resolution to recognise coastlines at a glance. Dots are roughly square
//! in a typical terminal font, so one scale serves both axes.

use speedoflie_core::{LatLon, Polygon};

const LAND: &[u8] = include_bytes!("../data/land.bin");

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ink {
    None,
    Land,
    Probe,
    Feasible,
    Credible,
    Bad,
    Good,
    Best,
}

impl Ink {
    fn ansi(self) -> &'static str {
        match self {
            Ink::None => "",
            Ink::Land => "\x1b[38;5;240m",
            Ink::Probe => "\x1b[38;5;39m",
            Ink::Feasible => "\x1b[38;5;220m",
            Ink::Credible => "\x1b[38;5;208m",
            Ink::Bad => "\x1b[1;38;5;196m",
            Ink::Good => "\x1b[1;38;5;46m",
            Ink::Best => "\x1b[1;38;5;231m",
        }
    }
}

pub struct Map {
    w: usize,
    h: usize,
    dots: Vec<u8>,
    ink: Vec<Ink>,
    glyph: Vec<Option<char>>,
    lon0: f64,
    lat1: f64,
    /// Degrees of latitude per dot row.
    dlat: f64,
    /// Degrees of longitude per dot column.
    dlon: f64,
}

impl Map {
    /// A map `w` x `h` characters showing a window centred on `center` that
    /// spans `lat_span` degrees of latitude.
    pub fn new(w: usize, h: usize, center: LatLon, lat_span: f64) -> Map {
        let lat_span = lat_span.clamp(0.5, 170.0);
        let lat1 = (center.lat + lat_span / 2.0).min(89.0);
        let lat0 = (lat1 - lat_span).max(-89.0);
        let lat1 = (lat0 + lat_span).min(89.0);
        let dlat = (lat1 - lat0) / (h * 4) as f64;
        // Square dots: stretch longitude by 1/cos(latitude) at the centre.
        let mid = ((lat0 + lat1) / 2.0).to_radians().cos().max(0.2);
        let dlon = (dlat / mid).min(360.0 / (w * 2) as f64);
        let lon0 = center.lon - dlon * w as f64;
        Map {
            w,
            h,
            dots: vec![0; w * h],
            ink: vec![Ink::None; w * h],
            glyph: vec![None; w * h],
            lon0,
            lat1,
            dlat,
            dlon,
        }
    }

    /// A whole-world map.
    pub fn world(w: usize, h: usize) -> Map {
        let dlon = 360.0 / (w * 2) as f64;
        let dlat = 150.0 / (h * 4) as f64;
        Map {
            w,
            h,
            dots: vec![0; w * h],
            ink: vec![Ink::None; w * h],
            glyph: vec![None; w * h],
            lon0: -180.0,
            lat1: 82.0,
            dlat,
            dlon,
        }
    }

    /// Dot coordinates of a position, if it falls in the window. Longitudes
    /// are tried in every equivalent turn.
    fn dot(&self, p: LatLon) -> Option<(i64, i64)> {
        let y = ((self.lat1 - p.lat) / self.dlat).floor() as i64;
        if y < 0 || y >= (self.h * 4) as i64 {
            return None;
        }
        for turn in [0.0, -360.0, 360.0] {
            let x = ((p.lon + turn - self.lon0) / self.dlon).floor() as i64;
            if x >= 0 && x < (self.w * 2) as i64 {
                return Some((x, y));
            }
        }
        None
    }

    fn set(&mut self, x: i64, y: i64, ink: Ink) {
        if x < 0 || y < 0 || x >= (self.w * 2) as i64 || y >= (self.h * 4) as i64 {
            return;
        }
        let (cx, cy) = ((x / 2) as usize, (y / 4) as usize);
        // Braille dot numbering: column-major, with the bottom row last.
        let bit = match (x % 2, y % 4) {
            (0, 0) => 0x01,
            (0, 1) => 0x02,
            (0, 2) => 0x04,
            (1, 0) => 0x08,
            (1, 1) => 0x10,
            (1, 2) => 0x20,
            (0, 3) => 0x40,
            _ => 0x80,
        };
        let c = cy * self.w + cx;
        if ink >= self.ink[c] {
            if ink > self.ink[c] {
                // A stronger layer takes the cell over.
                self.dots[c] = 0;
                self.ink[c] = ink;
            }
            self.dots[c] |= bit;
        }
    }

    pub fn point(&mut self, p: LatLon, ink: Ink) {
        if let Some((x, y)) = self.dot(p) {
            self.set(x, y, ink);
        }
    }

    /// Draws a polyline, sampling densely enough to leave no gaps.
    pub fn line(&mut self, pts: &[LatLon], ink: Ink) {
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let mut dl = b.lon - a.lon;
            if dl > 180.0 {
                dl -= 360.0;
            } else if dl < -180.0 {
                dl += 360.0;
            }
            let steps = (((b.lat - a.lat).abs() / self.dlat)
                .max(dl.abs() / self.dlon)
                .ceil() as usize)
                .clamp(1, 4000);
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                self.point(
                    LatLon::new(a.lat + (b.lat - a.lat) * t, a.lon + dl * t),
                    ink,
                );
            }
        }
    }

    pub fn coastlines(&mut self) {
        let mut i = 0;
        let mut ring: Vec<LatLon> = Vec::new();
        while i + 2 <= LAND.len() {
            let n = u16::from_le_bytes([LAND[i], LAND[i + 1]]) as usize;
            i += 2;
            ring.clear();
            for _ in 0..n {
                if i + 4 > LAND.len() {
                    break;
                }
                let lon = i16::from_le_bytes([LAND[i], LAND[i + 1]]) as f64 / 100.0;
                let lat = i16::from_le_bytes([LAND[i + 2], LAND[i + 3]]) as f64 / 100.0;
                ring.push(LatLon::new(lat, lon));
                i += 4;
            }
            self.line(&ring, Ink::Land);
        }
    }

    pub fn outline(&mut self, polys: &[Polygon], ink: Ink) {
        for p in polys {
            self.line(&p.outer, ink);
            for h in &p.holes {
                self.line(h, ink);
            }
        }
    }

    /// Shades the inside of polygons with a sparse dot pattern.
    pub fn shade(&mut self, polys: &[Polygon], ink: Ink) {
        let inside = |p: LatLon| {
            [-360.0, 0.0, 360.0].iter().any(|s| {
                let q = LatLon::new(p.lat, p.lon + s);
                polys.iter().any(|poly| {
                    ring_contains(&poly.outer, q) && !poly.holes.iter().any(|h| ring_contains(h, q))
                })
            })
        };
        for y in 0..(self.h * 4) as i64 {
            for x in 0..(self.w * 2) as i64 {
                if (x + y) % 2 != 0 {
                    continue;
                }
                let p = LatLon::new(
                    self.lat1 - (y as f64 + 0.5) * self.dlat,
                    self.lon0 + (x as f64 + 0.5) * self.dlon,
                );
                if inside(p) {
                    self.set(x, y, ink);
                }
            }
        }
    }

    /// Places a single character at a position, on top of everything else.
    pub fn mark(&mut self, p: LatLon, ch: char, ink: Ink) {
        if let Some((x, y)) = self.dot(p) {
            let c = (y / 4) as usize * self.w + (x / 2) as usize;
            if ink >= self.ink[c] || self.glyph[c].is_none() {
                self.glyph[c] = Some(ch);
                self.ink[c] = ink;
            }
        }
    }

    pub fn render(&self, color: bool, indent: &str) -> String {
        let mut out = String::new();
        for cy in 0..self.h {
            out.push_str(indent);
            let mut cur = Ink::None;
            for cx in 0..self.w {
                let c = cy * self.w + cx;
                let ch = self.glyph[c].unwrap_or_else(|| {
                    if self.dots[c] == 0 {
                        ' '
                    } else {
                        char::from_u32(0x2800 + self.dots[c] as u32).unwrap_or(' ')
                    }
                });
                if color && ch != ' ' && self.ink[c] != cur {
                    out.push_str("\x1b[0m");
                    out.push_str(self.ink[c].ansi());
                    cur = self.ink[c];
                }
                out.push(ch);
            }
            if color && cur != Ink::None {
                out.push_str("\x1b[0m");
            }
            // Trailing blanks are noise in logs and copy-paste.
            let trimmed = out.trim_end_matches(' ').len();
            out.truncate(trimmed);
            out.push('\n');
        }
        out
    }
}

fn ring_contains(r: &[LatLon], p: LatLon) -> bool {
    if r.len() < 4 {
        return false;
    }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_map_shows_land() {
        let mut m = Map::world(80, 22);
        m.coastlines();
        let s = m.render(false, "");
        assert_eq!(s.lines().count(), 22);
        let inked = s
            .chars()
            .filter(|c| ('\u{2801}'..='\u{28ff}').contains(c))
            .count();
        assert!(inked > 200, "only {inked} cells drawn");
        assert!(!s.contains('\x1b'));
    }

    #[test]
    fn markers_land_where_expected() {
        let mut m = Map::new(60, 20, LatLon::new(40.0, 0.0), 20.0);
        m.mark(LatLon::new(40.0, 0.0), '@', Ink::Best);
        let s = m.render(false, "");
        let row = s.lines().position(|l| l.contains('@')).unwrap();
        assert!((9..=11).contains(&row));
        let col = s
            .lines()
            .nth(row)
            .unwrap()
            .chars()
            .position(|c| c == '@')
            .unwrap();
        assert!((29..=31).contains(&col));
        // Outside the window nothing is drawn and nothing panics.
        m.mark(LatLon::new(-60.0, 120.0), '#', Ink::Bad);
        assert!(!m.render(false, "").contains('#'));
    }

    #[test]
    fn stronger_ink_wins_a_cell() {
        let mut m = Map::new(10, 5, LatLon::new(0.0, 0.0), 10.0);
        let p = LatLon::new(0.0, 0.0);
        m.point(p, Ink::Land);
        m.point(p, Ink::Credible);
        m.point(p, Ink::Land);
        assert!(m.render(true, "").contains(Ink::Credible.ansi()));
    }
}
