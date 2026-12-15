//! The integration tests' kit: maps drawn as text ([`map`]) built by the
//! toolchain ([`fixture`]), the viewer run without a window ([`sim`]), and
//! real data ([`real`]).

pub mod fixture;
pub mod keys;
pub mod map;
pub mod pbf;
pub mod real;
pub mod sim;

pub use fixture::Fixture;
pub use map::{Map, degrees, e7, heading, meters, tags};
pub use sim::{Moment, Options, Sim, Worst, worst};
