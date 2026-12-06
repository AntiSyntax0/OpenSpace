//! Deterministic simulation for OpenSpace.
//!
//! Everything here uses integer math and ordered containers so that the
//! client (which plays a battle in real time) and the server (which replays
//! the attacker's command log to decide the authoritative result) always reach
//! the same state on every platform.

pub mod battle;
pub mod econ;
pub mod layout;
pub mod math;

pub use battle::{Battle, BattleOutcome, BattleSetup, DeployCmd, SimEvent, Team, simulate};
pub use layout::{BaseLayout, PlacedBuilding, PlacementError};

use serde::{Deserialize, Serialize};

/// A stack of identical units.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArmyEntry {
    pub unit: String,
    pub level: u8,
    pub count: u32,
}
