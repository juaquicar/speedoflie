//! Physics-based IP geolocation.
//!
//! GeoIP databases record where an address is *registered* or where someone
//! *says* it is. This crate works out where it can physically be, from
//! nothing but round-trip times and the speed of light.
//!
//! The crate does no I/O: feed it [`Observation`]s from any source.

pub mod model;
pub mod physics;
pub mod prior;
pub mod solve;
pub mod sphere;

pub use model::DelayModel;
pub use physics::{
    analyse, speed_check, Consistency, Medium, Observation, SpeedCheck, Topology, VantageKind,
};
pub use prior::Prior;
pub use solve::{locate, Estimate, Polygon, Region, SolveError, SolveOptions};
pub use sphere::LatLon;
