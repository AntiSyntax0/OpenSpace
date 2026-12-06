//! NPC content for OpenSpace: deterministic generators for PvE bases.
//!
//! Everything here is a pure function of the content and a seed, so a server
//! can regenerate (or verify) any outpost layout.

pub mod brain;
pub mod names;
pub mod raid;

pub use brain::{
    Grown, NpcAction, NpcView, Personality, QueueInfo, RaidTarget, catch_up, decide,
    needs_plasma_bootstrap, wants_raid,
};
pub use names::{alliance_identity, chat_line, commander_name};
pub use raid::plan_raid;

use openspace_data::{BASE_SIZE, Content, OutpostTier};
use openspace_sim::{BaseLayout, PlacedBuilding};

/// Small deterministic PRNG (splitmix64); independent of any external crate
/// version so layouts stay stable.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform value in `0..n` (n > 0).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n.max(1)
    }
}

/// Occupancy grid used while generating.
struct Grid {
    cells: Vec<bool>,
}

impl Grid {
    fn new() -> Self {
        Grid {
            cells: vec![false; (BASE_SIZE * BASE_SIZE) as usize],
        }
    }
    fn idx(x: i32, y: i32) -> usize {
        (y * BASE_SIZE + x) as usize
    }
    /// True if the square (x, y, size) plus a one-tile margin is free.
    fn free_with_margin(&self, x: i32, y: i32, s: i32) -> bool {
        for yy in (y - 1)..(y + s + 1) {
            for xx in (x - 1)..(x + s + 1) {
                if xx < 0 || yy < 0 || xx >= BASE_SIZE || yy >= BASE_SIZE {
                    continue;
                }
                if self.cells[Self::idx(xx, yy)] {
                    return false;
                }
            }
        }
        true
    }
    fn mark(&mut self, x: i32, y: i32, s: i32) {
        for yy in y..y + s {
            for xx in x..x + s {
                self.cells[Self::idx(xx, yy)] = true;
            }
        }
    }
}

/// Generate the layout of an outpost of `tier` from `seed`.
///
/// The Core sits near the centre, the listed buildings cluster around it with
/// a one-tile gap between them, and (when `wall_level > 0`) a ring of walls
/// with a few gaps encloses the cluster. Everything stays at least
/// `deploy_clearance + 2` tiles from the map edge so attackers can deploy.
pub fn outpost_layout(content: &Content, tier: &OutpostTier, seed: u64) -> BaseLayout {
    let mut rng = Rng::new(seed ^ ((tier.tier as u64) << 56));
    let margin = content.balance.deploy_clearance as i32 + 2;
    let lo = margin;
    let hi = BASE_SIZE - margin; // exclusive end for footprints
    let mut grid = Grid::new();
    let mut layout = BaseLayout::default();

    let core = content.core();
    let cs = core.size as i32;
    let centre = BASE_SIZE / 2;
    let cx = (centre - cs / 2 + rng.below(3) as i32 - 1).clamp(lo, hi - cs);
    let cy = (centre - cs / 2 + rng.below(3) as i32 - 1).clamp(lo, hi - cs);
    let core_level = tier.core_level.clamp(1, core.max_level);
    layout.buildings.push(PlacedBuilding {
        id: 1,
        def: core.id.clone(),
        level: core_level,
        x: cx as i16,
        y: cy as i16,
    });
    grid.mark(cx, cy, cs);
    let (ccx, ccy) = (cx * 2 + cs, cy * 2 + cs); // doubled centre

    // Expand the building list; place large buildings first.
    let mut todo: Vec<(&openspace_data::BuildingDef, u8)> = Vec::new();
    for (def_id, level, count) in &tier.buildings {
        let Some(def) = content.building(def_id) else {
            continue;
        };
        for _ in 0..*count {
            todo.push((def, (*level).clamp(1, def.max_level)));
        }
    }
    todo.sort_by(|a, b| b.0.size.cmp(&a.0.size).then_with(|| a.0.id.cmp(&b.0.id)));

    for (def, level) in todo {
        let s = def.size as i32;
        let mut cands: Vec<(i64, i32, i32)> = Vec::new();
        for y in lo..=(hi - s) {
            for x in lo..=(hi - s) {
                if grid.free_with_margin(x, y, s) {
                    let dx = (x * 2 + s - ccx) as i64;
                    let dy = (y * 2 + s - ccy) as i64;
                    cands.push((dx * dx + dy * dy, x, y));
                }
            }
        }
        if cands.is_empty() {
            continue;
        }
        cands.sort();
        let pick = cands[rng.below(cands.len().min(6) as u64) as usize];
        let (x, y) = (pick.1, pick.2);
        let id = layout.next_id();
        layout.buildings.push(PlacedBuilding {
            id,
            def: def.id.clone(),
            level,
            x: x as i16,
            y: y as i16,
        });
        grid.mark(x, y, s);
    }

    if tier.wall_level > 0
        && let Some(wall) = content
            .buildings
            .iter()
            .find(|b| b.kind == openspace_data::BuildingKind::Wall)
    {
        let level = tier.wall_level.clamp(1, wall.max_level);
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for b in &layout.buildings {
            let s = content.building(&b.def).map(|d| d.size as i32).unwrap_or(1);
            x0 = x0.min(b.x as i32);
            y0 = y0.min(b.y as i32);
            x1 = x1.max(b.x as i32 + s);
            y1 = y1.max(b.y as i32 + s);
        }
        // Ring one tile outside the bounding box, clipped to the allowed area.
        let (rx0, ry0, rx1, ry1) = (x0 - 1, y0 - 1, x1, y1);
        let mut ring: Vec<(i32, i32)> = Vec::new();
        for x in rx0..=rx1 {
            ring.push((x, ry0));
        }
        for y in (ry0 + 1)..=ry1 {
            ring.push((rx1, y));
        }
        for x in (rx0..rx1).rev() {
            ring.push((x, ry1));
        }
        for y in ((ry0 + 1)..ry1).rev() {
            ring.push((rx0, y));
        }
        // A few two-tile gaps.
        let n = ring.len() as u64;
        let gaps: Vec<u64> = (0..3).map(|_| rng.below(n)).collect();
        for (i, (x, y)) in ring.into_iter().enumerate() {
            let i = i as u64;
            if gaps.iter().any(|g| i == *g || i == (g + 1) % n) {
                continue;
            }
            if x < lo - 1 || y < lo - 1 || x > hi || y > hi {
                continue;
            }
            if layout
                .check_spot(content, &wall.id, x as i16, y as i16, None)
                .is_ok()
            {
                let id = layout.next_id();
                layout.buildings.push(PlacedBuilding {
                    id,
                    def: wall.id.clone(),
                    level,
                    x: x as i16,
                    y: y as i16,
                });
            }
        }
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use openspace_data::BuildingKind;
    use openspace_sim::layout::can_deploy_at;

    #[test]
    fn every_tier_valid_and_non_overlapping() {
        let c = Content::builtin();
        for tier in &c.outposts {
            for seed in 0..20u64 {
                let l = outpost_layout(&c, tier, seed);
                for b in &l.buildings {
                    l.check_spot(&c, &b.def, b.x, b.y, Some(b.id))
                        .unwrap_or_else(|e| panic!("tier {} seed {seed}: {e}", tier.tier));
                }
                // All requested buildings present.
                for (def, _, count) in &tier.buildings {
                    assert_eq!(l.count_of(def), *count, "tier {} {def}", tier.tier);
                }
                assert_eq!(l.core_level(&c), tier.core_level);
                let walls = l
                    .buildings
                    .iter()
                    .filter(|b| c.building(&b.def).unwrap().kind == BuildingKind::Wall)
                    .count();
                assert_eq!(walls > 0, tier.wall_level > 0, "tier {}", tier.tier);
                // Corners remain deployable.
                let rects: Vec<_> = l.rects(&c).map(|(_, a, b, cc, d)| (a, b, cc, d)).collect();
                for (px, py) in [(500, 500), (39_500, 500), (500, 39_500), (39_500, 39_500)] {
                    assert!(
                        can_deploy_at(px, py, c.balance.deploy_clearance, rects.iter().copied()),
                        "tier {} corner",
                        tier.tier
                    );
                }
            }
        }
    }

    #[test]
    fn deterministic() {
        let c = Content::builtin();
        for tier in &c.outposts {
            assert_eq!(outpost_layout(&c, tier, 42), outpost_layout(&c, tier, 42));
        }
        let t = &c.outposts[2];
        assert_ne!(outpost_layout(&c, t, 1), outpost_layout(&c, t, 2));
    }
}
