//! Search: addresses, streets, places and localities, found by what
//! people type, and ranked by where they are, where they're going, or
//! where they're looking.
//!
//! The index is sharded by the routing file's own partition, so a search
//! near the car or along its route reads only the shards its roads reach,
//! and every result carries the road position to drive to.

pub mod category;
pub mod codec;
pub mod file;
pub mod query;
pub mod text;
