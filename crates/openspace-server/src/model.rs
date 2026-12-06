//! In-memory player state and the pure game rules that operate on it
//! (lazy settlement, army bookkeeping, XP).

use openspace_data::{Content, Resources};
use openspace_proto::{QueueItem, QueueKind};
use openspace_sim::econ::{self, BaseStats};
use openspace_sim::{ArmyEntry, BaseLayout};
use std::collections::BTreeMap;

/// Everything about a player that game rules touch: the player row plus
/// the layout of their base.
#[derive(Clone, Debug)]
pub struct Pl {
    pub id: i64,
    pub name: String,
    pub is_npc: bool,
    pub level: u32,
    pub xp: u64,
    pub shards: u64,
    pub res: Resources,
    pub last_settled: i64,
    pub shield_until: i64,
    pub queue: Vec<QueueItem>,
    pub army: Vec<ArmyEntry>,
    pub unit_levels: BTreeMap<String, u8>,
    pub garrison: Vec<ArmyEntry>,
    pub alliance_id: i64,
    pub alliance_rank: i64,
    pub last_daily: i64,
    pub battles_unseen: u32,
    pub base_id: i64,
    pub sector: i64,
    pub slot: u32,
    pub layout: BaseLayout,
}

/// What a settlement pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settled {
    pub completed: usize,
    pub levels_gained: u32,
}

pub fn merge_army(army: &mut Vec<ArmyEntry>, add: &[ArmyEntry]) {
    for a in add {
        if a.count == 0 {
            continue;
        }
        if let Some(e) = army
            .iter_mut()
            .find(|e| e.unit == a.unit && e.level == a.level)
        {
            e.count += a.count;
        } else {
            army.push(a.clone());
        }
    }
    army.sort_by(|a, b| (&a.unit, a.level).cmp(&(&b.unit, b.level)));
}

/// Remove `b`'s units from `a` (saturating).
pub fn subtract_army(a: &[ArmyEntry], b: &[ArmyEntry]) -> Vec<ArmyEntry> {
    let mut out = a.to_vec();
    for x in b {
        if let Some(e) = out
            .iter_mut()
            .find(|e| e.unit == x.unit && e.level == x.level)
        {
            e.count = e.count.saturating_sub(x.count);
        }
    }
    out.retain(|e| e.count > 0);
    out
}

pub fn housing_used(content: &Content, army: &[ArmyEntry], domain: openspace_data::Domain) -> u32 {
    army.iter()
        .filter_map(|e| {
            content
                .unit(&e.unit)
                .filter(|u| u.domain == domain)
                .map(|u| u.housing * e.count)
        })
        .sum()
}

impl Pl {
    pub fn stats(&self, content: &Content) -> BaseStats {
        econ::base_stats(content, &self.layout)
    }

    pub fn unit_level(&self, unit: &str) -> u8 {
        self.unit_levels.get(unit).copied().unwrap_or(1)
    }

    pub fn next_due(&self) -> i64 {
        self.queue.iter().map(|q| q.finish_at).min().unwrap_or(0)
    }

    /// Award XP; grants `level_up_shards` for every level gained.
    pub fn add_xp(&mut self, content: &Content, xp: u64, level_up_shards: u64) -> u32 {
        self.xp += xp;
        let new = content.balance.level_for_xp(self.xp);
        let gained = new.saturating_sub(self.level);
        if gained > 0 {
            self.level = new;
            self.shards += gained as u64 * level_up_shards;
        }
        gained
    }

    /// Bring the player up to `now`: complete due queue items in finish order,
    /// accruing production up to each item's finish time first.
    pub fn settle(&mut self, content: &Content, now: i64, level_up_shards: u64) -> Settled {
        let mut report = Settled::default();
        if self.last_settled == 0 {
            self.last_settled = now;
        }
        loop {
            let due = self
                .queue
                .iter()
                .enumerate()
                .filter(|(_, q)| q.finish_at <= now)
                .min_by_key(|(_, q)| (q.finish_at, q.id))
                .map(|(i, _)| i);
            let Some(i) = due else { break };
            let item = self.queue.remove(i);
            let t = item.finish_at.max(self.last_settled);
            self.accrue_to(content, t);
            report.levels_gained += self.apply(content, &item, level_up_shards);
            report.completed += 1;
        }
        self.accrue_to(content, now);
        report
    }

    fn accrue_to(&mut self, content: &Content, t: i64) {
        if t > self.last_settled {
            let stats = econ::base_stats(content, &self.layout);
            self.res = econ::accrue(self.res, &stats, (t - self.last_settled) as u64);
            self.last_settled = t;
        }
    }

    fn apply(&mut self, content: &Content, item: &QueueItem, level_up_shards: u64) -> u32 {
        match &item.kind {
            QueueKind::Build { building, level } => {
                let mut xp = 0;
                if let Some(b) = self.layout.get_mut(*building) {
                    b.level = *level;
                    if let Some(d) = content.building(&b.def) {
                        xp = d.stats(*level).xp;
                    }
                }
                self.add_xp(content, xp, level_up_shards)
            }
            QueueKind::Train { unit, count } => {
                let level = self.unit_level(unit);
                merge_army(
                    &mut self.army,
                    &[ArmyEntry {
                        unit: unit.clone(),
                        level,
                        count: *count,
                    }],
                );
                0
            }
            QueueKind::Research { unit, level } => {
                self.unit_levels.insert(unit.clone(), *level);
                0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openspace_sim::layout::starter_layout;

    fn pl(content: &Content) -> Pl {
        Pl {
            id: 1,
            name: "t".into(),
            is_npc: false,
            level: 1,
            xp: 0,
            shards: 0,
            res: Resources::ZERO,
            last_settled: 1000,
            shield_until: 0,
            queue: vec![],
            army: vec![],
            unit_levels: BTreeMap::new(),
            garrison: vec![],
            alliance_id: 0,
            alliance_rank: 0,
            last_daily: 0,
            battles_unseen: 0,
            base_id: 1,
            sector: 1,
            slot: 0,
            layout: starter_layout(content),
        }
    }

    #[test]
    fn accrual_without_queue() {
        let c = Content::builtin();
        let mut p = pl(&c);
        let stats = p.stats(&c);
        p.settle(&c, 1000 + 3600, 5);
        assert_eq!(
            p.res.ferrite,
            stats
                .production_per_hour
                .ferrite
                .min(stats.capacity.ferrite)
        );
        assert_eq!(p.last_settled, 4600);
        // Settling twice at the same time changes nothing.
        let before = p.res;
        p.settle(&c, 4600, 5);
        assert_eq!(p.res, before);
    }

    #[test]
    fn build_completion_applies_and_accrues_in_order() {
        let c = Content::builtin();
        let mut p = pl(&c);
        let drill = p
            .layout
            .buildings
            .iter()
            .find(|b| b.def == "ferrite_drill")
            .unwrap()
            .id;
        let before = econ::base_stats(&c, &p.layout).production_per_hour.ferrite;
        p.queue.push(QueueItem {
            id: 1,
            kind: QueueKind::Build {
                building: drill,
                level: 2,
            },
            started_at: 1000,
            finish_at: 2800,
        });
        p.settle(&c, 1000 + 3600, 5);
        assert!(p.queue.is_empty());
        assert_eq!(p.layout.get(drill).unwrap().level, 2);
        let after = econ::base_stats(&c, &p.layout).production_per_hour.ferrite;
        assert!(after > before);
        // First 1800s at the old rate, remaining 1800s at the new one (capacity permitting).
        let expect = econ::produced(before, 1800) + econ::produced(after, 1800);
        let cap = econ::base_stats(&c, &p.layout).capacity.ferrite;
        assert_eq!(p.res.ferrite, expect.min(cap));
        assert!(p.xp > 0);
    }

    #[test]
    fn items_complete_in_finish_order_and_level_up_grants_shards() {
        let c = Content::builtin();
        let mut p = pl(&c);
        p.queue.push(QueueItem {
            id: 2,
            kind: QueueKind::Train {
                unit: "trooper".into(),
                count: 3,
            },
            started_at: 1000,
            finish_at: 1500,
        });
        p.queue.push(QueueItem {
            id: 1,
            kind: QueueKind::Research {
                unit: "trooper".into(),
                level: 2,
            },
            started_at: 1000,
            finish_at: 1200,
        });
        p.settle(&c, 2000, 5);
        // Research finished first, so the trained troopers are level 2.
        assert_eq!(
            p.army,
            vec![ArmyEntry {
                unit: "trooper".into(),
                level: 2,
                count: 3
            }]
        );
        let (level, shards) = (p.level, p.shards);
        let gained = p.add_xp(&c, c.balance.xp_curve[1], 5);
        assert_eq!(gained, 2);
        assert_eq!(p.level, level + 2);
        assert_eq!(p.shards, shards + 10);
    }

    #[test]
    fn army_helpers() {
        let mut a = vec![];
        let e = |n| ArmyEntry {
            unit: "trooper".into(),
            level: 1,
            count: n,
        };
        merge_army(&mut a, &[e(2), e(3)]);
        assert_eq!(a, vec![e(5)]);
        assert_eq!(subtract_army(&a, &[e(5)]), vec![]);
        assert_eq!(subtract_army(&a, &[e(2)]), vec![e(3)]);
    }
}
