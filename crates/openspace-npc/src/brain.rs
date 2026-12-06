//! NPC commander brains: pure decision logic with no database or clock.
//!
//! [`decide`] looks at a commander's state (layout, resources, army, queues,
//! ...) and returns the next [`NpcAction`]s. The server executes them through
//! the same rule functions human players use, so NPCs cannot cheat. The brain
//! itself keeps a working copy of the state while it plans so that several
//! actions in one call do not double-spend resources or builders.

use crate::Rng;
use openspace_data::{
    BASE_SIZE, BuildingDef, BuildingKind, Content, Domain, ResourceKind, Resources,
};
use openspace_sim::econ::{self, BaseStats};
use openspace_sim::layout::starter_layout;
use openspace_sim::{ArmyEntry, BaseLayout, PlacedBuilding};
use std::collections::BTreeMap;

/// How a commander plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Personality {
    /// Economy and expansion first.
    Builder,
    /// Big armies and frequent raids.
    Raider,
    /// Defenses and walls first, rarely raids.
    Turtle,
}

impl Personality {
    /// Deterministic personality for a commander id.
    pub fn for_id(id: i64) -> Personality {
        match Rng::new(id as u64 ^ 0x5045_5253).below(3) {
            0 => Personality::Builder,
            1 => Personality::Raider,
            _ => Personality::Turtle,
        }
    }

    fn raid_factor_permille(self) -> u64 {
        match self {
            Personality::Builder => 100,
            Personality::Raider => 200,
            Personality::Turtle => 30,
        }
    }

    /// Core upgrade readiness threshold in percent.
    fn core_ready_pct(self) -> u64 {
        match self {
            Personality::Builder => 60,
            Personality::Raider => 70,
            Personality::Turtle => 80,
        }
    }

    /// Share of resources (percent) that may go into training per decision.
    fn train_budget_pct(self) -> u64 {
        match self {
            Personality::Builder => 60,
            Personality::Raider => 100,
            Personality::Turtle => 50,
        }
    }
}

/// One thing a commander wants to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NpcAction {
    Place {
        def: String,
        x: i16,
        y: i16,
    },
    Upgrade {
        building: u32,
    },
    Train {
        unit: String,
        count: u32,
    },
    Research {
        unit: String,
    },
    /// Raid the base with this id (chosen from [`NpcView::raid_targets`]).
    Raid {
        target: i64,
    },
}

/// A summary of what is already queued.
#[derive(Clone, Debug, Default)]
pub struct QueueInfo {
    /// Buildings with a construction/upgrade in progress.
    pub busy_buildings: Vec<u32>,
    /// Number of build items in the queue.
    pub builds: u32,
    pub researching: bool,
    /// Housing reserved by queued training, `[ground, air]`.
    pub training_housing: [u32; 2],
    /// Queued training items, `[ground, air]`.
    pub training_items: [u32; 2],
}

/// A raid target offered by the server (already filtered for shields, locks
/// and per-human limits).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RaidTarget {
    pub base: i64,
    pub level: u32,
    pub outpost: bool,
}

/// Everything the brain needs to know.
pub struct NpcView<'a> {
    pub layout: &'a BaseLayout,
    pub res: Resources,
    pub level: u32,
    pub army: &'a [ArmyEntry],
    pub unit_levels: &'a BTreeMap<String, u8>,
    pub queue: QueueInfo,
    pub now: i64,
    pub seed: u64,
    /// The commander stops building once its level reaches this.
    pub level_cap: u32,
    /// Offered raid targets (empty = no raid this time).
    pub raid_targets: &'a [RaidTarget],
}

fn dom_i(d: Domain) -> usize {
    match d {
        Domain::Ground => 0,
        Domain::Air => 1,
    }
}

/// Roll whether a commander wants to raid on this visit. `aggression_pct`
/// is the server setting (0-100).
pub fn wants_raid(p: Personality, aggression_pct: u32, seed: u64) -> bool {
    let permille = aggression_pct.min(100) as u64 * p.raid_factor_permille() / 100;
    Rng::new(seed ^ 0x5241_4944).below(1000) < permille
}

/// Highest level of building `def` that a Core of level `core` allows.
fn target_level(def: &BuildingDef, core: u8) -> u8 {
    (1..=def.max_level)
        .filter(|l| def.core_required_for(*l) <= core)
        .max()
        .unwrap_or(0)
}

/// If the Core cannot be upgraded only because there is no plasma and no way
/// to make any yet (the first Core upgrade needs plasma, plasma reactors need
/// Core 2), returns the plasma shortfall. Servers use it to hand commanders a
/// one-off salvage grant so they do not stall at Core 1.
pub fn needs_plasma_bootstrap(content: &Content, layout: &BaseLayout, res: &Resources) -> u64 {
    let stats = econ::base_stats(content, layout);
    if stats.core_level != 1 || stats.production_per_hour.plasma > 0 {
        return 0;
    }
    let core = content.core();
    if core.max_level < 2 {
        return 0;
    }
    let cost = core.stats(2).cost;
    cost.plasma.saturating_sub(res.plasma)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    EcoPlace,
    Storage,
    FactoryPlace,
    CoreUp,
    Bays,
    EcoUp,
    Lab,
    DefPlace,
    UtilPlace,
    Upgrades,
    Walls,
}

impl Phase {
    fn strict(self) -> bool {
        matches!(
            self,
            Phase::EcoPlace
                | Phase::Storage
                | Phase::FactoryPlace
                | Phase::CoreUp
                | Phase::Bays
                | Phase::DefPlace
        )
    }
}

fn phase_order(p: Personality) -> &'static [Phase] {
    use Phase::*;
    match p {
        Personality::Builder => &[
            EcoPlace,
            Storage,
            FactoryPlace,
            CoreUp,
            Bays,
            EcoUp,
            Lab,
            DefPlace,
            Upgrades,
            UtilPlace,
            Walls,
        ],
        Personality::Raider => &[
            EcoPlace,
            Storage,
            FactoryPlace,
            CoreUp,
            Bays,
            EcoUp,
            Lab,
            Upgrades,
            DefPlace,
            UtilPlace,
            Walls,
        ],
        Personality::Turtle => &[
            EcoPlace,
            Storage,
            DefPlace,
            FactoryPlace,
            CoreUp,
            EcoUp,
            Bays,
            Lab,
            Upgrades,
            Walls,
            UtilPlace,
        ],
    }
}

enum Cand {
    Place {
        def: String,
        x: i16,
        y: i16,
        cost: Resources,
        instant: bool,
    },
    Upgrade {
        id: u32,
        cost: Resources,
        instant: bool,
    },
}

impl Cand {
    fn cost(&self) -> Resources {
        match self {
            Cand::Place { cost, .. } | Cand::Upgrade { cost, .. } => *cost,
        }
    }
}

struct Work<'a> {
    c: &'a Content,
    p: Personality,
    layout: BaseLayout,
    res: Resources,
    busy: Vec<u32>,
    builds: u32,
    train_h: [u32; 2],
    train_items: [u32; 2],
    researching: bool,
    saving: bool,
    actions: Vec<NpcAction>,
    rng: Rng,
}

fn core_centre2(c: &Content, layout: &BaseLayout) -> (i32, i32) {
    let core = c.core();
    layout
        .buildings
        .iter()
        .find(|b| b.def == core.id)
        .map(|b| {
            (
                b.x as i32 * 2 + core.size as i32,
                b.y as i32 * 2 + core.size as i32,
            )
        })
        .unwrap_or((BASE_SIZE, BASE_SIZE))
}

fn tile_clear(c: &Content, layout: &BaseLayout, x: i32, y: i32, s: i32, margin: i32) -> bool {
    for b in &layout.buildings {
        let Some(d) = c.building(&b.def) else {
            continue;
        };
        if d.kind == BuildingKind::Wall {
            continue;
        }
        let bs = d.size as i32;
        let (bx, by) = (b.x as i32, b.y as i32);
        if x - margin < bx + bs
            && bx < x + s + margin
            && y - margin < by + bs
            && by < y + s + margin
        {
            return false;
        }
    }
    true
}

/// A compact, valid spot for a new building of `def`: close to the Core,
/// with a one-tile gap to its neighbours when possible (a lane for units and
/// clear edges for attackers' deployment).
fn find_spot(
    c: &Content,
    layout: &BaseLayout,
    def: &BuildingDef,
    rng: &mut Rng,
) -> Option<(i16, i16)> {
    let s = def.size as i32;
    let lo = c.balance.deploy_clearance as i32 + 2;
    let hi = BASE_SIZE - lo;
    let (ccx, ccy) = core_centre2(c, layout);
    for margin in [1, 0] {
        let mut cands: Vec<(i64, i32, i32)> = Vec::new();
        for y in lo..=(hi - s) {
            for x in lo..=(hi - s) {
                if layout
                    .check_spot(c, &def.id, x as i16, y as i16, None)
                    .is_err()
                {
                    continue;
                }
                if margin > 0 && !tile_clear(c, layout, x, y, s, margin) {
                    continue;
                }
                let dx = (x * 2 + s - ccx) as i64;
                let dy = (y * 2 + s - ccy) as i64;
                cands.push((dx * dx + dy * dy, x, y));
            }
        }
        if !cands.is_empty() {
            cands.sort_unstable();
            let pick = cands[rng.below(cands.len().min(3) as u64) as usize];
            return Some((pick.1 as i16, pick.2 as i16));
        }
    }
    None
}

/// Next free tile on a wall ring around the non-wall buildings. `ring` 0 is
/// right outside them, ring 1 two tiles further out. A few tiles stay open
/// as gaps (picked by position, so they stay stable as the base grows).
fn wall_spot(
    c: &Content,
    layout: &BaseLayout,
    wall: &BuildingDef,
    ring: i32,
) -> Option<(i16, i16)> {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for b in &layout.buildings {
        let Some(d) = c.building(&b.def) else {
            continue;
        };
        if d.kind == BuildingKind::Wall {
            continue;
        }
        let s = d.size as i32;
        x0 = x0.min(b.x as i32);
        y0 = y0.min(b.y as i32);
        x1 = x1.max(b.x as i32 + s);
        y1 = y1.max(b.y as i32 + s);
    }
    if x0 == i32::MAX {
        return None;
    }
    let off = 1 + ring * 2;
    let (rx0, ry0, rx1, ry1) = (x0 - off, y0 - off, x1 + off - 1, y1 + off - 1);
    let lo = c.balance.deploy_clearance as i32 + 1;
    let hi = BASE_SIZE - lo;
    let mut tiles = Vec::new();
    for x in rx0..=rx1 {
        tiles.push((x, ry0));
        tiles.push((x, ry1));
    }
    for y in (ry0 + 1)..ry1 {
        tiles.push((rx0, y));
        tiles.push((rx1, y));
    }
    for (x, y) in tiles {
        if x < lo || y < lo || x >= hi || y >= hi {
            continue;
        }
        if Rng::new(((x as u64) << 16) ^ y as u64 ^ 0x57A1).below(12) == 0 {
            continue;
        }
        if layout
            .check_spot(c, &wall.id, x as i16, y as i16, None)
            .is_ok()
        {
            return Some((x as i16, y as i16));
        }
    }
    None
}

impl<'a> Work<'a> {
    fn stats(&self) -> BaseStats {
        econ::base_stats(self.c, &self.layout)
    }

    fn core(&self) -> u8 {
        self.stats().core_level.max(1)
    }

    fn unreachable(&self, stats: &BaseStats, cost: &Resources) -> bool {
        ResourceKind::ALL.iter().any(|k| {
            cost.get(*k) > stats.capacity.get(*k)
                || (cost.get(*k) > self.res.get(*k) && stats.production_per_hour.get(*k) == 0)
        })
    }

    fn place_cand(&mut self, def: &BuildingDef) -> Option<Cand> {
        let core = self.core();
        let spot = if def.kind == BuildingKind::Wall {
            let n = self.layout.count_of(&def.id);
            let ring = if n >= 28 { 1 } else { 0 };
            wall_spot(self.c, &self.layout, def, 0).or_else(|| {
                if ring == 1 || core >= 4 {
                    wall_spot(self.c, &self.layout, def, 1)
                } else {
                    None
                }
            })
        } else {
            find_spot(self.c, &self.layout, def, &mut self.rng)
        };
        let (x, y) = spot?;
        self.layout.check_new(self.c, &def.id, x, y).ok()?;
        let s = def.stats(1);
        Some(Cand::Place {
            def: def.id.clone(),
            x,
            y,
            cost: s.cost,
            instant: s.build_secs == 0,
        })
    }

    fn upgrade_cand(&self, id: u32) -> Option<Cand> {
        if self.busy.contains(&id) {
            return None;
        }
        let target = self.layout.check_upgrade(self.c, id).ok()?;
        let b = self.layout.get(id)?;
        if b.level == 0 {
            return None;
        }
        let s = self.c.building(&b.def)?.stats(target);
        Some(Cand::Upgrade {
            id,
            cost: s.cost,
            instant: s.build_secs == 0,
        })
    }

    fn defs_of(&self, f: impl Fn(&BuildingDef) -> bool) -> Vec<&'a BuildingDef> {
        self.c.buildings.iter().filter(|d| f(d)).collect()
    }

    /// Percentage of the possible building levels (at the current Core) that are built.
    fn readiness_pct(&self, core: u8) -> u64 {
        let (mut have, mut want) = (0u64, 0u64);
        for b in &self.layout.buildings {
            let Some(d) = self.c.building(&b.def) else {
                continue;
            };
            if matches!(d.kind, BuildingKind::Core | BuildingKind::Wall) {
                continue;
            }
            let t = target_level(d, core) as u64;
            want += t;
            have += (b.level as u64).min(t);
        }
        (have * 100).checked_div(want).unwrap_or(100)
    }

    fn cands(&mut self, ph: Phase) -> Vec<Cand> {
        let c = self.c;
        let core = self.core();
        let stats = self.stats();
        let mut out = Vec::new();
        match ph {
            Phase::EcoPlace => {
                let mut defs = self.defs_of(|d| matches!(d.kind, BuildingKind::Extractor(_)));
                defs.sort_by_key(|d| (self.layout.count_of(&d.id), d.id.clone()));
                for d in defs {
                    if d.kind == BuildingKind::Extractor(ResourceKind::Plasma)
                        && (self.layout.count_of("ferrite_drill") < 2
                            || self.layout.count_of("helium_siphon") < 2)
                    {
                        continue;
                    }
                    if self.layout.count_of(&d.id) < d.max_count_at_core(core)
                        && d.core_required_for(1) <= core
                        && let Some(cand) = self.place_cand(d)
                    {
                        out.push(cand);
                    }
                }
            }
            Phase::Storage => {
                let mut kinds: Vec<(u64, ResourceKind)> = ResourceKind::ALL
                    .iter()
                    .filter_map(|k| {
                        let cap = stats.capacity.get(*k);
                        (cap > 0).then(|| (self.res.get(*k) * 100 / cap, *k))
                    })
                    .filter(|(r, _)| *r >= 75)
                    .collect();
                kinds.sort_by(|a, b| b.cmp(a));
                for (_, k) in kinds {
                    let mut ups: Vec<&PlacedBuilding> = self
                        .layout
                        .buildings
                        .iter()
                        .filter(|b| {
                            c.building(&b.def)
                                .is_some_and(|d| d.kind == BuildingKind::Storage(k))
                        })
                        .collect();
                    ups.sort_by_key(|b| (b.level, b.id));
                    let ids: Vec<u32> = ups.iter().map(|b| b.id).collect();
                    for id in ids {
                        if let Some(cand) = self.upgrade_cand(id) {
                            out.push(cand);
                        }
                    }
                    for d in self.defs_of(|d| d.kind == BuildingKind::Storage(k)) {
                        if self.layout.count_of(&d.id) < d.max_count_at_core(core)
                            && d.core_required_for(1) <= core
                            && let Some(cand) = self.place_cand(d)
                        {
                            out.push(cand);
                        }
                    }
                }
            }
            Phase::FactoryPlace => {
                for d in self.defs_of(|d| matches!(d.kind, BuildingKind::Factory(_))) {
                    let n = self.layout.count_of(&d.id);
                    let want = match (d.kind, self.p) {
                        (BuildingKind::Factory(Domain::Ground), _) if n == 0 => 1,
                        (BuildingKind::Factory(Domain::Air), Personality::Raider) => 1,
                        (_, Personality::Raider) => u16::MAX,
                        _ if core >= 4 => 2,
                        _ => 0,
                    };
                    if n < want
                        && n < d.max_count_at_core(core)
                        && d.core_required_for(1) <= core
                        && let Some(cand) = self.place_cand(d)
                    {
                        out.push(cand);
                    }
                }
            }
            Phase::CoreUp => {
                let cd = c.core();
                if core < cd.max_level
                    && self.readiness_pct(core) >= self.p.core_ready_pct()
                    && let Some(b) = self.layout.buildings.iter().find(|b| b.def == cd.id)
                    && !self.busy.contains(&b.id)
                    && let Some(cand) = self.upgrade_cand(b.id)
                {
                    out.push(cand);
                }
            }
            Phase::Bays => {
                if let Some(d) = c
                    .buildings
                    .iter()
                    .find(|d| d.kind == BuildingKind::DroneBay)
                {
                    let n = self.layout.count_of(&d.id);
                    let want = match self.p {
                        Personality::Builder => u16::MAX,
                        _ => 1 + core as u16 / 3,
                    };
                    if n < want
                        && n < d.max_count_at_core(core)
                        && self.layout.buildings.len() >= 8
                        && let Some(cand) = self.place_cand(d)
                    {
                        out.push(cand);
                    }
                }
            }
            Phase::EcoUp | Phase::Upgrades => {
                let cat = |d: &BuildingDef| -> u8 {
                    if ph == Phase::EcoUp {
                        return match d.kind {
                            BuildingKind::Extractor(_) => 0,
                            _ => u8::MAX,
                        };
                    }
                    match (self.p, d.kind) {
                        (_, BuildingKind::Core | BuildingKind::Wall) => u8::MAX,
                        (Personality::Raider, BuildingKind::Factory(_)) => 0,
                        (Personality::Raider, BuildingKind::Extractor(_)) => 1,
                        (Personality::Raider, BuildingKind::Lab) => 2,
                        (Personality::Raider, BuildingKind::Storage(_)) => 3,
                        (
                            Personality::Turtle,
                            BuildingKind::Defense | BuildingKind::ShieldPylon,
                        ) => 0,
                        (Personality::Turtle, BuildingKind::Extractor(_)) => 1,
                        (Personality::Turtle, BuildingKind::Storage(_)) => 2,
                        (Personality::Turtle, BuildingKind::Factory(_)) => 3,
                        (Personality::Builder, BuildingKind::Extractor(_)) => 0,
                        (Personality::Builder, BuildingKind::Storage(_)) => 1,
                        (Personality::Builder, BuildingKind::Factory(_)) => 2,
                        (Personality::Builder, BuildingKind::Defense) => 3,
                        _ => 5,
                    }
                };
                let mut v: Vec<(u8, u8, u32)> = self
                    .layout
                    .buildings
                    .iter()
                    .filter_map(|b| {
                        let d = c.building(&b.def)?;
                        let k = cat(d);
                        (k != u8::MAX && b.level > 0 && b.level < target_level(d, core))
                            .then_some((k, b.level, b.id))
                    })
                    .collect();
                v.sort_unstable();
                for (_, _, id) in v {
                    if let Some(cand) = self.upgrade_cand(id) {
                        out.push(cand);
                    }
                }
            }
            Phase::Lab => {
                if let Some(d) = c.buildings.iter().find(|d| d.kind == BuildingKind::Lab) {
                    if self.layout.count_of(&d.id) < d.max_count_at_core(core)
                        && d.core_required_for(1) <= core
                        && let Some(cand) = self.place_cand(d)
                    {
                        out.push(cand);
                    } else if let Some(b) = self.layout.buildings.iter().find(|b| b.def == d.id) {
                        let id = b.id;
                        if b.level < target_level(d, core)
                            && let Some(cand) = self.upgrade_cand(id)
                        {
                            out.push(cand);
                        }
                    }
                }
            }
            Phase::DefPlace => {
                let mut defs = self.defs_of(|d| d.kind == BuildingKind::Defense);
                defs.sort_by_key(|d| (d.stats(1).cost.total(), d.id.clone()));
                for d in defs {
                    let max = d.max_count_at_core(core);
                    let want = match self.p {
                        Personality::Turtle => max,
                        _ => max.div_ceil(2),
                    };
                    if self.layout.count_of(&d.id) < want
                        && d.core_required_for(1) <= core
                        && let Some(cand) = self.place_cand(d)
                    {
                        out.push(cand);
                    }
                }
            }
            Phase::UtilPlace => {
                for d in self.defs_of(|d| {
                    matches!(
                        d.kind,
                        BuildingKind::ShieldPylon | BuildingKind::Factory(Domain::Air)
                    )
                }) {
                    let want = match (d.kind, self.p) {
                        (BuildingKind::Factory(_), Personality::Turtle) => 0,
                        (BuildingKind::Factory(_), _) => 1,
                        (_, Personality::Turtle) => d.max_count_at_core(core),
                        _ => 1,
                    };
                    if self.layout.count_of(&d.id) < want
                        && self.layout.count_of(&d.id) < d.max_count_at_core(core)
                        && d.core_required_for(1) <= core
                        && let Some(cand) = self.place_cand(d)
                    {
                        out.push(cand);
                    }
                }
            }
            Phase::Walls => {
                if let Some(d) = c.buildings.iter().find(|d| d.kind == BuildingKind::Wall) {
                    let cap = match self.p {
                        Personality::Turtle => 60,
                        _ => 24,
                    };
                    if self.layout.count_of(&d.id) < cap
                        && self.layout.count_of(&d.id) < d.max_count_at_core(core)
                        && let Some(cand) = self.place_cand(d)
                    {
                        out.push(cand);
                    }
                }
            }
        }
        out
    }

    fn apply(&mut self, cand: Cand) {
        match cand {
            Cand::Place {
                def,
                x,
                y,
                cost,
                instant,
            } => {
                self.res = self.res.saturating_sub(&cost);
                let id = self.layout.next_id();
                let level = if instant { 1 } else { 0 };
                self.layout.buildings.push(PlacedBuilding {
                    id,
                    def: def.clone(),
                    level,
                    x,
                    y,
                });
                if !instant {
                    self.busy.push(id);
                    self.builds += 1;
                }
                self.actions.push(NpcAction::Place { def, x, y });
            }
            Cand::Upgrade { id, cost, instant } => {
                self.res = self.res.saturating_sub(&cost);
                if instant {
                    if let Some(b) = self.layout.get_mut(id) {
                        b.level += 1;
                    }
                } else {
                    self.busy.push(id);
                    self.builds += 1;
                }
                self.actions.push(NpcAction::Upgrade { building: id });
            }
        }
    }

    fn build_phase(&mut self, max_actions: usize) {
        let order = phase_order(self.p);
        let mut walls_extra = 0usize;
        loop {
            let builders = self.stats().builders.max(1);
            let normal = self
                .actions
                .iter()
                .filter(|a| !matches!(a, NpcAction::Place { def, .. } if self.c.building(def).is_some_and(|d| d.kind == BuildingKind::Wall)))
                .count();
            if self.builds >= builders || normal >= max_actions || walls_extra >= 8 {
                return;
            }
            let stats = self.stats();
            let mut chosen = None;
            'phases: for ph in order {
                for cand in self.cands(*ph) {
                    let cost = cand.cost();
                    if self.unreachable(&stats, &cost) {
                        continue;
                    }
                    if self.res.covers(&cost) {
                        chosen = Some((cand, *ph));
                        break 'phases;
                    }
                    if ph.strict() {
                        self.saving = true;
                        return;
                    }
                }
            }
            let Some((cand, ph)) = chosen else { return };
            if ph == Phase::Walls {
                walls_extra += 1;
            }
            self.apply(cand);
        }
    }

    fn train_phase(&mut self, v: &NpcView, max_actions: usize) {
        let c = self.c;
        let stats = self.stats();
        let budget_pct = if self.saving {
            self.p.train_budget_pct() / 2
        } else {
            self.p.train_budget_pct()
        };
        for dom in [Domain::Ground, Domain::Air] {
            if self.actions.len() >= max_actions {
                return;
            }
            let di = dom_i(dom);
            let fl = stats.factory_level(dom);
            let used = army_housing(c, v.army, dom) + self.train_h[di];
            let free = stats.housing_for(dom).saturating_sub(used);
            if fl == 0 || free == 0 || self.train_items[di] >= 2 {
                continue;
            }
            let mut avail: Vec<_> = c
                .units
                .iter()
                .filter(|u| u.domain == dom && u.factory_required <= fl && u.housing <= free)
                .collect();
            if avail.is_empty() {
                continue;
            }
            avail.sort_by_key(|u| (std::cmp::Reverse(u.housing), u.id.clone()));
            let u = match self.p {
                Personality::Raider => avail[self.rng.below(avail.len().min(2) as u64) as usize],
                _ => avail[self.rng.below(avail.len() as u64) as usize],
            };
            let level = v.unit_levels.get(&u.id).copied().unwrap_or(1);
            let cost = u.stats(level).train_cost;
            let budget = self.res.scale(budget_pct, 100);
            let mut n = (free / u.housing.max(1)).min(25) as u64;
            for k in ResourceKind::ALL {
                if cost.get(k) > 0 {
                    n = n.min(budget.get(k) / cost.get(k));
                }
            }
            if n == 0 {
                continue;
            }
            self.res = self.res.saturating_sub(&cost.mul(n));
            self.train_h[di] += u.housing * n as u32;
            self.train_items[di] += 1;
            self.actions.push(NpcAction::Train {
                unit: u.id.clone(),
                count: n as u32,
            });
        }
    }

    fn research_phase(&mut self, v: &NpcView, max_actions: usize) {
        if self.researching || self.actions.len() >= max_actions {
            return;
        }
        let c = self.c;
        let stats = self.stats();
        if stats.lab_level == 0 {
            return;
        }
        let mut best: Option<(u32, u8, String, Resources)> = None;
        for u in &c.units {
            let have: u32 = v
                .army
                .iter()
                .filter(|e| e.unit == u.id)
                .map(|e| e.count)
                .sum();
            let level = v.unit_levels.get(&u.id).copied().unwrap_or(1);
            if level >= u.max_level {
                continue;
            }
            let s = u.stats(level + 1);
            if s.lab_required > stats.lab_level
                || !self.res.scale(70, 100).covers(&s.research_cost)
                || self.unreachable(&stats, &s.research_cost)
            {
                continue;
            }
            // Prefer units we actually field, then the lowest level.
            let key = (std::cmp::Reverse(have), level);
            if best
                .as_ref()
                .is_none_or(|b| key < (std::cmp::Reverse(b.0), b.1))
            {
                best = Some((have, level, u.id.clone(), s.research_cost));
            }
        }
        if let Some((_, _, unit, cost)) = best {
            self.res = self.res.saturating_sub(&cost);
            self.researching = true;
            self.actions.push(NpcAction::Research { unit });
        }
    }
}

fn army_housing(c: &Content, army: &[ArmyEntry], dom: Domain) -> u32 {
    army.iter()
        .filter_map(|e| {
            c.unit(&e.unit)
                .filter(|u| u.domain == dom)
                .map(|u| u.housing * e.count)
        })
        .sum()
}

/// Decide what a commander does next: at most `max_actions` (walls and the
/// optional raid come on top). Deterministic for a given view.
pub fn decide(
    content: &Content,
    v: &NpcView,
    p: Personality,
    max_actions: usize,
) -> Vec<NpcAction> {
    let mut w = Work {
        c: content,
        p,
        layout: v.layout.clone(),
        res: v.res,
        busy: v.queue.busy_buildings.clone(),
        builds: v.queue.builds,
        train_h: v.queue.training_housing,
        train_items: v.queue.training_items,
        researching: v.queue.researching,
        saving: false,
        actions: Vec::new(),
        rng: Rng::new(v.seed ^ (v.now as u64).rotate_left(17)),
    };
    if v.level < v.level_cap {
        w.build_phase(max_actions);
    }
    let non_wall = |w: &Work| {
        w.actions
            .iter()
            .filter(|a| !matches!(a, NpcAction::Place { def, .. } if content.building(def).is_some_and(|d| d.kind == BuildingKind::Wall)))
            .count()
    };
    let before = non_wall(&w);
    w.train_phase(v, before + max_actions.clamp(1, 2));
    w.research_phase(v, before + max_actions + 1);
    // Raid: only with a decent army at home.
    if !v.raid_targets.is_empty() {
        let stats = w.stats();
        let cap = stats.army_capacity();
        let used: u32 = [Domain::Ground, Domain::Air]
            .iter()
            .map(|d| army_housing(content, v.army, *d))
            .sum();
        if used >= 6 && used * 2 >= cap {
            let own = v.level;
            let mut good: Vec<&RaidTarget> = v
                .raid_targets
                .iter()
                .filter(|t| t.level <= own + 1)
                .collect();
            if good.is_empty() && p == Personality::Raider {
                good = v.raid_targets.iter().collect();
            }
            if !good.is_empty() {
                let t = good[w.rng.below(good.len() as u64) as usize];
                w.actions.push(NpcAction::Raid { target: t.base });
            }
        }
    }
    w.actions
}

/// A commander's grown-up state, used to seed new commanders and to test the
/// brain with instant completion.
#[derive(Clone, Debug)]
pub struct Grown {
    pub layout: BaseLayout,
    pub res: Resources,
    pub army: Vec<ArmyEntry>,
    pub unit_levels: BTreeMap<String, u8>,
    pub xp: u64,
    pub level: u32,
}

impl Grown {
    pub fn new(content: &Content) -> Grown {
        Grown {
            layout: starter_layout(content),
            res: content.balance.starting_resources,
            army: Vec::new(),
            unit_levels: BTreeMap::new(),
            xp: 0,
            level: 1,
        }
    }

    /// Apply an action with instant completion, checking every game rule.
    /// Returns an error describing the violated rule.
    pub fn apply(&mut self, c: &Content, a: &NpcAction) -> Result<(), String> {
        let pay = |res: &mut Resources, cost: &Resources| -> Result<(), String> {
            *res = res
                .checked_sub(cost)
                .ok_or_else(|| "insufficient resources".to_string())?;
            Ok(())
        };
        match a {
            NpcAction::Place { def, x, y } => {
                self.layout
                    .check_new(c, def, *x, *y)
                    .map_err(|e| e.to_string())?;
                let d = c.building(def).ok_or("unknown building")?;
                pay(&mut self.res, &d.stats(1).cost)?;
                let id = self.layout.next_id();
                self.layout.buildings.push(PlacedBuilding {
                    id,
                    def: def.clone(),
                    level: 1,
                    x: *x,
                    y: *y,
                });
                self.add_xp(c, d.stats(1).xp);
            }
            NpcAction::Upgrade { building } => {
                let target = self
                    .layout
                    .check_upgrade(c, *building)
                    .map_err(|e| e.to_string())?;
                let def = self
                    .layout
                    .get(*building)
                    .map(|b| b.def.clone())
                    .ok_or("missing")?;
                let d = c.building(&def).ok_or("unknown building")?;
                pay(&mut self.res, &d.stats(target).cost)?;
                if let Some(b) = self.layout.get_mut(*building) {
                    b.level = target;
                }
                self.add_xp(c, d.stats(target).xp);
            }
            NpcAction::Train { unit, count } => {
                let u = c.unit(unit).ok_or("unknown unit")?;
                let stats = econ::base_stats(c, &self.layout);
                let fl = stats.factory_level(u.domain);
                if fl == 0 || fl < u.factory_required {
                    return Err("factory too weak".into());
                }
                if army_housing(c, &self.army, u.domain) + u.housing * count
                    > stats.housing_for(u.domain)
                {
                    return Err("no housing".into());
                }
                let level = self.unit_levels.get(unit).copied().unwrap_or(1);
                pay(&mut self.res, &u.stats(level).train_cost.mul(*count as u64))?;
                crate::brain::merge(&mut self.army, unit, level, *count);
            }
            NpcAction::Research { unit } => {
                let u = c.unit(unit).ok_or("unknown unit")?;
                let next = self.unit_levels.get(unit).copied().unwrap_or(1) + 1;
                if next > u.max_level {
                    return Err("max level".into());
                }
                let s = u.stats(next);
                if econ::base_stats(c, &self.layout).lab_level < s.lab_required.max(1) {
                    return Err("lab too weak".into());
                }
                pay(&mut self.res, &s.research_cost)?;
                self.unit_levels.insert(unit.clone(), next);
            }
            NpcAction::Raid { .. } => {}
        }
        Ok(())
    }

    fn add_xp(&mut self, c: &Content, xp: u64) {
        self.xp += xp;
        self.level = c.balance.level_for_xp(self.xp);
    }

    /// Let `secs` of production pass.
    pub fn advance(&mut self, c: &Content, secs: u64) {
        let stats = econ::base_stats(c, &self.layout);
        self.res = econ::accrue(self.res, &stats, secs);
    }
}

pub(crate) fn merge(army: &mut Vec<ArmyEntry>, unit: &str, level: u8, count: u32) {
    if let Some(e) = army.iter_mut().find(|e| e.unit == unit && e.level == level) {
        e.count += count;
    } else {
        army.push(ArmyEntry {
            unit: unit.to_string(),
            level,
            count,
        });
    }
    army.sort_by(|a, b| (&a.unit, a.level).cmp(&(&b.unit, b.level)));
}

/// Run the brain forward with instant completion until the commander reaches
/// `target_level` (or the step budget runs out), then fill its army. This
/// gives new commanders a plausible pre-grown base.
pub fn catch_up(content: &Content, id: i64, seed: u64, target_level: u32) -> Grown {
    let p = Personality::for_id(id);
    let mut g = Grown::new(content);
    let mut now = 0i64;
    let mut idle = 0;
    for step in 0..900u64 {
        let building = g.level < target_level;
        if !building && step > 0 && idle >= 2 {
            break;
        }
        let short = needs_plasma_bootstrap(content, &g.layout, &g.res);
        if short > 0 && building {
            g.res.plasma += short;
        }
        let acts = {
            let view = NpcView {
                layout: &g.layout,
                res: g.res,
                level: g.level,
                army: &g.army,
                unit_levels: &g.unit_levels,
                queue: QueueInfo::default(),
                now,
                seed: seed ^ step,
                level_cap: if building { target_level } else { 0 },
                raid_targets: &[],
            };
            decide(content, &view, p, 3)
        };
        let mut progressed = false;
        for a in &acts {
            if g.apply(content, a).is_ok() {
                progressed = true;
            }
        }
        if progressed {
            idle = 0;
        } else {
            idle += 1;
        }
        // Time passes: more when the commander is saving up.
        let hours = if progressed { 600 } else { 3600 };
        g.advance(content, hours);
        now += hours as i64;
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;
    use openspace_sim::econ::base_stats;

    fn run(c: &Content, p: Personality, id: i64, steps: usize) -> Grown {
        let mut g = Grown::new(c);
        for step in 0..steps {
            let short = needs_plasma_bootstrap(c, &g.layout, &g.res);
            g.res.plasma += short;
            let acts = {
                let v = NpcView {
                    layout: &g.layout,
                    res: g.res,
                    level: g.level,
                    army: &g.army,
                    unit_levels: &g.unit_levels,
                    queue: QueueInfo::default(),
                    now: step as i64 * 3600,
                    seed: id as u64 * 1000 + step as u64,
                    level_cap: 99,
                    raid_targets: &[],
                };
                decide(c, &v, p, 3)
            };
            for a in &acts {
                g.apply(c, a)
                    .unwrap_or_else(|e| panic!("{p:?} step {step}: {a:?} invalid: {e}"));
            }
            g.advance(c, 3600);
        }
        g
    }

    #[test]
    fn brain_makes_progress_from_starter_layout() {
        let c = Content::builtin();
        for (i, p) in [
            Personality::Builder,
            Personality::Raider,
            Personality::Turtle,
        ]
        .into_iter()
        .enumerate()
        {
            let g = run(&c, p, i as i64, 50);
            let stats = base_stats(&c, &g.layout);
            assert!(
                stats.core_level >= 3,
                "{p:?}: core stuck at {}",
                stats.core_level
            );
            assert!(g.level > 3, "{p:?}: level {}", g.level);
            assert!(g.layout.buildings.len() > starter_layout(&c).buildings.len() + 4);
            assert!(!g.army.is_empty(), "{p:?} trained nothing");
            // Everything is placed legally and compactly inside the deployable area.
            for b in &g.layout.buildings {
                g.layout
                    .check_spot(&c, &b.def, b.x, b.y, Some(b.id))
                    .unwrap();
                assert!(
                    b.x >= 1
                        && b.y >= 1
                        && (b.x as i32) < BASE_SIZE - 3
                        && (b.y as i32) < BASE_SIZE - 3
                );
            }
        }
    }

    #[test]
    fn personalities_differ_and_are_deterministic() {
        let seen: std::collections::HashSet<_> = (0..60).map(Personality::for_id).collect();
        assert_eq!(seen.len(), 3);
        assert_eq!(Personality::for_id(17), Personality::for_id(17));
        let c = Content::builtin();
        let a = run(&c, Personality::Turtle, 3, 30);
        let b = run(&c, Personality::Turtle, 3, 30);
        assert_eq!(a.layout, b.layout);
        let turtle_def = a
            .layout
            .buildings
            .iter()
            .filter(|x| {
                c.building(&x.def)
                    .is_some_and(|d| d.kind == BuildingKind::Defense)
            })
            .count();
        let builder = run(&c, Personality::Builder, 3, 30);
        let builder_def = builder
            .layout
            .buildings
            .iter()
            .filter(|x| {
                c.building(&x.def)
                    .is_some_and(|d| d.kind == BuildingKind::Defense)
            })
            .count();
        assert!(
            turtle_def >= builder_def,
            "turtle {turtle_def} vs builder {builder_def}"
        );
    }

    #[test]
    fn catch_up_reaches_target_levels() {
        let c = Content::builtin();
        for target in [1u32, 3, 5, 8] {
            let g = catch_up(&c, 11, 99, target);
            assert!(g.level >= target.min(2), "target {target} got {}", g.level);
            for b in &g.layout.buildings {
                g.layout
                    .check_spot(&c, &b.def, b.x, b.y, Some(b.id))
                    .unwrap();
            }
        }
        let g = catch_up(&c, 11, 99, 6);
        assert!(!g.army.is_empty());
    }

    #[test]
    fn respects_level_cap_and_queue() {
        let c = Content::builtin();
        let g = Grown::new(&c);
        let mut v = NpcView {
            layout: &g.layout,
            res: Resources::new(50_000, 50_000, 5_000),
            level: 5,
            army: &[],
            unit_levels: &g.unit_levels,
            queue: QueueInfo::default(),
            now: 0,
            seed: 1,
            level_cap: 5,
            raid_targets: &[],
        };
        let acts = decide(&c, &v, Personality::Builder, 3);
        assert!(
            acts.iter()
                .all(|a| !matches!(a, NpcAction::Place { .. } | NpcAction::Upgrade { .. }))
        );
        v.level_cap = 9;
        // Busy builders: nothing new is started.
        v.queue.builds = 1;
        let acts = decide(&c, &v, Personality::Builder, 3);
        assert!(
            acts.iter()
                .all(|a| !matches!(a, NpcAction::Place { .. } | NpcAction::Upgrade { .. }))
        );
        v.queue.builds = 0;
        let acts = decide(&c, &v, Personality::Builder, 3);
        assert!(
            acts.iter()
                .any(|a| matches!(a, NpcAction::Place { .. } | NpcAction::Upgrade { .. }))
        );
    }
}
