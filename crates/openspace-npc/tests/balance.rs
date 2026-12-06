//! Early-game balance guard rails: a new player's starting army must be able to
//! beat the lowest outpost tier. Run with `--nocapture` to print a probe table.
use openspace_data::Content;
use openspace_sim::{ArmyEntry, BattleSetup, simulate};

fn raid(c: &Content, tier: u8, army: Vec<ArmyEntry>) -> openspace_sim::BattleOutcome {
    let t = c.outpost_tier(tier).unwrap();
    let layout = openspace_npc::outpost_layout(c, t, 99);
    let cmds = openspace_npc::plan_raid(c, &layout, &army, 5);
    simulate(c, BattleSetup::new(c, 1, layout, vec![], army), &cmds, None)
}

#[test]
fn starter_army_beats_tier_one() {
    let c = Content::builtin();
    let o = raid(
        &c,
        1,
        vec![ArmyEntry {
            unit: "trooper".into(),
            level: 1,
            count: 12,
        }],
    );
    assert!(
        o.stars >= 1,
        "12 troopers should beat a tier-1 outpost: {o:?}"
    );
}

#[test]
fn probe_table() {
    let c = Content::builtin();
    for tier in 1..=3u8 {
        for n in [6u32, 10, 20] {
            let mut army = vec![ArmyEntry {
                unit: "trooper".into(),
                level: 1,
                count: n,
            }];
            if tier >= 2 {
                army.push(ArmyEntry {
                    unit: "breacher".into(),
                    level: 1,
                    count: n / 3,
                });
            }
            if tier >= 3 {
                army.push(ArmyEntry {
                    unit: "raider_buggy".into(),
                    level: 1,
                    count: n / 5,
                });
            }
            let o = raid(&c, tier, army);
            println!(
                "tier {tier} n={n}: {}% {} stars",
                o.destruction_pct, o.stars
            );
        }
    }
}
