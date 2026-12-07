#![allow(clippy::too_many_arguments, clippy::type_complexity)]

extern crate self as talos3d_core;

pub mod authored_entity;
mod authored_material;
pub mod build_policy;
pub mod canonical_json;
pub mod capability_registry;
pub mod curation;
pub mod importers;
pub mod plugins;
pub mod relational;
pub mod secrets;
pub mod semantics;
pub mod storage;

/// Portable wall and monotonic clocks (native std, browser Performance/Date).
pub use web_time as time;
