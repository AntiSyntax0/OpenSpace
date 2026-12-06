//! NPC raid planning: where and when to drop an army.

use openspace_data::{BASE_SIZE, BuildingKind, Content, TILE};
use openspace_sim::layout::can_deploy_at;
use openspace_sim::{ArmyEntry, BaseLayout, DeployCmd};

use crate::Rng;

const MAX_CMDS: usize = 600;
const WAVE: usize = 4;
const WAVE_TICKS: u32 = 3;

/// Build a deploy plan: drop the whole army along the map edge nearest to the
/// target's resource/defense buildings, heavy units first, in staggered waves
/// over the first ticks. Every point is valid per [`can_deploy_at`].
pub fn plan_raid(
    content: &Content,
    defender: &BaseLayout,
    army: &[ArmyEntry],
    seed: u64,
) -> Vec<DeployCmd> {
    let rects: Vec<(i32, i32, i32, i32)> = defender
        .rects(content)
        .map(|(_, a, b, c, d)| (a, b, c, d))
        .collect();
    let clear = content.balance.deploy_clearance;
    let max = BASE_SIZE * TILE;

    // Centroid of the juicy buildings (fall back to everything).
    let mut pts: Vec<(i64, i64)> = Vec::new();
    let mut all: Vec<(i64, i64)> = Vec::new();
    for b in &defender.buildings {
        let Some(d) = content.building(&b.def) else {
            continue;
        };
        let s = d.size as i64 * TILE as i64;
        let c = (
            b.x as i64 * TILE as i64 + s / 2,
            b.y as i64 * TILE as i64 + s / 2,
        );
        if d.kind != BuildingKind::Wall {
            all.push(c);
        }
        if d.kind.is_resource() || d.kind.is_defense() {
            pts.push(c);
        }
    }
    if pts.is_empty() {
        pts = all;
    }
    let (cx, cy) = if pts.is_empty() {
        ((max / 2) as i64, (max / 2) as i64)
    } else {
        (
            pts.iter().map(|p| p.0).sum::<i64>() / pts.len() as i64,
            pts.iter().map(|p| p.1).sum::<i64>() / pts.len() as i64,
        )
    };

    // Edges ordered by distance to the centroid: 0 left, 1 right, 2 top, 3 bottom.
    let mut edges = [
        (cx, 0u8),
        (max as i64 - cx, 1),
        (cy, 2),
        (max as i64 - cy, 3),
    ];
    edges.sort();
    let inset = 500;
    let step = 1500;
    let mut points: Vec<(i32, i32)> = Vec::new();
    for (_, e) in edges {
        let along = if e < 2 { cy } else { cx } as i32;
        let mut k = 0i32;
        while k < (max / step) {
            // 0, +1, -1, +2, -2, ... around the centroid projection.
            let off = if k % 2 == 0 { k / 2 } else { -(k / 2 + 1) } * step;
            let a = (along + off).clamp(inset, max - inset);
            let (px, py) = match e {
                0 => (inset, a),
                1 => (max - inset, a),
                2 => (a, inset),
                _ => (a, max - inset),
            };
            if can_deploy_at(px, py, clear, rects.iter().copied()) && !points.contains(&(px, py)) {
                points.push((px, py));
                if points.len() >= 8 {
                    break;
                }
            }
            k += 1;
        }
        if !points.is_empty() {
            break;
        }
    }
    if points.is_empty() {
        return Vec::new();
    }

    // Expand the army, heaviest first.
    let mut units: Vec<(&ArmyEntry, u32)> = army
        .iter()
        .filter(|e| e.count > 0)
        .map(|e| (e, content.unit(&e.unit).map(|u| u.housing).unwrap_or(1)))
        .collect();
    units.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| (&a.0.unit, a.0.level).cmp(&(&b.0.unit, b.0.level)))
    });
    let mut rng = Rng::new(seed ^ 0xDE9_10A);
    let mut cmds = Vec::new();
    'outer: for (e, _) in units {
        for _ in 0..e.count {
            if cmds.len() >= MAX_CMDS {
                break 'outer;
            }
            let i = cmds.len();
            let (px, py) = points[(i + rng.below(2) as usize) % points.len()];
            cmds.push(DeployCmd {
                tick: (i / WAVE) as u32 * WAVE_TICKS,
                unit: e.unit.clone(),
                level: e.level,
                x: px,
                y: py,
            });
        }
    }
    cmds
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outpost_layout;
    use openspace_sim::layout::starter_layout;

    fn army() -> Vec<ArmyEntry> {
        vec![
            ArmyEntry {
                unit: "trooper".into(),
                level: 1,
                count: 30,
            },
            ArmyEntry {
                unit: "siege_crawler".into(),
                level: 2,
                count: 3,
            },
            ArmyEntry {
                unit: "wasp_gunship".into(),
                level: 1,
                count: 4,
            },
        ]
    }

    fn check(c: &Content, l: &BaseLayout) {
        let plan = plan_raid(c, l, &army(), 5);
        assert_eq!(plan.len(), 37);
        let rects: Vec<_> = l.rects(c).map(|(_, a, b, cc, d)| (a, b, cc, d)).collect();
        for cmd in &plan {
            assert!(
                can_deploy_at(
                    cmd.x,
                    cmd.y,
                    c.balance.deploy_clearance,
                    rects.iter().copied()
                ),
                "{cmd:?}"
            );
        }
        // Staggered and sorted by tick; heaviest unit first.
        assert!(plan.windows(2).all(|w| w[0].tick <= w[1].tick));
        assert!(plan.last().unwrap().tick > 0);
        assert_eq!(plan[0].unit, "siege_crawler");
        assert_eq!(plan, plan_raid(c, l, &army(), 5));
    }

    #[test]
    fn deploy_points_valid() {
        let c = Content::builtin();
        check(&c, &starter_layout(&c));
        for t in &c.outposts {
            for seed in 0..5 {
                check(&c, &outpost_layout(&c, t, seed));
            }
        }
    }

    #[test]
    fn drops_on_nearest_edge() {
        let c = Content::builtin();
        // A base pushed to the west: attackers come in from the west edge.
        let mut l = starter_layout(&c);
        for b in l.buildings.iter_mut() {
            b.x -= 10;
        }
        let plan = plan_raid(&c, &l, &army(), 1);
        assert!(plan.iter().all(|p| p.x == 500), "{:?}", plan[0]);
    }
}
