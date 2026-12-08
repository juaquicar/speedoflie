//! speedoflie: GeoIP can lie. Physics can't.

mod geoip;
mod globalping;
mod places;
mod report;
mod tcpping;
mod termmap;

use clap::{Args, Parser, Subcommand};
use globalping::Method;
use report::{Report, Style, Target};
use speedoflie_core::{
    analyse, locate, DelayModel, LatLon, Medium, Observation, SolveOptions, Topology,
};
use std::io::{IsTerminal, Read, Write};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "speedoflie",
    version,
    about = "GeoIP can lie. Physics can't.",
    long_about = "Finds where a server or VPN exit physically is, using nothing but round-trip times \
and the speed of light.\n\nEvery measurement proves the target lies within a certain distance of a \
vantage point. Enough of them leave only one region standing, and any claimed location outside it \
would require faster-than-light signalling."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Locate any host or IP address, measuring from probes around the world
    Locate(LocateArgs),
    /// Locate this machine's Internet exit: your VPN server, proxy or ISP
    Me(MeArgs),
    /// Solve from measurements you already have (JSON file, or - for stdin)
    Solve(SolveArgs),
}

#[derive(Args)]
struct Common {
    /// Check a claimed location: a city ("Monaco", "Valencia, ES") or "lat,lon". Repeatable
    #[arg(long, value_name = "PLACE")]
    claim: Vec<String>,
    /// Do not ask public GeoIP services what they claim about the address
    #[arg(long)]
    no_geoip: bool,
    /// Use the speed of light in vacuum for hard limits instead of fibre
    #[arg(long)]
    vacuum: bool,
    /// Print the full report as JSON
    #[arg(long)]
    json: bool,
    /// Write an interactive map of the result to this HTML file
    #[arg(long, value_name = "FILE")]
    html: Option<String>,
    /// Write the regions and points to this GeoJSON file
    #[arg(long, value_name = "FILE")]
    geojson: Option<String>,
    /// Save the raw measurements to replay later with `solve`
    #[arg(long, value_name = "FILE")]
    save: Option<String>,
    /// Exit with status 2 if a claimed location is physically impossible
    #[arg(long)]
    strict: bool,
    /// Weigh every place equally instead of favouring where cities are
    #[arg(long)]
    no_prior: bool,
    /// Use your own delay model (JSON written by tools/calibrate/fit_model.py)
    #[arg(long, value_name = "FILE")]
    model: Option<String>,
    /// Disable colour (also honoured: the NO_COLOR environment variable)
    #[arg(long)]
    no_color: bool,
    /// Do not print progress
    #[arg(short, long)]
    quiet: bool,
}

#[derive(Args)]
struct LocateArgs {
    /// Host name or IP address
    target: String,
    /// Vantage points to spend. Anonymous Globalping use allows 250 per hour
    #[arg(short = 'n', long, default_value_t = 60, value_parser = clap::value_parser!(u32).range(8..=400))]
    probes: u32,
    /// Time a TCP handshake to this port instead of ICMP echo
    #[arg(long, value_name = "PORT")]
    tcp: Option<u16>,
    #[command(flatten)]
    common: Common,
}

#[derive(Args)]
struct MeArgs {
    /// Measure through a SOCKS5 proxy to find where *it* exits (socks5://[user:pass@]host:port)
    #[arg(long, value_name = "URL")]
    proxy: Option<String>,
    /// Landmark servers to measure against
    #[arg(short = 'n', long, default_value_t = 110, value_parser = clap::value_parser!(u32).range(20..=600))]
    anchors: u32,
    #[command(flatten)]
    common: Common,
}

#[derive(Args)]
struct SolveArgs {
    /// JSON with an "observations" array (see --save), or - for stdin
    file: String,
    /// Measurements share an unknown delay (taken through a tunnel or proxy)
    #[arg(long)]
    common_offset: bool,
    /// Vantage points allowed to be wrong about their own position
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u64).range(0..=3))]
    tolerate: u64,
    #[command(flatten)]
    common: Common,
}

struct Ui {
    quiet: bool,
    tty: bool,
}

impl Ui {
    fn step(&self, msg: &str) {
        if self.quiet {
            return;
        }
        if self.tty {
            eprint!("\r\x1b[2K  \x1b[38;5;245m{msg}\x1b[0m");
            let _ = std::io::stderr().flush();
        } else {
            eprintln!("{msg}");
        }
    }

    fn done(&self) {
        if !self.quiet && self.tty {
            eprint!("\r\x1b[2K");
            let _ = std::io::stderr().flush();
        }
    }
}

fn ui(c: &Common) -> Ui {
    Ui {
        quiet: c.quiet || c.json,
        tty: std::io::stderr().is_terminal(),
    }
}

fn options(c: &Common, common_offset: bool, tolerate: usize) -> SolveOptions {
    SolveOptions {
        medium: if c.vacuum {
            Medium::Vacuum
        } else {
            Medium::Fiber
        },
        common_offset,
        tolerate,
        prior: (!c.no_prior).then(places::prior),
        raster: if common_offset { 112 } else { 176 },
        ..Default::default()
    }
}

/// The delay model to use: the embedded one unless `--model` says otherwise.
fn model(c: &Common) -> Result<DelayModel, String> {
    match &c.model {
        None => Ok(DelayModel::embedded().clone()),
        Some(path) => {
            let text =
                std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
            DelayModel::from_json(&text).map_err(|e| format!("{path}: {e}"))
        }
    }
}

fn user_claims(c: &Common) -> Result<Vec<geoip::Claim>, String> {
    c.claim.iter().map(|s| geoip::parse_claim(s)).collect()
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match &cli.cmd {
        Cmd::Locate(a) => run_locate(a).map(|r| (r, &a.common)),
        Cmd::Me(a) => run_me(a).map(|r| (r, &a.common)),
        Cmd::Solve(a) => run_solve(a).map(|r| (r, &a.common)),
    };
    match result.and_then(|(r, c)| emit(&r, c).map(|_| (r, c))) {
        Ok((r, c)) if c.strict && r.lie_detected() => ExitCode::from(2),
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("speedoflie: {e}");
            ExitCode::FAILURE
        }
    }
}

fn emit(r: &Report, c: &Common) -> Result<(), String> {
    if let Some(path) = &c.html {
        std::fs::write(path, report::to_html(r))
            .map_err(|e| format!("cannot write {path}: {e}"))?;
    }
    if let Some(path) = &c.geojson {
        let s = serde_json::to_string(&report::to_geojson(r)).map_err(|e| e.to_string())?;
        std::fs::write(path, s).map_err(|e| format!("cannot write {path}: {e}"))?;
    }
    let mut out = std::io::stdout().lock();
    let res = if c.json {
        serde_json::to_string_pretty(r)
            .map_err(|e| e.to_string())
            .and_then(|s| writeln!(out, "{s}").map_err(|e| e.to_string()))
    } else {
        let tty = std::io::stdout().is_terminal();
        let forced = std::env::var_os("CLICOLOR_FORCE").is_some_and(|v| v != "0");
        let color = (tty || forced) && !c.no_color && std::env::var_os("NO_COLOR").is_none();
        let width = std::env::var("COLUMNS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(100);
        write!(out, "{}", report::render_text(r, &Style { color, width }))
            .map_err(|e| e.to_string())
    };
    // A closed pipe (`| head`) is not an error worth reporting.
    match res {
        Err(e) if e.contains("Broken pipe") => Ok(()),
        other => other,
    }?;
    if !c.json && !c.quiet {
        for (path, what) in [(&c.html, "interactive map"), (&c.geojson, "GeoJSON")] {
            if let Some(p) = path {
                eprintln!("  {what} written to {p}");
            }
        }
    }
    Ok(())
}

fn save_observations(
    path: &Option<String>,
    target: &str,
    obs: &[Observation],
) -> Result<(), String> {
    let Some(path) = path else { return Ok(()) };
    let v = serde_json::json!({ "target": target, "observations": obs });
    std::fs::write(
        path,
        serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("cannot write {path}: {e}"))
}

fn resolve(host: &str) -> Result<IpAddr, String> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ip);
    }
    let addrs: Vec<IpAddr> = (host, 0)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {host}: {e}"))?
        .map(|a| a.ip())
        .collect();
    addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or(addrs.first())
        .copied()
        .ok_or_else(|| format!("cannot resolve {host}"))
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast())
        }
        IpAddr::V6(v) => {
            !(v.is_loopback()
                || v.is_unspecified()
                || (v.segments()[0] & 0xfe00) == 0xfc00
                || (v.segments()[0] & 0xffc0) == 0xfe80)
        }
    }
}

fn run_locate(a: &LocateArgs) -> Result<Report, String> {
    let ui = ui(&a.common);
    // Probe positions are city-level and occasionally wrong: never let a
    // single one decide what is possible.
    let opts = options(&a.common, false, 1);
    let model = model(&a.common)?;
    let mut claims = user_claims(&a.common)?;
    let ip = resolve(&a.target)?;
    if !is_public(ip) {
        return Err(format!(
            "{ip} is not a public address; probes on the Internet cannot reach it"
        ));
    }
    let ip_s = ip.to_string();

    let mut gp = globalping::Client::new();
    ui.step("listing Globalping probes...");
    let sites = gp.sites()?;
    if sites.is_empty() {
        return Err("Globalping reports no connected probes".into());
    }

    let total = a.probes as usize;
    let k1 = (total * 2 / 5).max(8).min(total);
    let mut method = a.tcp.map(Method::Tcp).unwrap_or(Method::Icmp);
    let mut obs: Vec<Observation> = Vec::new();
    let mut used_pos: Vec<LatLon> = Vec::new();
    let mut silent = 0;
    let mut notes = Vec::new();
    let mut spent = 0usize;

    // Round 1: the whole planet.
    let first = globalping::pick_spread(&sites, &[], k1);
    ui.step(&format!(
        "round 1: pinging {ip_s} from {} places around the world...",
        first.len()
    ));
    let mut b = gp.ping(&ip_s, &first, method, 4)?;
    spent += first.len();
    if b.observations.is_empty() && a.tcp.is_none() {
        // No ICMP replies at all: many hosts filter ping. Try the web ports
        // from a handful of probes before giving up.
        for port in [443u16, 80] {
            let few: Vec<&globalping::Site> = first.iter().copied().take(6).collect();
            ui.step(&format!("no ICMP reply; trying TCP port {port}..."));
            let t = gp.ping(&ip_s, &few, Method::Tcp(port), 3)?;
            spent += few.len();
            if !t.observations.is_empty() {
                method = Method::Tcp(port);
                notes.push(format!("The target ignores ICMP echo; round-trip times are TCP handshakes on port {port}."));
                let rest: Vec<&globalping::Site> = first.iter().copied().skip(6).collect();
                b = gp.ping(&ip_s, &rest, method, 4)?;
                spent += rest.len();
                b.observations.extend(t.observations);
                break;
            }
        }
    }
    if b.observations.is_empty() {
        return Err(format!("{ip_s} did not answer any probe (ICMP, TCP 443 or TCP 80). Try --tcp PORT with a port you know is open."));
    }
    used_pos.extend(first.iter().map(|s| s.pos));
    silent += b.silent;
    obs.extend(b.observations);

    // Later rounds. Half of each goes across everything light speed still
    // allows, half across the likely region; the last one only sharpens.
    const ROUNDS: usize = 5;
    let mut budget = total.saturating_sub(spent);
    for round in 2..=ROUNDS {
        if budget == 0 {
            break;
        }
        let k = budget.div_ceil(ROUNDS + 1 - round).min(budget);
        let cons = analyse(&obs, opts.medium);
        let next: Vec<&globalping::Site> = match cons.topology {
            Topology::Anycast => {
                ui.step(&format!(
                    "round {round}: anycast detected, counting sites with {k} more probes..."
                ));
                globalping::pick_spread(&sites, &used_pos, k)
            }
            Topology::Unicast => {
                let Ok(est) = locate(
                    &obs,
                    &cons.inliers,
                    &model,
                    &SolveOptions {
                        raster: 96,
                        ..opts.clone()
                    },
                ) else {
                    break;
                };
                let last = est.credible.len().saturating_sub(1);
                let wide = if round == ROUNDS { 0 } else { k.div_ceil(2) };
                ui.step(&format!(
                    "round {round}: {k} probes inside the {:.1} million km² light speed still allows...",
                    est.feasible.area_km2 / 1e6
                ));
                globalping::pick_adaptive(
                    &sites,
                    |p| est.in_feasible(p),
                    |p| est.in_credible(last, p),
                    est.best,
                    &used_pos,
                    k,
                    wide,
                )
            }
        };
        if next.is_empty() {
            break;
        }
        let b = gp.ping(&ip_s, &next, method, 4)?;
        used_pos.extend(next.iter().map(|s| s.pos));
        budget = budget.saturating_sub(next.len());
        silent += b.silent;
        obs.extend(b.observations);
    }

    if !a.common.no_geoip {
        ui.step("asking GeoIP databases what they claim...");
        claims.extend(geoip::lookup(Some(&ip_s)));
    }
    ui.done();
    save_observations(&a.common.save, &a.target, &obs)?;
    if let Some(left) = gp.remaining {
        if left < 60 {
            notes.push(format!(
                "{left} Globalping probe-measurements left this hour for your address."
            ));
        }
    }
    let target = Target {
        input: a.target.clone(),
        ip: Some(ip_s),
        operator: claims.iter().find_map(|c| c.org.clone()),
        method: method.label(),
        vantage: "Globalping probes".into(),
    };
    Ok(report::build(
        "locate", target, &obs, silent, &claims, &opts, &model, notes,
    ))
}

fn run_me(a: &MeArgs) -> Result<Report, String> {
    let ui = ui(&a.common);
    let opts = options(&a.common, true, 0);
    let model = model(&a.common)?;
    let mut claims = user_claims(&a.common)?;
    let proxy = a.proxy.as_deref().map(tcpping::Socks5::parse).transpose()?;
    let anchors = places::anchors();
    let total = a.anchors as usize;
    let mut notes = Vec::new();

    let mut obs: Vec<Observation> = Vec::new();
    let mut used_pos: Vec<LatLon> = Vec::new();
    let mut silent = 0;

    let run = |idx: &[usize], label: &str, obs: &mut Vec<Observation>, silent: &mut usize| {
        let addrs: Vec<SocketAddr> = idx
            .iter()
            .filter_map(|&i| {
                anchors[i]
                    .ip
                    .parse::<IpAddr>()
                    .ok()
                    .map(|ip| SocketAddr::new(ip, anchors[i].port))
            })
            .collect();
        let n = addrs.len();
        let progress = |done: usize| ui.step(&format!("{label}: {done}/{n} handshakes timed..."));
        let res = tcpping::measure_all(&addrs, proxy.as_ref(), 5, 16, &progress);
        for (&i, r) in idx.iter().zip(res) {
            let an = &anchors[i];
            match r {
                Some(ms) => {
                    let mut o = Observation::new(
                        an.fqdn.trim_end_matches(".anchors.atlas.ripe.net"),
                        an.pos,
                        ms,
                    )
                    .with_loc_err(5.0);
                    o.city = (!an.city.is_empty()).then(|| an.city.to_owned());
                    o.country = Some(an.country.to_owned());
                    obs.push(o);
                }
                None => *silent += 1,
            }
        }
    };

    let k1 = (total * 3 / 5).max(16);
    let first = places::spread(anchors, |x| x.pos, &[], k1);
    used_pos.extend(first.iter().map(|&i| anchors[i].pos));
    run(&first, "round 1 (worldwide)", &mut obs, &mut silent);
    if obs.len() < 5 {
        return Err(match &proxy {
            Some(p) => format!(
                "only {} landmarks answered through proxy {}; is it a working SOCKS5 proxy?",
                obs.len(),
                p.label
            ),
            None => format!(
                "only {} landmarks answered; is this machine online?",
                obs.len()
            ),
        });
    }

    let mut budget = total.saturating_sub(first.len());
    let mut round = 2;
    while budget >= 6 && round <= 3 {
        let cons = analyse(&obs, opts.medium);
        let Ok(est) = locate(
            &obs,
            &cons.inliers,
            &model,
            &SolveOptions {
                raster: 72,
                ..opts.clone()
            },
        ) else {
            break;
        };
        let k = if round == 2 { budget * 3 / 5 } else { budget };
        let next = places::nearest(anchors, |x| x.pos, est.best, &used_pos, k, 8.0);
        if next.is_empty() {
            break;
        }
        used_pos.extend(next.iter().map(|&i| anchors[i].pos));
        let near = places::describe(est.best)
            .map(|(c, _)| c.name)
            .unwrap_or("the estimate");
        run(
            &next,
            &format!("round {round} (around {near})"),
            &mut obs,
            &mut silent,
        );
        budget = budget.saturating_sub(next.len());
        round += 1;
    }

    let mut my_ip = None;
    if !a.common.no_geoip {
        if proxy.is_some() {
            notes.push("GeoIP lookups are skipped in proxy mode; pass --claim to check a specific location.".into());
        } else {
            ui.step("asking GeoIP databases where they think you are...");
            let found = geoip::lookup(None);
            my_ip = found.iter().find_map(|c| c.ip.clone());
            claims.extend(found);
        }
    }
    ui.done();
    save_observations(&a.common.save, "me", &obs)?;
    let target = Target {
        input: match &proxy {
            Some(p) => format!("exit of proxy {}", p.label),
            None => "your Internet exit".into(),
        },
        ip: my_ip,
        operator: claims.iter().find_map(|c| c.org.clone()),
        method: if proxy.is_some() {
            "SOCKS5 CONNECT timing".into()
        } else {
            "TCP handshake".into()
        },
        vantage: "this machine, against RIPE Atlas anchors".into(),
    };
    Ok(report::build(
        "me", target, &obs, silent, &claims, &opts, &model, notes,
    ))
}

fn run_solve(a: &SolveArgs) -> Result<Report, String> {
    let opts = options(&a.common, a.common_offset, a.tolerate as usize);
    let model = model(&a.common)?;
    let claims = user_claims(&a.common)?;
    let text = if a.file == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| format!("stdin: {e}"))?;
        s
    } else {
        std::fs::read_to_string(&a.file).map_err(|e| format!("cannot read {}: {e}", a.file))?
    };
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", a.file))?;
    let list = if v.is_array() {
        v.clone()
    } else {
        v["observations"].clone()
    };
    let obs: Vec<Observation> = serde_json::from_value(list)
        .map_err(|e| format!("{}: expected observations like {{\"id\":..,\"pos\":{{\"lat\":..,\"lon\":..}},\"rtt_ms\":..}}: {e}", a.file))?;
    if obs.is_empty() {
        return Err("no observations in input".into());
    }
    if let Some(bad) = obs.iter().find(|o| {
        !(o.rtt_ms.is_finite()
            && o.rtt_ms > 0.0
            && o.pos.lat.abs() <= 90.0
            && o.pos.lon.abs() <= 360.0)
    }) {
        return Err(format!(
            "observation \"{}\" has an invalid position or round-trip time",
            bad.id
        ));
    }
    save_observations(
        &a.common.save,
        v["target"].as_str().unwrap_or("replay"),
        &obs,
    )?;
    let target = Target {
        input: v["target"].as_str().unwrap_or(&a.file).to_owned(),
        ip: None,
        operator: None,
        method: "supplied measurements".into(),
        vantage: "supplied".into(),
    };
    Ok(report::build(
        "solve",
        target,
        &obs,
        0,
        &claims,
        &opts,
        &model,
        Vec::new(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_definition_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn private_addresses_are_rejected() {
        for ip in [
            "10.0.0.1",
            "192.168.1.1",
            "127.0.0.1",
            "169.254.1.1",
            "::1",
            "fd00::1",
            "fe80::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "8.8.8.8", "2606:4700:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn resolves_literals_without_dns() {
        assert_eq!(resolve("192.0.2.7").unwrap().to_string(), "192.0.2.7");
    }
}
