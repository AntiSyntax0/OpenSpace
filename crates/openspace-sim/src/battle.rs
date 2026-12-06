//! Deterministic battle simulation.
//!
//! The attacker drops units at chosen ticks (`DeployCmd`). Units fight on
//! their own: ground units path around buildings with a cost field and blast
//! through walls that block them; aircraft fly straight. Defensive buildings
//! and garrisoned defender units shoot back. The same setup plus the same
//! command log always yields the same `BattleOutcome` and `state_hash`.

use crate::ArmyEntry;
use crate::layout::{BaseLayout, can_deploy_at};
use crate::math::{Rng, dist, dist_to_rect, dist2, step_towards};
use openspace_data::{
    BASE_SIZE, BuildingKind, Content, Domain, TICKS_PER_SEC, TILE, TargetPref, Weapon,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const GRID: usize = BASE_SIZE as usize;
const UNREACHABLE: u32 = u32::MAX;
/// Extra path cost for crossing a wall tile (it must be destroyed first).
const WALL_COST: u32 = 80;
/// Radius (milli-tiles) in which units notice enemy units.
const AGGRO: i64 = 4 * TILE as i64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleSetup {
    pub seed: u64,
    pub defender_layout: BaseLayout,
    /// Alliance reinforcements defending the base.
    pub garrison: Vec<ArmyEntry>,
    /// Units the attacker may deploy.
    pub attacker_army: Vec<ArmyEntry>,
    pub max_ticks: u32,
    /// Deploy clearance in tiles (from balance).
    pub deploy_clearance: u32,
}

impl BattleSetup {
    pub fn new(
        content: &Content,
        seed: u64,
        defender_layout: BaseLayout,
        garrison: Vec<ArmyEntry>,
        attacker_army: Vec<ArmyEntry>,
    ) -> Self {
        Self {
            seed,
            defender_layout,
            garrison,
            attacker_army,
            max_ticks: content.balance.battle_secs * TICKS_PER_SEC,
            deploy_clearance: content.balance.deploy_clearance,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeployCmd {
    pub tick: u32,
    pub unit: String,
    pub level: u8,
    /// Milli-tile position.
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Team {
    Attacker,
    Defender,
}

/// Visual / bookkeeping events produced by a tick.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SimEvent {
    Deployed {
        unit: u32,
    },
    DeployRejected {
        index: usize,
    },
    UnitShot {
        unit: u32,
        x: i32,
        y: i32,
        splash: u32,
    },
    BuildingShot {
        building: u32,
        x: i32,
        y: i32,
        splash: u32,
    },
    BuildingDestroyed {
        building: u32,
    },
    UnitDied {
        unit: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleOutcome {
    pub stars: u8,
    pub destruction_pct: u8,
    pub core_destroyed: bool,
    pub destroyed_buildings: Vec<u32>,
    /// Attacker units that went into the battle, by (unit, level).
    pub deployed: Vec<ArmyEntry>,
    /// Attacker units still alive at the end (they return home).
    pub survivors: Vec<ArmyEntry>,
    /// Garrison units that survived.
    pub garrison_survivors: Vec<ArmyEntry>,
    pub ticks: u32,
    pub state_hash: u64,
    pub rejected_commands: u32,
}

#[derive(Clone, Debug)]
pub struct SimBuilding {
    pub id: u32,
    pub def: String,
    pub kind: BuildingKind,
    pub level: u8,
    /// Footprint in milli-tiles.
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
    pub hp: u32,
    pub max_hp: u32,
    pub weapon: Option<Weapon>,
    pub shield_pct: u32,
    cooldown: u32,
    target: Option<u32>,
    pub destroyed: bool,
}

impl SimBuilding {
    pub fn center(&self) -> (i32, i32) {
        ((self.x0 + self.x1) / 2, (self.y0 + self.y1) / 2)
    }
    fn dist_from(&self, x: i32, y: i32) -> i64 {
        dist_to_rect(x, y, self.x0, self.y0, self.x1, self.y1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    None,
    Building(usize),
    Unit(usize),
}

#[derive(Clone, Debug)]
pub struct SimUnit {
    pub id: u32,
    pub team: Team,
    pub unit: String,
    pub level: u8,
    pub domain: Domain,
    pub x: i32,
    pub y: i32,
    pub hp: u32,
    pub max_hp: u32,
    weapon: Weapon,
    speed: u32,
    pref: TargetPref,
    cooldown: u32,
    target: Target,
    pub alive: bool,
}

pub struct Battle<'c> {
    content: &'c Content,
    pub setup: BattleSetup,
    pub tick: u32,
    pub buildings: Vec<SimBuilding>,
    pub units: Vec<SimUnit>,
    /// Remaining deployable attacker units by (unit, level).
    remaining: BTreeMap<(String, u8), u32>,
    deployed: BTreeMap<(String, u8), u32>,
    /// Tile -> building index occupying it.
    occupancy: Vec<Option<usize>>,
    /// Cached path fields per target building index.
    fields: BTreeMap<usize, Vec<u32>>,
    rng: Rng,
    rejected: u32,
    finished: bool,
    total_counted: u32,
}

impl<'c> Battle<'c> {
    pub fn new(content: &'c Content, setup: BattleSetup) -> Self {
        let mut buildings = Vec::new();
        for b in &setup.defender_layout.buildings {
            let Some(def) = content.building(&b.def) else {
                continue;
            };
            if b.level == 0 {
                continue; // under construction: not part of the battle
            }
            let st = def.stats(b.level);
            let x0 = b.x as i32 * TILE;
            let y0 = b.y as i32 * TILE;
            let s = def.size as i32 * TILE;
            buildings.push(SimBuilding {
                id: b.id,
                def: b.def.clone(),
                kind: def.kind,
                level: b.level,
                x0,
                y0,
                x1: x0 + s,
                y1: y0 + s,
                hp: st.hp.max(1),
                max_hp: st.hp.max(1),
                weapon: st.weapon,
                shield_pct: 0,
                cooldown: 0,
                target: None,
                destroyed: false,
            });
        }
        // Shield pylons protect buildings whose centre lies within their radius.
        let pylons: Vec<(i32, i32, u32, u32)> = setup
            .defender_layout
            .buildings
            .iter()
            .filter(|b| b.level > 0)
            .filter_map(|b| {
                let def = content.building(&b.def)?;
                if def.kind != BuildingKind::ShieldPylon {
                    return None;
                }
                let st = def.stats(b.level);
                let half = def.size as i32 * TILE / 2;
                Some((
                    b.x as i32 * TILE + half,
                    b.y as i32 * TILE + half,
                    st.shield_radius,
                    st.shield_pct,
                ))
            })
            .collect();
        for b in &mut buildings {
            let (cx, cy) = b.center();
            for &(px, py, r, pct) in &pylons {
                if dist(cx, cy, px, py) <= r as i64 {
                    b.shield_pct = b.shield_pct.max(pct);
                }
            }
        }
        let mut occupancy = vec![None; GRID * GRID];
        for (i, b) in buildings.iter().enumerate() {
            for ty in (b.y0 / TILE)..(b.y1 / TILE) {
                for tx in (b.x0 / TILE)..(b.x1 / TILE) {
                    if (0..BASE_SIZE).contains(&tx) && (0..BASE_SIZE).contains(&ty) {
                        occupancy[ty as usize * GRID + tx as usize] = Some(i);
                    }
                }
            }
        }
        let mut remaining = BTreeMap::new();
        for e in &setup.attacker_army {
            if content.unit(&e.unit).is_some() && e.count > 0 {
                *remaining.entry((e.unit.clone(), e.level)).or_insert(0) += e.count;
            }
        }
        let total_counted = buildings
            .iter()
            .filter(|b| b.kind.counts_for_destruction())
            .count() as u32;
        let rng = Rng::new(setup.seed);
        let mut battle = Battle {
            content,
            setup,
            tick: 0,
            buildings,
            units: Vec::new(),
            remaining,
            deployed: BTreeMap::new(),
            occupancy,
            fields: BTreeMap::new(),
            rng,
            rejected: 0,
            finished: false,
            total_counted,
        };
        battle.spawn_garrison();
        battle
    }

    fn spawn_garrison(&mut self) {
        let (cx, cy) = self
            .buildings
            .iter()
            .find(|b| b.kind == BuildingKind::Core)
            .map(|b| b.center())
            .unwrap_or((BASE_SIZE * TILE / 2, BASE_SIZE * TILE / 2));
        let garrison = self.setup.garrison.clone();
        for e in garrison {
            for _ in 0..e.count {
                let ox = self.rng.range_i32(-1500, 1500);
                let oy = self.rng.range_i32(-1500, 1500);
                self.spawn_unit(Team::Defender, &e.unit, e.level, cx + ox, cy + oy);
            }
        }
    }

    fn spawn_unit(&mut self, team: Team, unit: &str, level: u8, x: i32, y: i32) -> Option<u32> {
        let def = self.content.unit(unit)?;
        let st = def.stats(level);
        let id = self.units.len() as u32;
        self.units.push(SimUnit {
            id,
            team,
            unit: unit.to_string(),
            level,
            domain: def.domain,
            x,
            y,
            hp: st.hp.max(1),
            max_hp: st.hp.max(1),
            weapon: st.weapon,
            speed: st.speed,
            pref: def.target_pref,
            cooldown: 0,
            target: Target::None,
            alive: true,
        });
        Some(id)
    }

    pub fn content(&self) -> &Content {
        self.content
    }
    pub fn is_finished(&self) -> bool {
        self.finished
    }
    pub fn remaining(&self) -> &BTreeMap<(String, u8), u32> {
        &self.remaining
    }

    /// True if the attacker may currently deploy at this milli-tile point.
    pub fn can_deploy_at(&self, x: i32, y: i32) -> bool {
        let rects = self
            .buildings
            .iter()
            .filter(|b| !b.destroyed)
            .map(|b| (b.x0, b.y0, b.x1, b.y1));
        can_deploy_at(x, y, self.setup.deploy_clearance, rects)
    }

    fn try_deploy(&mut self, cmd: &DeployCmd) -> Option<u32> {
        let key = (cmd.unit.clone(), cmd.level);
        let left = self.remaining.get(&key).copied().unwrap_or(0);
        if left == 0 || !self.can_deploy_at(cmd.x, cmd.y) {
            return None;
        }
        let id = self.spawn_unit(Team::Attacker, &cmd.unit, cmd.level, cmd.x, cmd.y)?;
        self.remaining.insert(key.clone(), left - 1);
        *self.deployed.entry(key).or_insert(0) += 1;
        Some(id)
    }

    /// Advance one tick. `cmds` are the deploy commands scheduled for this tick
    /// (in order). Returns the events generated.
    pub fn step(&mut self, cmds: &[DeployCmd]) -> Vec<SimEvent> {
        let mut ev = Vec::new();
        if self.finished {
            return ev;
        }
        for (i, c) in cmds.iter().enumerate() {
            match self.try_deploy(c) {
                Some(id) => ev.push(SimEvent::Deployed { unit: id }),
                None => {
                    self.rejected += 1;
                    ev.push(SimEvent::DeployRejected { index: i });
                }
            }
        }
        for ui in 0..self.units.len() {
            if self.units[ui].alive {
                self.unit_act(ui, &mut ev);
            }
        }
        for bi in 0..self.buildings.len() {
            if !self.buildings[bi].destroyed && self.buildings[bi].weapon.is_some() {
                self.building_act(bi, &mut ev);
            }
        }
        self.tick += 1;
        self.check_end();
        ev
    }

    fn check_end(&mut self) {
        let all_destroyed = self
            .buildings
            .iter()
            .filter(|b| b.kind.counts_for_destruction())
            .all(|b| b.destroyed);
        let attackers_alive = self
            .units
            .iter()
            .any(|u| u.alive && u.team == Team::Attacker);
        let reserves = self.remaining.values().any(|&n| n > 0);
        if all_destroyed || self.tick >= self.setup.max_ticks || (!attackers_alive && !reserves) {
            self.finished = true;
        }
    }

    /// Attacker surrenders / ends the battle early.
    pub fn end(&mut self) {
        self.finished = true;
    }

    // -- units --------------------------------------------------------------

    fn target_valid(&self, ui: usize, t: Target) -> bool {
        match t {
            Target::None => false,
            Target::Building(bi) => !self.buildings[bi].destroyed,
            Target::Unit(oi) => {
                let o = &self.units[oi];
                o.alive && self.units[ui].weapon.hits.can_hit(o.domain)
            }
        }
    }

    fn pick_target(&mut self, ui: usize) -> Target {
        let u = &self.units[ui];
        // Enemy units nearby take priority.
        let mut best: Option<(i64, usize)> = None;
        for (oi, o) in self.units.iter().enumerate() {
            if !o.alive || o.team == u.team || !u.weapon.hits.can_hit(o.domain) {
                continue;
            }
            let d = dist2(u.x, u.y, o.x, o.y);
            let reach = AGGRO + u.weapon.range as i64;
            let limit = if u.team == Team::Defender {
                12 * TILE as i64
            } else {
                reach
            };
            if d <= limit * limit && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, oi));
            }
        }
        if let Some((_, oi)) = best {
            return Target::Unit(oi);
        }
        if u.team == Team::Defender {
            return Target::None;
        }
        // Buildings: preferred class first, else any non-wall building.
        let hits_ground = u.weapon.hits.can_hit(Domain::Ground);
        if !hits_ground {
            return Target::None;
        }
        let pref = u.pref;
        let matches_pref = |k: BuildingKind| match pref {
            TargetPref::Any => true,
            TargetPref::Defenses => k.is_defense(),
            TargetPref::Resources => k.is_resource(),
            TargetPref::Core => k == BuildingKind::Core,
        };
        let nearest = |filter: &dyn Fn(BuildingKind) -> bool| -> Option<usize> {
            let mut best: Option<(i64, usize)> = None;
            for (bi, b) in self.buildings.iter().enumerate() {
                if b.destroyed || b.kind == BuildingKind::Wall || !filter(b.kind) {
                    continue;
                }
                let d = b.dist_from(u.x, u.y);
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, bi));
                }
            }
            best.map(|(_, i)| i)
        };
        if let Some(bi) = nearest(&matches_pref) {
            return Target::Building(bi);
        }
        if let Some(bi) = nearest(&|_| true) {
            return Target::Building(bi);
        }
        // Only walls left (they don't count) - nothing to do.
        Target::None
    }

    fn unit_act(&mut self, ui: usize, ev: &mut Vec<SimEvent>) {
        if self.units[ui].cooldown > 0 {
            self.units[ui].cooldown -= 1;
        }
        let cur = self.units[ui].target;
        // Re-evaluate: drop invalid targets; attackers switch to units that come close.
        let t = if self.target_valid(ui, cur) {
            if matches!(cur, Target::Building(_)) && self.units[ui].team == Team::Attacker {
                match self.pick_target(ui) {
                    Target::Unit(o) => Target::Unit(o),
                    _ => cur,
                }
            } else {
                cur
            }
        } else {
            self.pick_target(ui)
        };
        self.units[ui].target = t;
        let (ux, uy, range) = {
            let u = &self.units[ui];
            (u.x, u.y, u.weapon.range as i64)
        };
        match t {
            Target::None => {}
            Target::Unit(oi) => {
                let (ox, oy) = (self.units[oi].x, self.units[oi].y);
                if dist(ux, uy, ox, oy) <= range {
                    self.unit_fire(ui, ox, oy, Target::Unit(oi), ev);
                } else {
                    let sp = self.units[ui].speed as i32;
                    let (nx, ny) = step_towards(ux, uy, ox, oy, sp);
                    self.move_unit(ui, nx, ny, ev);
                }
            }
            Target::Building(bi) => {
                if self.buildings[bi].dist_from(ux, uy) <= range {
                    let (cx, cy) = self.buildings[bi].center();
                    self.unit_fire(ui, cx, cy, Target::Building(bi), ev);
                } else if self.units[ui].domain == Domain::Air {
                    let (cx, cy) = self.buildings[bi].center();
                    let sp = self.units[ui].speed as i32;
                    let (nx, ny) = step_towards(ux, uy, cx, cy, sp);
                    self.units[ui].x = nx;
                    self.units[ui].y = ny;
                } else {
                    self.ground_move(ui, bi, ev);
                }
            }
        }
    }

    /// Move a ground unit along the cost field towards building `bi`.
    fn ground_move(&mut self, ui: usize, bi: usize, ev: &mut Vec<SimEvent>) {
        let (ux, uy, sp) = {
            let u = &self.units[ui];
            (u.x, u.y, u.speed as i32)
        };
        let field = self.field_for(bi);
        let tx = (ux / TILE).clamp(0, BASE_SIZE - 1);
        let ty = (uy / TILE).clamp(0, BASE_SIZE - 1);
        let here = field[ty as usize * GRID + tx as usize];
        // Choose the neighbouring tile with the lowest field value.
        let mut best: Option<(u32, i32, i32)> = None;
        for (dx, dy) in [
            (0, -1),
            (1, 0),
            (0, 1),
            (-1, 0),
            (1, -1),
            (1, 1),
            (-1, 1),
            (-1, -1),
        ] {
            let nx = tx + dx;
            let ny = ty + dy;
            if !(0..BASE_SIZE).contains(&nx) || !(0..BASE_SIZE).contains(&ny) {
                continue;
            }
            let v = field[ny as usize * GRID + nx as usize];
            if v != UNREACHABLE && best.is_none_or(|(bv, _, _)| v < bv) {
                best = Some((v, nx, ny));
            }
        }
        let (gx, gy) = match best {
            Some((v, nx, ny)) if here == UNREACHABLE || v < here => (nx, ny),
            _ => {
                // Already at a local minimum (adjacent to target) or unreachable: go straight.
                let (cx, cy) = self.buildings[bi].center();
                let (nx, ny) = step_towards(ux, uy, cx, cy, sp);
                self.move_unit(ui, nx, ny, ev);
                return;
            }
        };
        // Blocked by a wall? Attack it instead of moving.
        if let Some(wi) = self.occupancy[gy as usize * GRID + gx as usize] {
            let w = &self.buildings[wi];
            if !w.destroyed && wi != bi && w.kind == BuildingKind::Wall {
                let (wx, wy) = w.center();
                if w.dist_from(ux, uy) <= (self.units[ui].weapon.range as i64).max(TILE as i64 / 2)
                {
                    self.unit_fire(ui, wx, wy, Target::Building(wi), ev);
                    return;
                }
            }
        }
        let cx = gx * TILE + TILE / 2;
        let cy = gy * TILE + TILE / 2;
        let (nx, ny) = step_towards(ux, uy, cx, cy, sp);
        self.move_unit(ui, nx, ny, ev);
    }

    fn move_unit(&mut self, ui: usize, nx: i32, ny: i32, _ev: &mut Vec<SimEvent>) {
        let u = &mut self.units[ui];
        if u.domain == Domain::Ground {
            // Never step into a standing wall tile.
            let tx = nx / TILE;
            let ty = ny / TILE;
            if (0..BASE_SIZE).contains(&tx)
                && (0..BASE_SIZE).contains(&ty)
                && let Some(bi) = self.occupancy[ty as usize * GRID + tx as usize]
            {
                let b = &self.buildings[bi];
                if !b.destroyed && b.kind == BuildingKind::Wall {
                    return;
                }
            }
        }
        u.x = nx;
        u.y = ny;
    }

    fn unit_fire(&mut self, ui: usize, x: i32, y: i32, target: Target, ev: &mut Vec<SimEvent>) {
        if self.units[ui].cooldown > 0 {
            return;
        }
        let w = self.units[ui].weapon;
        let team = self.units[ui].team;
        self.units[ui].cooldown = w.cooldown_ticks;
        ev.push(SimEvent::UnitShot {
            unit: self.units[ui].id,
            x,
            y,
            splash: w.splash,
        });
        let radius = w.splash as i64;
        match target {
            Target::None => {}
            Target::Unit(oi) => self.damage_unit(oi, w.damage, ev),
            Target::Building(bi) => self.damage_building(bi, w.damage, w.vs_buildings_pct, ev),
        }
        if radius == 0 {
            return;
        }
        // Splash: other enemy units around the impact point.
        for oi in 0..self.units.len() {
            if Target::Unit(oi) == target {
                continue;
            }
            let o = &self.units[oi];
            if o.alive
                && o.team != team
                && w.hits.can_hit(o.domain)
                && dist(o.x, o.y, x, y) <= radius
            {
                self.damage_unit(oi, w.damage, ev);
            }
        }
        // Attacker splash also hits nearby buildings for half damage.
        if team == Team::Attacker && w.hits.can_hit(Domain::Ground) {
            for bj in 0..self.buildings.len() {
                if Target::Building(bj) == target || self.buildings[bj].destroyed {
                    continue;
                }
                if self.buildings[bj].dist_from(x, y) <= radius {
                    self.damage_building(bj, w.damage / 2, w.vs_buildings_pct, ev);
                }
            }
        }
    }

    fn damage_unit(&mut self, oi: usize, dmg: u32, ev: &mut Vec<SimEvent>) {
        let o = &mut self.units[oi];
        if !o.alive {
            return;
        }
        o.hp = o.hp.saturating_sub(dmg.max(1));
        if o.hp == 0 {
            o.alive = false;
            ev.push(SimEvent::UnitDied { unit: o.id });
        }
    }

    fn damage_building(&mut self, bi: usize, dmg: u32, vs_pct: u32, ev: &mut Vec<SimEvent>) {
        let b = &mut self.buildings[bi];
        if b.destroyed {
            return;
        }
        let d = dmg as u64 * vs_pct as u64 / 100 * (100 - b.shield_pct.min(90)) as u64 / 100;
        b.hp = b.hp.saturating_sub((d as u32).max(1));
        if b.hp == 0 {
            b.destroyed = true;
            ev.push(SimEvent::BuildingDestroyed { building: b.id });
            // Paths change when anything is destroyed.
            self.fields.clear();
        }
    }

    // -- buildings ------------------------------------------------------------

    fn building_act(&mut self, bi: usize, ev: &mut Vec<SimEvent>) {
        let w = self.buildings[bi].weapon.expect("checked");
        if self.buildings[bi].cooldown > 0 {
            self.buildings[bi].cooldown -= 1;
        }
        let range = w.range as i64;
        // Keep current target if still valid and in range.
        let valid = |s: &Self, oi: u32| -> bool {
            let o = &s.units[oi as usize];
            o.alive
                && o.team == Team::Attacker
                && w.hits.can_hit(o.domain)
                && s.buildings[bi].dist_from(o.x, o.y) <= range
        };
        let mut target = self.buildings[bi].target.filter(|&oi| valid(self, oi));
        if target.is_none() {
            let mut best: Option<(i64, u32)> = None;
            for o in &self.units {
                if !o.alive || o.team != Team::Attacker || !w.hits.can_hit(o.domain) {
                    continue;
                }
                let d = self.buildings[bi].dist_from(o.x, o.y);
                if d <= range && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, o.id));
                }
            }
            target = best.map(|(_, id)| id);
        }
        self.buildings[bi].target = target;
        let Some(oi) = target else { return };
        if self.buildings[bi].cooldown > 0 {
            return;
        }
        self.buildings[bi].cooldown = w.cooldown_ticks;
        let (tx, ty) = (self.units[oi as usize].x, self.units[oi as usize].y);
        ev.push(SimEvent::BuildingShot {
            building: self.buildings[bi].id,
            x: tx,
            y: ty,
            splash: w.splash,
        });
        if w.splash == 0 {
            self.damage_unit(oi as usize, w.damage, ev);
        } else {
            for uj in 0..self.units.len() {
                let o = &self.units[uj];
                if o.alive
                    && o.team == Team::Attacker
                    && w.hits.can_hit(o.domain)
                    && dist(o.x, o.y, tx, ty) <= w.splash as i64
                {
                    self.damage_unit(uj, w.damage, ev);
                }
            }
        }
    }

    // -- pathing --------------------------------------------------------------

    /// Dijkstra cost field (per tile) to reach building `bi`. Other buildings
    /// are impassable except walls, which cost extra (they get destroyed).
    fn field_for(&mut self, bi: usize) -> &Vec<u32> {
        if !self.fields.contains_key(&bi) {
            let f = self.compute_field(bi);
            self.fields.insert(bi, f);
        }
        &self.fields[&bi]
    }

    fn compute_field(&self, bi: usize) -> Vec<u32> {
        let mut dist = vec![UNREACHABLE; GRID * GRID];
        let mut heap = std::collections::BinaryHeap::new();
        let b = &self.buildings[bi];
        for ty in (b.y0 / TILE)..(b.y1 / TILE) {
            for tx in (b.x0 / TILE)..(b.x1 / TILE) {
                if (0..BASE_SIZE).contains(&tx) && (0..BASE_SIZE).contains(&ty) {
                    let i = ty as usize * GRID + tx as usize;
                    dist[i] = 0;
                    heap.push(std::cmp::Reverse((0u32, i)));
                }
            }
        }
        while let Some(std::cmp::Reverse((d, i))) = heap.pop() {
            if d > dist[i] {
                continue;
            }
            let x = (i % GRID) as i32;
            let y = (i / GRID) as i32;
            for (dx, dy, c) in [
                (0, -1, 10),
                (1, 0, 10),
                (0, 1, 10),
                (-1, 0, 10),
                (1, -1, 14),
                (1, 1, 14),
                (-1, 1, 14),
                (-1, -1, 14),
            ] {
                let nx = x + dx;
                let ny = y + dy;
                if !(0..BASE_SIZE).contains(&nx) || !(0..BASE_SIZE).contains(&ny) {
                    continue;
                }
                let ni = ny as usize * GRID + nx as usize;
                let mut cost = c;
                if let Some(oi) = self.occupancy[ni] {
                    let o = &self.buildings[oi];
                    if !o.destroyed && oi != bi {
                        if o.kind == BuildingKind::Wall {
                            cost += WALL_COST;
                        } else {
                            continue;
                        }
                    }
                }
                let nd = d + cost;
                if nd < dist[ni] {
                    dist[ni] = nd;
                    heap.push(std::cmp::Reverse((nd, ni)));
                }
            }
        }
        dist
    }

    // -- results ----------------------------------------------------------------

    pub fn state_hash(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        let mut mix = |v: u64| {
            for b in v.to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
        };
        mix(self.tick as u64);
        for b in &self.buildings {
            mix(b.id as u64);
            mix(b.hp as u64);
        }
        for u in &self.units {
            mix(u.id as u64);
            mix(u.x as u32 as u64);
            mix(u.y as u32 as u64);
            mix(u.hp as u64);
        }
        h
    }

    pub fn destruction_pct(&self) -> u8 {
        if self.total_counted == 0 {
            return 100;
        }
        let d = self
            .buildings
            .iter()
            .filter(|b| b.kind.counts_for_destruction() && b.destroyed)
            .count() as u32;
        (d * 100 / self.total_counted) as u8
    }

    pub fn outcome(&self) -> BattleOutcome {
        let pct = self.destruction_pct();
        let core_destroyed = self
            .buildings
            .iter()
            .any(|b| b.kind == BuildingKind::Core && b.destroyed);
        let mut stars = 0;
        if pct >= 50 {
            stars += 1;
        }
        if core_destroyed {
            stars += 1;
        }
        if pct >= 100 {
            stars += 1;
        }
        let tally = |team: Team| {
            let mut m: BTreeMap<(String, u8), u32> = BTreeMap::new();
            for u in &self.units {
                if u.alive && u.team == team {
                    *m.entry((u.unit.clone(), u.level)).or_insert(0) += 1;
                }
            }
            m
        };
        let to_vec = |m: &BTreeMap<(String, u8), u32>| {
            m.iter()
                .filter(|(_, n)| **n > 0)
                .map(|((unit, level), &count)| ArmyEntry {
                    unit: unit.clone(),
                    level: *level,
                    count,
                })
                .collect::<Vec<_>>()
        };
        BattleOutcome {
            stars,
            destruction_pct: pct,
            core_destroyed,
            destroyed_buildings: self
                .buildings
                .iter()
                .filter(|b| b.destroyed)
                .map(|b| b.id)
                .collect(),
            deployed: to_vec(&self.deployed),
            survivors: to_vec(&tally(Team::Attacker)),
            garrison_survivors: to_vec(&tally(Team::Defender)),
            ticks: self.tick,
            state_hash: self.state_hash(),
            rejected_commands: self.rejected,
        }
    }
}

/// Run a whole battle from a command log. `end_tick` lets the attacker stop
/// early (the client sends the tick at which they pressed "End battle").
/// Commands must be sorted by tick; out-of-order commands are rejected.
pub fn simulate(
    content: &Content,
    setup: BattleSetup,
    cmds: &[DeployCmd],
    end_tick: Option<u32>,
) -> BattleOutcome {
    let mut b = Battle::new(content, setup);
    let mut i = 0;
    let mut late = 0u32;
    while !b.is_finished() {
        if let Some(e) = end_tick
            && b.tick >= e
        {
            b.end();
            break;
        }
        let start = i;
        while i < cmds.len() && cmds[i].tick <= b.tick {
            if cmds[i].tick < b.tick {
                late += 1;
            }
            i += 1;
        }
        let now: Vec<DeployCmd> = cmds[start..i]
            .iter()
            .filter(|c| c.tick == b.tick)
            .cloned()
            .collect();
        b.step(&now);
    }
    let mut out = b.outcome();
    out.rejected_commands += late + (cmds.len() - i) as u32;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::starter_layout;

    fn army(c: &Content) -> Vec<ArmyEntry> {
        let _ = c;
        vec![
            ArmyEntry {
                unit: "trooper".into(),
                level: 1,
                count: 30,
            },
            ArmyEntry {
                unit: "wasp_gunship".into(),
                level: 1,
                count: 3,
            },
        ]
    }

    fn cmds() -> Vec<DeployCmd> {
        let mut v = Vec::new();
        for i in 0..30 {
            v.push(DeployCmd {
                tick: i * 2,
                unit: "trooper".into(),
                level: 1,
                x: 2000 + (i as i32 % 5) * 300,
                y: 2000,
            });
        }
        for i in 0..3 {
            v.push(DeployCmd {
                tick: 70 + i,
                unit: "wasp_gunship".into(),
                level: 1,
                x: 38_000,
                y: 38_000,
            });
        }
        v.sort_by_key(|c| c.tick);
        v
    }

    #[test]
    fn battle_is_deterministic() {
        let c = Content::builtin();
        let setup = BattleSetup::new(&c, 42, starter_layout(&c), vec![], army(&c));
        let a = simulate(&c, setup.clone(), &cmds(), None);
        let b = simulate(&c, setup, &cmds(), None);
        assert_eq!(a, b);
        assert!(
            a.destruction_pct > 0,
            "army should destroy something: {a:?}"
        );
    }

    #[test]
    fn rejects_deploy_inside_base_and_overdraw() {
        let c = Content::builtin();
        let setup = BattleSetup::new(
            &c,
            1,
            starter_layout(&c),
            vec![],
            vec![ArmyEntry {
                unit: "trooper".into(),
                level: 1,
                count: 1,
            }],
        );
        let cmds = vec![
            DeployCmd {
                tick: 0,
                unit: "trooper".into(),
                level: 1,
                x: 19_500,
                y: 19_500,
            },
            DeployCmd {
                tick: 1,
                unit: "trooper".into(),
                level: 1,
                x: 500,
                y: 500,
            },
            DeployCmd {
                tick: 2,
                unit: "trooper".into(),
                level: 1,
                x: 600,
                y: 500,
            },
        ];
        let o = simulate(&c, setup, &cmds, None);
        assert_eq!(o.rejected_commands, 2);
        assert_eq!(o.deployed.iter().map(|e| e.count).sum::<u32>(), 1);
    }

    #[test]
    fn empty_attack_ends_immediately() {
        let c = Content::builtin();
        let setup = BattleSetup::new(&c, 1, starter_layout(&c), vec![], vec![]);
        let o = simulate(&c, setup, &[], None);
        assert_eq!(o.stars, 0);
        assert!(o.ticks <= 1);
    }

    #[test]
    fn overwhelming_force_wins() {
        let c = Content::builtin();
        let setup = BattleSetup::new(
            &c,
            7,
            starter_layout(&c),
            vec![],
            vec![ArmyEntry {
                unit: "titan_walker".into(),
                level: 5,
                count: 6,
            }],
        );
        let cmds: Vec<_> = (0..6)
            .map(|i| DeployCmd {
                tick: i,
                unit: "titan_walker".into(),
                level: 5,
                x: 1000 + i as i32 * 500,
                y: 20_000,
            })
            .collect();
        let o = simulate(&c, setup, &cmds, None);
        assert_eq!(o.stars, 3, "{o:?}");
        assert_eq!(o.destruction_pct, 100);
    }

    #[test]
    fn walls_are_breached() {
        let c = Content::builtin();
        let mut layout = starter_layout(&c);
        // Ring of walls around the core cluster.
        let mut id = layout.next_id();
        for x in 12..=28 {
            for y in [12, 28] {
                layout.buildings.push(crate::PlacedBuilding {
                    id,
                    def: "barrier_wall".into(),
                    level: 1,
                    x,
                    y,
                });
                id += 1;
            }
        }
        for y in 13..28 {
            for x in [12, 28] {
                layout.buildings.push(crate::PlacedBuilding {
                    id,
                    def: "barrier_wall".into(),
                    level: 1,
                    x,
                    y,
                });
                id += 1;
            }
        }
        let setup = BattleSetup::new(
            &c,
            3,
            layout,
            vec![],
            vec![ArmyEntry {
                unit: "breacher".into(),
                level: 3,
                count: 40,
            }],
        );
        let cmds: Vec<_> = (0..40)
            .map(|i| DeployCmd {
                tick: i,
                unit: "breacher".into(),
                level: 3,
                x: 2000,
                y: 20_000 + (i as i32 % 4) * 200,
            })
            .collect();
        let o = simulate(&c, setup, &cmds, None);
        assert!(
            o.destruction_pct > 0,
            "breachers should get through walls: {o:?}"
        );
    }

    #[test]
    fn garrison_defends() {
        let c = Content::builtin();
        let attack = vec![ArmyEntry {
            unit: "trooper".into(),
            level: 1,
            count: 10,
        }];
        let cmds: Vec<_> = (0..10)
            .map(|i| DeployCmd {
                tick: i,
                unit: "trooper".into(),
                level: 1,
                x: 2000,
                y: 2000,
            })
            .collect();
        let without = simulate(
            &c,
            BattleSetup::new(&c, 9, starter_layout(&c), vec![], attack.clone()),
            &cmds,
            None,
        );
        let garrison = vec![ArmyEntry {
            unit: "titan_walker".into(),
            level: 3,
            count: 2,
        }];
        let with = simulate(
            &c,
            BattleSetup::new(&c, 9, starter_layout(&c), garrison, attack),
            &cmds,
            None,
        );
        assert!(with.destruction_pct <= without.destruction_pct);
    }

    /// Golden hash: CI runs this on every OS; a mismatch means non-determinism.
    #[test]
    fn cross_platform_golden() {
        let c = Content::builtin();
        let setup = BattleSetup::new(&c, 1234, starter_layout(&c), vec![], army(&c));
        let o = simulate(&c, setup, &cmds(), None);
        println!(
            "golden hash = {:#x} ticks={} pct={}",
            o.state_hash, o.ticks, o.destruction_pct
        );
        if let Ok(expected) = std::env::var("OPENSPACE_GOLDEN_HASH") {
            assert_eq!(format!("{:#x}", o.state_hash), expected);
        }
    }
}
