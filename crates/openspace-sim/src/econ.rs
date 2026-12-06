//! Economy formulas shared by client (for display/prediction) and server.

use crate::layout::BaseLayout;
use openspace_data::{BuildingKind, Content, Domain, ResourceKind, Resources};

/// Scale a content duration by the server time scale (percent; 100 = 1x,
/// 1000 = ten times faster).
pub fn scaled_secs(base_secs: u64, time_scale_pct: u32) -> u64 {
    if base_secs == 0 {
        return 0;
    }
    (base_secs * 100 / time_scale_pct.max(1) as u64).max(1)
}

/// Amount produced at `per_hour` over `secs` seconds.
pub fn produced(per_hour: u64, secs: u64) -> u64 {
    ((per_hour as u128 * secs as u128) / 3600) as u64
}

/// Shards needed to skip `remaining_secs` of a timer.
pub fn shards_to_skip(remaining_secs: u64, secs_per_shard: u64) -> u64 {
    if remaining_secs == 0 {
        return 0;
    }
    remaining_secs.div_ceil(secs_per_shard.max(1))
}

/// Aggregate economic stats of a base layout (only completed levels count:
/// buildings with level 0 are under initial construction and contribute nothing).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BaseStats {
    pub core_level: u8,
    pub production_per_hour: Resources,
    pub capacity: Resources,
    pub ground_housing: u32,
    pub air_housing: u32,
    pub ground_factory_level: u8,
    pub air_factory_level: u8,
    pub lab_level: u8,
    pub comms_capacity: u32,
    pub builders: u32,
}

impl BaseStats {
    pub fn army_capacity(&self) -> u32 {
        self.ground_housing + self.air_housing
    }
    pub fn housing_for(&self, d: Domain) -> u32 {
        match d {
            Domain::Ground => self.ground_housing,
            Domain::Air => self.air_housing,
        }
    }
    pub fn factory_level(&self, d: Domain) -> u8 {
        match d {
            Domain::Ground => self.ground_factory_level,
            Domain::Air => self.air_factory_level,
        }
    }
}

pub fn base_stats(content: &Content, layout: &BaseLayout) -> BaseStats {
    let mut s = BaseStats::default();
    for b in &layout.buildings {
        if b.level == 0 {
            continue;
        }
        let Some(def) = content.building(&b.def) else {
            continue;
        };
        let st = def.stats(b.level);
        match def.kind {
            BuildingKind::Core => {
                s.core_level = s.core_level.max(b.level);
                for k in ResourceKind::ALL {
                    *s.capacity.get_mut(k) += st.capacity;
                }
            }
            BuildingKind::Extractor(k) => {
                *s.production_per_hour.get_mut(k) += st.production_per_hour
            }
            BuildingKind::Storage(k) => *s.capacity.get_mut(k) += st.capacity,
            BuildingKind::Factory(Domain::Ground) => {
                s.ground_housing += st.capacity as u32;
                s.ground_factory_level = s.ground_factory_level.max(b.level);
            }
            BuildingKind::Factory(Domain::Air) => {
                s.air_housing += st.capacity as u32;
                s.air_factory_level = s.air_factory_level.max(b.level);
            }
            BuildingKind::Lab => s.lab_level = s.lab_level.max(b.level),
            BuildingKind::Comms => s.comms_capacity += st.capacity as u32,
            BuildingKind::DroneBay => s.builders += 1,
            _ => {}
        }
    }
    s
}

/// Advance stored resources by `secs` seconds of production, capped at capacity.
/// Resources already above capacity (e.g. from loot) are not reduced.
pub fn accrue(stored: Resources, stats: &BaseStats, secs: u64) -> Resources {
    let mut out = stored;
    for k in ResourceKind::ALL {
        let cap = stats.capacity.get(k);
        let cur = stored.get(k);
        if cur >= cap {
            continue;
        }
        let add = produced(stats.production_per_hour.get(k), secs);
        *out.get_mut(k) = (cur + add).min(cap);
    }
    out
}

/// Resources an attacker can steal from a defender holding `stored`.
/// The Core shelters `core_protected_pct` of its own capacity.
pub fn lootable(content: &Content, stored: &Resources, stats: &BaseStats) -> Resources {
    let core = content.core();
    let core_cap = if stats.core_level > 0 {
        core.stats(stats.core_level).capacity
    } else {
        0
    };
    let protected = core_cap * content.balance.core_protected_pct as u64 / 100;
    let mut out = Resources::ZERO;
    for k in ResourceKind::ALL {
        let v = stored.get(k).saturating_sub(protected);
        *out.get_mut(k) = v * content.balance.loot_pct as u64 / 100;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::starter_layout;

    #[test]
    fn scaling() {
        assert_eq!(scaled_secs(100, 100), 100);
        assert_eq!(scaled_secs(100, 1000), 10);
        assert_eq!(scaled_secs(5, 1000), 1);
        assert_eq!(scaled_secs(0, 1000), 0);
        assert_eq!(shards_to_skip(61, 60), 2);
    }

    #[test]
    fn starter_economy() {
        let c = Content::builtin();
        let l = starter_layout(&c);
        let s = base_stats(&c, &l);
        assert_eq!(s.core_level, 1);
        assert!(s.production_per_hour.ferrite > 0);
        assert!(s.builders >= 1);
        let r = accrue(Resources::ZERO, &s, 3600);
        assert_eq!(
            r.ferrite,
            s.production_per_hour.ferrite.min(s.capacity.ferrite)
        );
        let big = accrue(Resources::ZERO, &s, 10_000_000);
        assert_eq!(big.ferrite, s.capacity.ferrite);
    }
}
