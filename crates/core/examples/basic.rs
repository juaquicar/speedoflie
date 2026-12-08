//! The library in twenty lines: `cargo run -p speedoflie-core --example basic`

use speedoflie_core::{
    analyse, locate, speed_check, DelayModel, LatLon, Medium, Observation, SolveOptions,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Round-trip times to an unknown target, from three known places.
    let obs = vec![
        Observation::new("fra", LatLon::new(50.11, 8.68), 3.2),
        Observation::new("ams", LatLon::new(52.37, 4.89), 9.8),
        Observation::new("mad", LatLon::new(40.42, -3.70), 31.0),
    ];
    let check = analyse(&obs, Medium::Fiber); // one machine, or several?
    let est = locate(
        &obs,
        &check.inliers,
        DelayModel::embedded(),
        &SolveOptions::default(),
    )
    .map_err(|e| format!("{e:?}"))?;

    println!(
        "best estimate {:.2}, {:.2}; 90% within {:.0} km",
        est.best.lat, est.best.lon, est.credible[1].radius_km
    );
    assert!(!est.in_feasible(LatLon::new(35.68, 139.65))); // Tokyo is ruled out

    let lisbon = speed_check(&obs, &est.used, LatLon::new(38.72, -9.14), Medium::Fiber)
        .ok_or("no measurements")?;
    println!(
        "a server in Lisbon would need {:.1}x the speed of light",
        lisbon.fraction_of_c
    );
    Ok(())
}
