//! Server configuration (`server.toml`).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcConfig {
    /// Spawn NPC outposts (and, later, NPC commanders).
    pub enabled: bool,
    /// Target number of bases (players + NPC commanders) per sector.
    pub target_density: u32,
    /// How aggressive NPC commanders are (0-100).
    pub commander_aggression_pct: u32,
    /// PvE outposts kept alive in every sector.
    pub outposts_per_sector: u32,
    /// How many times per day one human may be raided by NPC commanders.
    pub max_raids_per_human_per_day: u32,
    /// Seconds between NPC director runs.
    pub director_interval_secs: u64,
    /// Commanders that "play" per director run (round-robin).
    pub batch_size: u32,
    /// Most actions one commander takes per visit.
    pub actions_per_tick: u32,
    /// New commanders spawned per sector per director run.
    pub spawn_per_sector_tick: u32,
    /// Slots kept free in every sector for humans to relocate into.
    pub free_slots_reserved: u32,
    /// NPC alliances created on the server.
    pub alliances: u32,
    /// Minimum seconds between NPC chat lines, server-wide.
    pub chat_interval_secs: u64,
}

impl Default for NpcConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            target_density: 24,
            commander_aggression_pct: 50,
            outposts_per_sector: 12,
            max_raids_per_human_per_day: 2,
            director_interval_secs: 60,
            batch_size: 30,
            actions_per_tick: 3,
            spawn_per_sector_tick: 8,
            free_slots_reserved: 4,
            alliances: 3,
            chat_interval_secs: 240,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EventsConfig {
    /// Run recurring world events (the Rift Incursion).
    pub enabled: bool,
    /// Hours between the start of two events.
    pub interval_hours: u64,
    /// Hours an event lasts.
    pub duration_hours: u64,
    /// Aether Shards for destroying the Rift Bastion (3 stars).
    pub shards: u64,
    /// Aether Shards for each alliance mate of the winner.
    pub alliance_shards: u64,
}

impl Default for EventsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_hours: 24,
            duration_hours: 6,
            shards: 25,
            alliance_shards: 5,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ShardsConfig {
    /// Aether Shards for the daily login bonus.
    pub daily_login: u64,
    /// Aether Shards granted per player level gained.
    pub level_up: u64,
    /// Multiplier applied to the shards of a 3-star outpost win.
    pub outpost_multiplier: u64,
}

impl Default for ShardsConfig {
    fn default() -> Self {
        Self {
            daily_login: 10,
            level_up: 5,
            outpost_multiplier: 1,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub name: String,
    pub motd: String,
    pub bind: String,
    pub database_url: String,
    /// Optional folder with content `.ron` overrides.
    pub content_dir: Option<PathBuf>,
    /// 100 = original pace; 1000 = ten times faster.
    pub time_scale_pct: u32,
    pub open_registration: bool,
    /// 0 = unlimited.
    pub max_connections_per_ip: u32,
    pub initial_sectors: u32,
    pub npc: NpcConfig,
    pub shards: ShardsConfig,
    pub events: EventsConfig,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            name: "OpenSpace Server".into(),
            motd: "Welcome, Commander.".into(),
            bind: "0.0.0.0:7878".into(),
            database_url: "sqlite://openspace.db?mode=rwc".into(),
            content_dir: None,
            time_scale_pct: 100,
            open_registration: true,
            max_connections_per_ip: 16,
            initial_sectors: 4,
            npc: NpcConfig::default(),
            shards: ShardsConfig::default(),
            events: EventsConfig::default(),
        }
    }
}

impl ServerConfig {
    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
        toml::from_str(&text).map_err(|e| anyhow::anyhow!("parsing {}: {e}", path.display()))
    }
}

/// The commented default configuration written by `init-config`.
pub const DEFAULT_CONFIG_TOML: &str = r#"# OpenSpace server configuration. Every field is optional.

# Name and message of the day shown to players.
name = "OpenSpace Server"
motd = "Welcome, Commander."

# Address to listen on (WebSocket at /ws).
bind = "0.0.0.0:7878"

# Database: sqlite://file.db?mode=rwc, or postgres://user:pass@host/db
# (postgres needs a build with `--features postgres`).
database_url = "sqlite://openspace.db?mode=rwc"

# Optional folder with buildings.ron / units.ron / outposts.ron / balance.ron overrides.
# content_dir = "content"

# 100 = original slow pace, 1000 = ten times faster (build/train/research/respawn timers).
time_scale_pct = 100

# Allow new players to register.
open_registration = true

# Maximum simultaneous connections per IP address (0 = unlimited).
max_connections_per_ip = 16

# Sectors created on first start (more are added when all are full).
initial_sectors = 4

[npc]
# NPC outposts (PvE) and commanders.
enabled = true
# Target number of bases per sector.
target_density = 24
# Commander aggression, 0-100.
commander_aggression_pct = 50
# PvE outposts kept in every sector.
outposts_per_sector = 12
# NPC commanders raid humans at most this many times per human per day
# (humans under the newbie shield or any shield are never raided).
max_raids_per_human_per_day = 2
# Seconds between NPC director runs (spawn/retire commanders, let them play).
director_interval_secs = 60
# Commanders that act per director run (round-robin, keeps database load bounded).
batch_size = 30
# Most actions one commander takes per visit.
actions_per_tick = 3
# New commanders per sector per director run while a sector is below its target.
spawn_per_sector_tick = 8
# Slots kept free in each sector so humans can relocate into it.
free_slots_reserved = 4
# Number of NPC alliances commanders join.
alliances = 3
# Minimum seconds between two NPC chat lines, server-wide.
chat_interval_secs = 240

[events]
# Recurring "Rift Incursion": a high-tier Rift Bastion outpost appears in a random sector.
enabled = true
# Hours between event starts.
interval_hours = 24
# Hours the Rift Bastion stays.
duration_hours = 6
# Aether Shards for destroying it (3 stars).
shards = 25
# Aether Shards for each alliance mate of the winner.
alliance_shards = 5

[shards]
# Aether Shard economy.
daily_login = 10
level_up = 5
# Multiplier on outpost 3-star shard rewards.
outpost_multiplier = 1
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_toml_parses_to_default() {
        let c: ServerConfig = toml::from_str(DEFAULT_CONFIG_TOML).unwrap();
        let d = ServerConfig::default();
        assert_eq!(toml::to_string(&c).unwrap(), toml::to_string(&d).unwrap());
        let partial: ServerConfig =
            toml::from_str("time_scale_pct = 1000\n[npc]\nenabled = false").unwrap();
        assert_eq!(partial.time_scale_pct, 1000);
        assert!(!partial.npc.enabled);
        assert_eq!(partial.npc.outposts_per_sector, 12);
        assert_eq!(partial.npc.max_raids_per_human_per_day, 2);
        assert_eq!(partial.events.interval_hours, 24);
    }
}
