//! One shard of the statically lifted game (see `crates/eonrs-game/gen/lift_all.rs`).
#![allow(clippy::all, unused_parens, unreachable_code, unused_labels)]

include!(concat!(env!("OUT_DIR"), "/lifted.rs"));
