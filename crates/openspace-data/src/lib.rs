//! OpenSpace game content definitions.
//!
//! All gameplay numbers live in RON files under `/content` (embedded into the
//! binary as defaults). Server admins can override them by pointing the server
//! at a directory containing replacement files with the same names.
//!
//! Per-level stats are generated from a level-1 `base` and integer percentage
//! `growth` curves, so modders tune a handful of numbers instead of tables.
//! All math is integer-only so client and server always agree.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Fixed-point units per tile used by the simulation.
pub const TILE: i32 = 1000;
/// Base grid width/height in tiles.
pub const BASE_SIZE: i32 = 40;
/// Simulation ticks per second for battles.
pub const TICKS_PER_SEC: u32 = 10;

// ---------------------------------------------------------------------------
// Resources
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ResourceKind {
    Ferrite,
    Helium3,
    Plasma,
}

impl ResourceKind {
    pub const ALL: [ResourceKind; 3] = [
        ResourceKind::Ferrite,
        ResourceKind::Helium3,
        ResourceKind::Plasma,
    ];
    pub fn name(self) -> &'static str {
        match self {
            ResourceKind::Ferrite => "Ferrite",
            ResourceKind::Helium3 => "Helium-3",
            ResourceKind::Plasma => "Plasma",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Resources {
    #[serde(default)]
    pub ferrite: u64,
    #[serde(default)]
    pub helium3: u64,
    #[serde(default)]
    pub plasma: u64,
}

impl Resources {
    pub const ZERO: Resources = Resources {
        ferrite: 0,
        helium3: 0,
        plasma: 0,
    };

    pub const fn new(ferrite: u64, helium3: u64, plasma: u64) -> Self {
        Self {
            ferrite,
            helium3,
            plasma,
        }
    }
    pub fn get(&self, k: ResourceKind) -> u64 {
        match k {
            ResourceKind::Ferrite => self.ferrite,
            ResourceKind::Helium3 => self.helium3,
            ResourceKind::Plasma => self.plasma,
        }
    }
    pub fn get_mut(&mut self, k: ResourceKind) -> &mut u64 {
        match k {
            ResourceKind::Ferrite => &mut self.ferrite,
            ResourceKind::Helium3 => &mut self.helium3,
            ResourceKind::Plasma => &mut self.plasma,
        }
    }
    pub fn add(&self, o: &Resources) -> Resources {
        Resources::new(
            self.ferrite.saturating_add(o.ferrite),
            self.helium3.saturating_add(o.helium3),
            self.plasma.saturating_add(o.plasma),
        )
    }
    pub fn saturating_sub(&self, o: &Resources) -> Resources {
        Resources::new(
            self.ferrite.saturating_sub(o.ferrite),
            self.helium3.saturating_sub(o.helium3),
            self.plasma.saturating_sub(o.plasma),
        )
    }
    pub fn checked_sub(&self, o: &Resources) -> Option<Resources> {
        Some(Resources::new(
            self.ferrite.checked_sub(o.ferrite)?,
            self.helium3.checked_sub(o.helium3)?,
            self.plasma.checked_sub(o.plasma)?,
        ))
    }
    /// True if every component of `self` is >= the matching one in `o`.
    pub fn covers(&self, o: &Resources) -> bool {
        self.ferrite >= o.ferrite && self.helium3 >= o.helium3 && self.plasma >= o.plasma
    }
    pub fn min(&self, o: &Resources) -> Resources {
        Resources::new(
            self.ferrite.min(o.ferrite),
            self.helium3.min(o.helium3),
            self.plasma.min(o.plasma),
        )
    }
    /// Multiply by `num/den` (integer, rounds down).
    pub fn scale(&self, num: u64, den: u64) -> Resources {
        let f = |v: u64| ((v as u128 * num as u128) / den.max(1) as u128) as u64;
        Resources::new(f(self.ferrite), f(self.helium3), f(self.plasma))
    }
    pub fn mul(&self, n: u64) -> Resources {
        Resources::new(
            self.ferrite.saturating_mul(n),
            self.helium3.saturating_mul(n),
            self.plasma.saturating_mul(n),
        )
    }
    pub fn total(&self) -> u64 {
        self.ferrite
            .saturating_add(self.helium3)
            .saturating_add(self.plasma)
    }
    pub fn is_zero(&self) -> bool {
        self.total() == 0
    }
}

// ---------------------------------------------------------------------------
// Combat primitives
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Domain {
    Ground,
    Air,
}

/// Which domains a weapon can hit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Hits {
    #[default]
    Ground,
    Air,
    Both,
}

impl Hits {
    pub fn can_hit(self, d: Domain) -> bool {
        matches!(
            (self, d),
            (Hits::Both, _) | (Hits::Ground, Domain::Ground) | (Hits::Air, Domain::Air)
        )
    }
}

/// What an attacking unit prefers to go after.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TargetPref {
    Any,
    Defenses,
    Resources,
    Core,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Weapon {
    /// Damage per shot.
    pub damage: u32,
    /// Ticks between shots.
    pub cooldown_ticks: u32,
    /// Range in milli-tiles (1000 = one tile).
    pub range: u32,
    /// Splash radius in milli-tiles, 0 for single target.
    #[serde(default)]
    pub splash: u32,
    #[serde(default = "default_hits")]
    pub hits: Hits,
    /// Damage multiplier against buildings, percent (100 = normal).
    #[serde(default = "default_pct")]
    pub vs_buildings_pct: u32,
}

fn default_hits() -> Hits {
    Hits::Ground
}
fn default_pct() -> u32 {
    100
}

// ---------------------------------------------------------------------------
// Buildings
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BuildingKind {
    /// Command Core: caps other building levels, holds a protected stash.
    Core,
    Extractor(ResourceKind),
    Storage(ResourceKind),
    /// Trains units of a domain and provides army housing.
    Factory(Domain),
    /// Research lab: upgrades unit levels.
    Lab,
    Defense,
    Wall,
    /// Reduces damage taken by nearby buildings.
    ShieldPylon,
    /// Holds alliance reinforcements that defend the base.
    Comms,
    /// Builder drone bay: each one adds a construction slot.
    DroneBay,
}

impl BuildingKind {
    pub fn is_defense(self) -> bool {
        matches!(self, BuildingKind::Defense | BuildingKind::ShieldPylon)
    }
    pub fn is_resource(self) -> bool {
        matches!(self, BuildingKind::Extractor(_) | BuildingKind::Storage(_))
    }
    /// Walls don't count towards destruction percentage.
    pub fn counts_for_destruction(self) -> bool {
        !matches!(self, BuildingKind::Wall)
    }
}

/// Stats of one building level (fully expanded).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildingStats {
    #[serde(default)]
    pub cost: Resources,
    #[serde(default)]
    pub build_secs: u64,
    pub hp: u32,
    /// XP awarded when this level completes.
    #[serde(default)]
    pub xp: u64,
    /// Extractors: units per hour.
    #[serde(default)]
    pub production_per_hour: u64,
    /// Storage: resource capacity. Core: capacity for every resource.
    /// Factory: army housing. Comms: reinforcement housing.
    #[serde(default)]
    pub capacity: u64,
    #[serde(default)]
    pub weapon: Option<Weapon>,
    /// Shield pylon: damage reduction percent for buildings in radius.
    #[serde(default)]
    pub shield_pct: u32,
    /// Shield pylon radius in milli-tiles.
    #[serde(default)]
    pub shield_radius: u32,
}

/// Integer percentage growth per level (100 = unchanged).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildingGrowth {
    #[serde(default = "g_cost")]
    pub cost_pct: u32,
    #[serde(default = "g_time")]
    pub time_pct: u32,
    #[serde(default = "g_hp")]
    pub hp_pct: u32,
    #[serde(default = "g_prod")]
    pub production_pct: u32,
    #[serde(default = "g_cap")]
    pub capacity_pct: u32,
    #[serde(default = "g_dmg")]
    pub damage_pct: u32,
    #[serde(default = "g_xp")]
    pub xp_pct: u32,
    /// Added to shield percent per level.
    #[serde(default)]
    pub shield_add: u32,
}
fn g_cost() -> u32 {
    165
}
fn g_time() -> u32 {
    170
}
fn g_hp() -> u32 {
    125
}
fn g_prod() -> u32 {
    135
}
fn g_cap() -> u32 {
    150
}
fn g_dmg() -> u32 {
    122
}
fn g_xp() -> u32 {
    150
}
impl Default for BuildingGrowth {
    fn default() -> Self {
        Self {
            cost_pct: g_cost(),
            time_pct: g_time(),
            hp_pct: g_hp(),
            production_pct: g_prod(),
            capacity_pct: g_cap(),
            damage_pct: g_dmg(),
            xp_pct: g_xp(),
            shield_add: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BuildingDef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub kind: BuildingKind,
    /// Square footprint in tiles.
    pub size: u8,
    pub max_level: u8,
    /// Core level required for each building level (index 0 = level 1).
    /// Missing entries reuse the last value.
    #[serde(default)]
    pub core_required: Vec<u8>,
    /// Max number of this building allowed per Core level (index 0 = core 1).
    /// Missing entries reuse the last value.
    pub max_count: Vec<u16>,
    pub base: BuildingStats,
    #[serde(default)]
    pub growth: BuildingGrowth,
    /// Expanded per-level stats (index 0 = level 1). Filled on load.
    #[serde(skip)]
    pub levels: Vec<BuildingStats>,
}

impl BuildingDef {
    pub fn stats(&self, level: u8) -> &BuildingStats {
        let i = (level.max(1) as usize - 1).min(self.levels.len() - 1);
        &self.levels[i]
    }
    pub fn core_required_for(&self, level: u8) -> u8 {
        pick(&self.core_required, level as usize, 1)
    }
    pub fn max_count_at_core(&self, core_level: u8) -> u16 {
        pick(&self.max_count, core_level as usize, 0)
    }

    fn expand(&mut self) {
        let g = self.growth;
        let mut s = self.base;
        let mut levels = Vec::with_capacity(self.max_level as usize);
        for lvl in 1..=self.max_level.max(1) {
            if lvl > 1 {
                s.cost = s.cost.scale(g.cost_pct as u64, 100);
                s.build_secs = s.build_secs * g.time_pct as u64 / 100;
                s.hp = (s.hp as u64 * g.hp_pct as u64 / 100) as u32;
                s.xp = s.xp * g.xp_pct as u64 / 100;
                s.production_per_hour = s.production_per_hour * g.production_pct as u64 / 100;
                s.capacity = s.capacity * g.capacity_pct as u64 / 100;
                if let Some(w) = s.weapon.as_mut() {
                    w.damage = (w.damage as u64 * g.damage_pct as u64 / 100) as u32;
                }
                s.shield_pct = (s.shield_pct + g.shield_add).min(90);
            }
            levels.push(s);
        }
        self.levels = levels;
    }
}

// ---------------------------------------------------------------------------
// Units
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UnitClass {
    Infantry,
    Vehicle,
    Armor,
    Mech,
    Aircraft,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitStats {
    pub hp: u32,
    /// Milli-tiles per tick.
    pub speed: u32,
    pub weapon: Weapon,
    pub train_cost: Resources,
    pub train_secs: u64,
    /// Cost to research this level (level 1 is unlocked by the factory).
    #[serde(default)]
    pub research_cost: Resources,
    #[serde(default)]
    pub research_secs: u64,
    /// Lab level needed to research this level.
    #[serde(default)]
    pub lab_required: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitGrowth {
    #[serde(default = "u_hp")]
    pub hp_pct: u32,
    #[serde(default = "u_dmg")]
    pub damage_pct: u32,
    #[serde(default = "u_cost")]
    pub train_cost_pct: u32,
    #[serde(default = "u_rcost")]
    pub research_cost_pct: u32,
    #[serde(default = "u_rtime")]
    pub research_time_pct: u32,
}
fn u_hp() -> u32 {
    115
}
fn u_dmg() -> u32 {
    115
}
fn u_cost() -> u32 {
    120
}
fn u_rcost() -> u32 {
    200
}
fn u_rtime() -> u32 {
    180
}
impl Default for UnitGrowth {
    fn default() -> Self {
        Self {
            hp_pct: u_hp(),
            damage_pct: u_dmg(),
            train_cost_pct: u_cost(),
            research_cost_pct: u_rcost(),
            research_time_pct: u_rtime(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UnitDef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub domain: Domain,
    pub class: UnitClass,
    /// Army housing used per unit.
    pub housing: u32,
    /// Factory level needed to train this unit at all.
    pub factory_required: u8,
    pub target_pref: TargetPref,
    pub max_level: u8,
    pub base: UnitStats,
    #[serde(default)]
    pub growth: UnitGrowth,
    #[serde(skip)]
    pub levels: Vec<UnitStats>,
}

impl UnitDef {
    pub fn stats(&self, level: u8) -> &UnitStats {
        let i = (level.max(1) as usize - 1).min(self.levels.len() - 1);
        &self.levels[i]
    }
    fn expand(&mut self) {
        let g = self.growth;
        let mut s = self.base;
        let mut levels = Vec::with_capacity(self.max_level as usize);
        for lvl in 1..=self.max_level.max(1) {
            if lvl > 1 {
                s.hp = (s.hp as u64 * g.hp_pct as u64 / 100) as u32;
                s.weapon.damage = (s.weapon.damage as u64 * g.damage_pct as u64 / 100) as u32;
                s.train_cost = s.train_cost.scale(g.train_cost_pct as u64, 100);
                if lvl > 2 {
                    s.research_cost = s.research_cost.scale(g.research_cost_pct as u64, 100);
                    s.research_secs = s.research_secs * g.research_time_pct as u64 / 100;
                }
                s.lab_required = s.lab_required.max(lvl - 1);
            }
            let mut out = s;
            if lvl == 1 {
                out.research_cost = Resources::ZERO;
                out.research_secs = 0;
                out.lab_required = 0;
            }
            levels.push(out);
        }
        self.levels = levels;
    }
}

// ---------------------------------------------------------------------------
// NPC outposts
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutpostTier {
    pub tier: u8,
    pub name: String,
    /// Player level this outpost is balanced for.
    pub recommended_level: u32,
    pub core_level: u8,
    /// (building id, level, count)
    pub buildings: Vec<(String, u8, u16)>,
    /// Ring of walls around the core cluster.
    #[serde(default)]
    pub wall_level: u8,
    pub loot: Resources,
    #[serde(default)]
    pub shards: u64,
    pub xp: u64,
    pub respawn_secs: u64,
}

// ---------------------------------------------------------------------------
// Balance
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Balance {
    pub starting_resources: Resources,
    pub starting_shards: u64,
    /// Percent of each storage's contents an attacker can steal.
    pub loot_pct: u32,
    /// Percent of the Core's own stash that is protected from loot.
    pub core_protected_pct: u32,
    /// Shield (seconds) granted to a defender after a raid, by stars 0..=3.
    pub shield_secs_by_stars: Vec<u64>,
    /// Seconds of protection for brand new players.
    pub newbie_shield_secs: u64,
    /// Battle duration in seconds.
    pub battle_secs: u32,
    /// Seconds of remaining timer that one Aether Shard skips.
    pub secs_per_shard: u64,
    pub daily_login_shards: u64,
    /// Cumulative XP needed to reach level n+2 (index 0 = level 2).
    pub xp_curve: Vec<u64>,
    /// Max level difference for PvP targets.
    pub pvp_level_band: u32,
    /// Shards awarded per achievement milestone (player level reached).
    pub level_up_shards: u64,
    /// Width of the deploy border (tiles) around the base edge where attackers
    /// may always drop units. Units may also drop anywhere this far from buildings.
    pub deploy_clearance: u32,
    /// Resource cost to relocate to another sector.
    pub relocate_cost: Resources,
    /// Sector grid: number of base slots per sector.
    pub sector_slots: u32,
    /// Cost to found an alliance.
    pub alliance_cost: Resources,
    pub alliance_max_members: u32,
    /// Base-repair: seconds until damaged buildings are restored after a raid.
    pub repair_secs: u64,
}

impl Balance {
    /// Player level for a given total XP (level 1 at 0 XP).
    pub fn level_for_xp(&self, xp: u64) -> u32 {
        1 + self.xp_curve.iter().take_while(|&&need| xp >= need).count() as u32
    }
    /// XP needed for the next level, or None at max.
    pub fn xp_for_next(&self, level: u32) -> Option<u64> {
        self.xp_curve.get(level.saturating_sub(1) as usize).copied()
    }
}

// ---------------------------------------------------------------------------
// Content
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    #[error("failed to parse {file}: {err}")]
    Parse { file: String, err: String },
    #[error("io error reading {file}: {err}")]
    Io { file: String, err: String },
    #[error("invalid content: {0}")]
    Invalid(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Content {
    pub buildings: Vec<BuildingDef>,
    pub units: Vec<UnitDef>,
    pub outposts: Vec<OutpostTier>,
    pub balance: Balance,
}

pub const BUILTIN_BUILDINGS: &str = include_str!("../../../content/buildings.ron");
pub const BUILTIN_UNITS: &str = include_str!("../../../content/units.ron");
pub const BUILTIN_OUTPOSTS: &str = include_str!("../../../content/outposts.ron");
pub const BUILTIN_BALANCE: &str = include_str!("../../../content/balance.ron");

fn parse<T: for<'de> Deserialize<'de>>(file: &str, src: &str) -> Result<T, ContentError> {
    ron::Options::default()
        .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
        .from_str(src)
        .map_err(|e| ContentError::Parse {
            file: file.to_string(),
            err: e.to_string(),
        })
}

impl Content {
    /// Built-in default content.
    pub fn builtin() -> Content {
        Self::from_sources(
            BUILTIN_BUILDINGS,
            BUILTIN_UNITS,
            BUILTIN_OUTPOSTS,
            BUILTIN_BALANCE,
        )
        .expect("built-in content must be valid")
    }

    pub fn from_sources(
        buildings: &str,
        units: &str,
        outposts: &str,
        balance: &str,
    ) -> Result<Content, ContentError> {
        let mut c = Content {
            buildings: parse("buildings.ron", buildings)?,
            units: parse("units.ron", units)?,
            outposts: parse("outposts.ron", outposts)?,
            balance: parse("balance.ron", balance)?,
        };
        c.finalize()?;
        Ok(c)
    }

    /// Load content from a directory; any file missing there falls back to the
    /// built-in version.
    pub fn load_dir(dir: &Path) -> Result<Content, ContentError> {
        let read = |name: &str, fallback: &'static str| -> Result<String, ContentError> {
            let p = dir.join(name);
            if p.exists() {
                std::fs::read_to_string(&p).map_err(|e| ContentError::Io {
                    file: p.display().to_string(),
                    err: e.to_string(),
                })
            } else {
                Ok(fallback.to_string())
            }
        };
        Self::from_sources(
            &read("buildings.ron", BUILTIN_BUILDINGS)?,
            &read("units.ron", BUILTIN_UNITS)?,
            &read("outposts.ron", BUILTIN_OUTPOSTS)?,
            &read("balance.ron", BUILTIN_BALANCE)?,
        )
    }

    /// Expand level curves and validate. Must be called after deserializing.
    pub fn finalize(&mut self) -> Result<(), ContentError> {
        let mut seen = std::collections::BTreeSet::new();
        for b in &mut self.buildings {
            if !seen.insert(b.id.clone()) {
                return Err(ContentError::Invalid(format!("duplicate id {}", b.id)));
            }
            if b.max_level == 0 || b.size == 0 || b.max_count.is_empty() {
                return Err(ContentError::Invalid(format!(
                    "building {} needs max_level, size, max_count",
                    b.id
                )));
            }
            b.expand();
        }
        for u in &mut self.units {
            if !seen.insert(u.id.clone()) {
                return Err(ContentError::Invalid(format!("duplicate id {}", u.id)));
            }
            if u.max_level == 0 || u.base.weapon.cooldown_ticks == 0 {
                return Err(ContentError::Invalid(format!(
                    "unit {} needs max_level and cooldown",
                    u.id
                )));
            }
            u.expand();
        }
        if self
            .buildings
            .iter()
            .filter(|b| b.kind == BuildingKind::Core)
            .count()
            != 1
        {
            return Err(ContentError::Invalid(
                "exactly one Core building required".into(),
            ));
        }
        for o in &self.outposts {
            for (id, _, _) in &o.buildings {
                if self.building(id).is_none() {
                    return Err(ContentError::Invalid(format!(
                        "outpost {} references unknown building {id}",
                        o.name
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn building(&self, id: &str) -> Option<&BuildingDef> {
        self.buildings.iter().find(|b| b.id == id)
    }
    pub fn unit(&self, id: &str) -> Option<&UnitDef> {
        self.units.iter().find(|u| u.id == id)
    }
    pub fn core(&self) -> &BuildingDef {
        self.buildings
            .iter()
            .find(|b| b.kind == BuildingKind::Core)
            .expect("validated")
    }
    pub fn core_max_level(&self) -> u8 {
        self.core().max_level
    }
    pub fn outpost_tier(&self, tier: u8) -> Option<&OutpostTier> {
        self.outposts.iter().find(|o| o.tier == tier)
    }
    /// Stable hash of the content so clients can detect mismatched servers.
    pub fn fingerprint(&self) -> u64 {
        let s = ron::to_string(&(&self.buildings, &self.units, &self.outposts, &self.balance))
            .unwrap_or_default();
        fnv1a(s.as_bytes())
    }
}

/// FNV-1a 64-bit hash (deterministic across platforms).
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn pick<T: Copy>(v: &[T], one_based: usize, default: T) -> T {
    if v.is_empty() {
        return default;
    }
    let i = one_based.max(1) - 1;
    v[i.min(v.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_loads() {
        let c = Content::builtin();
        assert!(c.buildings.len() >= 15);
        assert!(c.units.len() >= 6);
        for b in &c.buildings {
            assert_eq!(b.levels.len(), b.max_level as usize, "{}", b.id);
        }
        for u in &c.units {
            assert_eq!(u.levels.len(), u.max_level as usize);
            assert!(u.stats(1).research_cost.is_zero());
        }
    }

    #[test]
    fn levels_grow() {
        let c = Content::builtin();
        let rail = c.building("railgun").unwrap();
        assert!(rail.stats(2).hp > rail.stats(1).hp);
        assert!(rail.stats(2).weapon.unwrap().damage > rail.stats(1).weapon.unwrap().damage);
    }

    #[test]
    fn xp_levels() {
        let c = Content::builtin();
        assert_eq!(c.balance.level_for_xp(0), 1);
        assert_eq!(c.balance.level_for_xp(c.balance.xp_curve[0]), 2);
    }

    #[test]
    fn fingerprint_stable() {
        assert_eq!(
            Content::builtin().fingerprint(),
            Content::builtin().fingerprint()
        );
    }
}
