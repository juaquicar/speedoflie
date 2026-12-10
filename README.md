<h1 align="center">speedoflie</h1>

<p align="center"><b>GeoIP can lie. Physics can't.</b></p>

<p align="center">
Find where a server or VPN exit <i>physically</i> is, using nothing but ping times and the speed of light.<br>
One command, no API key, no GeoIP database.
</p>

<p align="center">
  <a href="https://github.com/juaquicar/speedoflie/actions/workflows/ci.yml"><img src="https://github.com/juaquicar/speedoflie/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-ffcf40" alt="AGPL-3.0"></a>
  <img src="https://img.shields.io/badge/rust-1.82%2B-ffcf40" alt="Rust 1.82+">
  <a href="https://juaquicar.github.io/speedoflie/"><img src="https://img.shields.io/badge/read-the%20dossier-4db5ff" alt="Dossier"></a>
</p>

<p align="center"><img src="docs/img/replay.gif" alt="speedoflie replaying a proof: discs from probes around the world close in on the target" width="100%"></p>

```console
$ speedoflie solve examples/porto-alegre.json --claim "Lisbon"

  PHYSICS SAYS  around Porto Alegre, BR  29.96°S 51.15°W
                50% within 83 km · 90% within 408 km
                proven to be inside 2.8 million km² (speed of light in fibre)

  CLAIM         Lisbon, PT  ✗ IMPOSSIBLE
                Porto Alegre, BR answered in 1.7 ms from 8,801 km away.
                For that, the signal would need 34.1× the speed of light.
                21 vantage points independently rule it out
```

## The idea

A GeoIP database tells you where an address is **registered**, or where its owner **says** it is. Nobody checks. That is how a VPN can sell "servers in 90 countries" from a handful of data centres, and how fraud checks, geo-blocks and compliance rules end up trusting a text field.

But a reply cannot travel faster than light. If a computer in Porto Alegre gets an answer in 1.7 ms, the machine that answered is within about 175 km of it. There is no way around that, whatever any database says.

`speedoflie` asks dozens of computers around the world to ping the target, turns every reply into a circle the target must be inside, and intersects them. What you get is:

1. **A proof.** A region outside which the target cannot be. Any claimed location out there needs faster-than-light signalling, and the tool tells you by how much.
2. **An estimate.** Inside that region, a statistical model fitted to 167,000 real Internet paths says where the target most likely is, with honest 50 % and 90 % regions.
3. **An anycast detector.** If the circles cannot all hold at once, one machine cannot explain the answers. The tool then proves how many machines, at least, share the address.

## What it looks like

In the terminal:

<p align="center"><img src="docs/img/term-impossible.png" alt="Terminal output: a claim of Lisbon is physically impossible, the target is around Porto Alegre" width="820"></p>

As an interactive globe (`--html report.html`, one self-contained file, with a "replay the proof" animation):

<p align="center"><img src="docs/img/report-impossible.png" alt="Interactive report: the feasible region, the 50% and 90% regions, and the impossible claim" width="100%"></p>

Anycast. `1.1.1.1` answers in under a millisecond from Tirana, Cuenca, Nouméa and Brisbane at the same time. No single machine can do that:

<p align="center"><img src="docs/img/term-anycast.png" alt="Terminal output: 1.1.1.1 is anycast, at least 38 physical locations" width="820"></p>

## Install

Prebuilt binaries for Linux, macOS and Windows are on the [releases page](https://github.com/juaquicar/speedoflie/releases).

With Rust (1.82 or later):

```bash
cargo install --git https://github.com/juaquicar/speedoflie speedoflie
```

It is a single static binary of about 4 MB. The cities, coastlines, landmarks and delay model are compiled in.

Try it without touching the network. These replay real measurements saved in the repository:

```bash
git clone https://github.com/juaquicar/speedoflie && cd speedoflie
cargo run --release -- solve examples/porto-alegre.json --claim "Lisbon"
cargo run --release -- solve examples/cloudflare-dns.json
```

## Use

### Locate any server

```bash
speedoflie locate example.org
speedoflie locate 203.0.113.7 --claim "Zurich" --html report.html
speedoflie locate example.org --tcp 443        # the host drops ICMP: time TCP handshakes instead
speedoflie locate example.org -n 120           # spend more probes, get a tighter answer
```

The measurements come from [Globalping](https://globalping.io), a public network of volunteer probes. It needs no account: anonymous use allows 250 probe-measurements per hour, enough for four default runs. Set `GLOBALPING_TOKEN` for more.

By default the tool also asks two public GeoIP services (ipinfo.io and ipwho.is) what *they* claim, and checks those claims too. `--no-geoip` turns that off.

### Where does my VPN really exit?

```bash
speedoflie me                                   # this machine's Internet exit
speedoflie me --proxy socks5://127.0.0.1:1080   # where a SOCKS5 proxy really exits
speedoflie me --claim "Reykjavik"
```

Here the roles flip. Your machine is the unknown, and it times TCP handshakes to [RIPE Atlas anchors](https://atlas.ripe.net/anchors/), servers whose position is public (983 are built in; 110 are used per run). No third party measures anything. Everything you send through a tunnel shares its delay, so the solver treats that delay as one more unknown and solves for it.

### Solve from your own measurements

```bash
speedoflie solve measurements.json --claim "48.85,2.35"
cat measurements.json | speedoflie solve - --json
```

```json
{ "observations": [
    { "id": "fra", "pos": { "lat": 50.11, "lon": 8.68 }, "rtt_ms": 3.2 },
    { "id": "ams", "pos": { "lat": 52.37, "lon": 4.89 }, "rtt_ms": 9.8, "kind": "datacenter" }
] }
```

### In scripts and CI

`--strict` exits with status 2 when a claimed location is physically impossible:

```bash
speedoflie locate eu-node.example.com --claim "Frankfurt" --strict -q || echo "this node is not where the provider says"
```

`--json` prints the full report, `--geojson FILE` writes the regions for QGIS or geojson.io, and `--save FILE` keeps the raw measurements so a result can be replayed and audited later.

### As a library

The solver is a separate crate with no I/O. Feed it round-trip times from any source:

```rust
use speedoflie_core::{analyse, locate, speed_check, DelayModel, LatLon, Medium, Observation, SolveOptions};

let obs = vec![
    Observation::new("fra", LatLon::new(50.11, 8.68), 3.2),
    Observation::new("ams", LatLon::new(52.37, 4.89), 9.8),
    Observation::new("mad", LatLon::new(40.42, -3.70), 31.0),
];
let check = analyse(&obs, Medium::Fiber);          // one machine, or several?
let est = locate(&obs, &check.inliers, DelayModel::embedded(), &SolveOptions::default()).unwrap();

println!("best estimate {:?}, 90% within {:.0} km", est.best, est.credible[1].radius_km);
assert!(!est.in_feasible(LatLon::new(35.68, 139.65)));   // Tokyo is ruled out

let lisbon = speed_check(&obs, &est.used, LatLon::new(38.72, -9.14), Medium::Fiber).unwrap();
println!("a server in Lisbon would need {:.1}x the speed of light", lisbon.fraction_of_c);
```

Run it: `cargo run -p speedoflie-core --example basic`.

## How it works

**1. Every ping is a circle.** A reply that took `t` ms cannot have come from farther than `t/2 × v`. The tool uses `v = c / 1.4682`, the speed of light in optical fibre (204 km per millisecond), and adds the uncertainty in the probe's own position. `--vacuum` uses `c` itself, for the bound that holds even over microwave or satellite links.

**2. The intersection is the proof.** The region inside every circle is rasterised on an azimuthal equidistant projection centred on the tightest probe, then refined by zooming. Because probes are sometimes wrong about where *they* are, a point is only excluded when at least two independent measurements rule it out (`--tolerate`).

**3. Circles that cannot all be true mean anycast.** Two probes 9,000 km apart that both get a reply in 1 ms are talking to two different machines. The tool builds the graph of such conflicts. A few conflicts are bad probes, and are dropped. Many are anycast, and a clique in that graph is a set of probes that *each* need their own machine: a proven lower bound on the number of sites.

**4. Inside the proof, a calibrated model.** Real paths are slower than fibre in a straight line: routers, detours, queues. The extra delay is modelled as log-normal with parameters that depend on distance, plus a flat outlier term, and fitted to 167,689 anchor-to-anchor and probe-to-anchor paths measured by RIPE Atlas, with separate profiles for data-centre and home probes. Three corrections keep it honest:

- *Redundant evidence is discounted.* Ten probes in one city share most of their path, so they do not count as ten independent witnesses.
- *A prior for where servers are.* Timing alone cannot tell a city from the open ocean at the same distances. A density built from 15,000 cities breaks the tie. It never touches the proof, and `--no-prior` removes it.
- *A common delay can be solved for* when every measurement crosses the same tunnel (`me`, `--common-offset`).

**5. Probes are placed where they matter.** The first round is spread over the globe. Each later round spends half its probes across everything light speed still allows, which cannot be misled by a wrong guess, and half across the region that is currently likely.

The dossier at **[juaquicar.github.io/speedoflie](https://juaquicar.github.io/speedoflie/)** walks through all of this with pictures.

## How accurate is it?

Measured, not promised. `tools/benchmark_ripe.py` holds out 74 RIPE Atlas anchors in 62 countries, fits the delay model on the rest so nothing leaks, and locates each held-out anchor the way the CLI does. Vantage points are RIPE Atlas probes with a fixed budget per target.

| Probes spent | Median error | Within 100 km | Within 250 km | Truth inside the 90 % region | Proof holds |
|---:|---:|---:|---:|---:|---:|
| 40 | 113 km | 42 % | 65 % | 82 % | 73 of 74 |
| 60 (default) | 94 km | 51 % | 68 % | 84 % | 73 of 74 |
| 120 | 42 km | 66 % | 78 % | 88 % | 73 of 74 |

Read it like this:

- **This is city-to-region accuracy, not street accuracy.** It answers "is this server in Frankfurt or in Singapore?", and often "in which metropolitan area?". It does not find a building.
- **The 90 % region is slightly optimistic**: it contained the truth 82 to 88 % of the time. The tool reports that region's radius with every answer; when it says 1,500 km, believe it.
- **The tail is long.** One target in ten is more than 2,500 km off even with 120 probes. These are hosts in poorly connected networks (Central Asia, parts of Africa and the Middle East) whose traffic detours through another continent. The proof still holds for them. It is just wide.
- **The proof failed once in 74**: an anchor whose registered position disagrees with two probes at once. The hard region is exactly as good as the positions of the probes behind it.

Live spot checks through Globalping, 60 probes each, against servers of known position:

| Target | Truth | Error | 90 % region radius |
|---|---|---:|---:|
| RIPE anchor, Denmark | Copenhagen | 45 km | 136 km |
| RIPE anchor, Brazil | Porto Alegre | 66 km | 200 km |
| RIPE anchor, Philippines | Cebu | 350 km | 1,769 km |

Reproduce it:

```bash
python3 tools/calibrate/fetch_ripe.py pairs.csv          # about 20 minutes, public RIPE Atlas data
python3 tools/benchmark_ripe.py pairs.csv --holdout 2 --budget 60
```

## What it cannot do

- **It cannot place a target that is slow from everywhere.** A lower bound on speed would be needed, and none exists: a packet may take any detour. A host behind a satellite link is "somewhere on this hemisphere".
- **It locates whatever answers the ping.** If a load balancer or a CDN edge answers for the server, that is what you find. That is still the machine your packets reach.
- **A target can add delay, never remove it.** A host that delays its replies makes its region bigger, not wrong. To fake a location it would have to answer *before* the request arrives.
- **Probes can be mislocated.** The tolerance in step 2 absorbs one bad probe per region; a coordinated set of lying probes would defeat it.
- **Verdicts are graded for this reason.** `IMPOSSIBLE` needs at least two independent measurements. One alone gives `CONTRADICTED`. `UNLIKELY` means allowed by physics but outside the 90 % region.

## Privacy

- `locate` sends the target address to Globalping, and to ipinfo.io and ipwho.is unless you pass `--no-geoip`.
- `me` opens TCP connections from your machine to RIPE Atlas anchors, and asks the two GeoIP services for your public address unless you pass `--no-geoip`.
- `solve` makes no network request at all. Nothing is ever sent to the author or to any server of this project: there is none.

Only measure hosts you have a reason to measure. A run sends a few hundred ICMP echoes or TCP handshakes, about what a traceroute does.

## Prior work

The physics is not new, and this project does not claim it. Constraint-based geolocation goes back to Gueye, Ziviani, Crovella and Fdida (2006); Octant (Wong, Stoyanov and Sirer, 2007) added negative constraints and calibration; iGreedy (Cicalese et al., 2015) enumerated anycast sites from latency; RIPE IPmap applies these ideas to infrastructure addresses.

What did not exist is a tool that anyone can run in one command, with no account, that separates what is **proven** from what is merely **likely**, turns a claimed location into a verdict with a number attached, and shows its working.

## Repository

```
crates/core      the solver: geometry, physics, delay model, regions. No I/O.
crates/cli       the speedoflie binary: probing, GeoIP claims, terminal map, HTML report
tools/calibrate  fetch RIPE Atlas measurements and fit the delay model
tools/           benchmarks and the scripts that build the embedded data
examples/        saved measurements to replay offline
docs/            the dossier (GitHub Pages)
```

```bash
cargo test --workspace
cargo clippy --all-targets -- -D warnings
```

Contributions are welcome. The most useful ones right now: more measurement back-ends (RIPE Atlas credits, your own fleet), IPv6, and a WebAssembly build of the solver. See [CONTRIBUTING.md](CONTRIBUTING.md) before you send one.

## Data and credits

- Probes: [Globalping](https://globalping.io) by jsDelivr.
- Landmarks and calibration data: [RIPE Atlas](https://atlas.ripe.net), RIPE NCC.
- Cities: [GeoNames](https://www.geonames.org), CC BY 4.0.
- Coastlines: [Natural Earth](https://www.naturalearthdata.com), public domain.
- Report basemap: [OpenFreeMap](https://openfreemap.org), © OpenMapTiles, data © OpenStreetMap contributors; rendered with [MapLibre GL JS](https://maplibre.org).

## License

© 2026 Juanma Quijada. speedoflie is **dual-licensed**:

* **Open source: [GNU AGPL-3.0-or-later](LICENSE), free of charge.** You may use, study, change and share it for any purpose, including commercial work. If you distribute it, or let people use a modified version over a network, you must offer them the complete source of your version under the same licence.
* **Commercial licence, on request.** If you want to build speedoflie into a proprietary product or a closed geolocation service without publishing your source, you can buy a commercial licence from the copyright holder, Juan Manuel Quijada. Contact him through [GitHub](https://github.com/juaquicar).

The AGPL is a deliberate choice: IP geolocation is mostly sold as an online API, and under a permissive licence anyone could turn this engine into a closed service without giving anything back. See [Why speedoflie is AGPL](CONTRIBUTING.md#why-speedoflie-is-agpl) and the [terms for contributions](CONTRIBUTING.md#licensing-of-contributions).
