//! Routing: the road network as a vehicle drives it, and the shortest
//! paths through it.
//!
//! Turns are exact: a search's nodes are road edges driven one way, and
//! its moves the turns from one onto the next, each with its cost, so turn
//! costs and restrictions hold everywhere. Turns aren't stored but follow
//! from each junction's roads, less a few exceptions.
//!
//! Queries run over a multi-level overlay (Customizable Route Planning;
//! Delling, Goldberg, Pajor and Werneck): the junctions are partitioned into
//! nested cells, and for each cell and metric a matrix gives the cost from
//! each road entering it to each leaving. A search crosses cells far from
//! its ends a matrix at a time; applying a metric is computing the matrices,
//! cell by cell, bottom level up.

pub mod energy;
pub mod file;
pub mod guidance;
pub mod metric;
pub mod overlay;
pub mod partition;
pub mod plan;
pub mod query;
pub mod reach;
pub mod speech;
