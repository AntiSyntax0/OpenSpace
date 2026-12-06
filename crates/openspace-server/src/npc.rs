//! NPC commanders: the director that spawns and retires them, and the glue
//! that lets their brains (in `openspace-npc`) act through the same game
//! rules humans use.

use crate::args;
use crate::db::Row_;
use crate::game;
use crate::model::Pl;
use crate::state::*;
use openspace_data::Content;
use openspace_npc::{NpcAction, NpcView, Personality, QueueInfo, RaidTarget};
use openspace_proto::*;
use rand::Rng;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// What one director run did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirectorReport {
    pub spawned: u32,
    pub retired: u32,
    pub acted: u32,
    pub raids: u32,
}

/// Seconds a commander waits between two raids.
const RAID_COOLDOWN_SECS: i64 = 3600;

fn rand_seed() -> u64 {
    rand::rng().random::<u64>() >> 1
}

/// Human player levels (sorted ascending).
async fn human_levels(state: &AppState) -> R<Vec<u32>> {
    let rows = state
        .db
        .all(
            "SELECT level FROM players WHERE is_npc = 0 AND banned = 0 ORDER BY level",
            args![],
        )
        .await?;
    Ok(rows.iter().map(|r| r.i("level") as u32).collect())
}

/// Ids of the NPC alliances, creating missing ones up to `npc.alliances`.
pub async fn ensure_alliances(state: &AppState) -> R<Vec<i64>> {
    let _a = state.alliance_lock.lock().await;
    let mut ids: Vec<i64> = state
        .db
        .all(
            "SELECT id FROM alliances WHERE is_npc = 1 ORDER BY id",
            args![],
        )
        .await?
        .iter()
        .map(|r| r.i("id"))
        .collect();
    let mut tries = 0;
    while (ids.len() as u32) < state.cfg.npc.alliances && tries < 50 {
        tries += 1;
        let (name, tag) = openspace_npc::alliance_identity(rand_seed());
        let r = state
            .db
            .insert(
                "INSERT INTO alliances (name, tag, description, is_npc) VALUES ($1,$2,$3,1) RETURNING id",
                args![name, tag, "An automated faction of NPC commanders."],
            )
            .await;
        match r {
            Ok(id) => ids.push(id),
            Err(e)
                if e.as_database_error()
                    .is_some_and(|d| d.is_unique_violation()) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(ids)
}

async fn alliance_counts(state: &AppState, alliances: &[i64]) -> R<HashMap<i64, i64>> {
    let mut m = HashMap::new();
    for a in alliances {
        let n = state
            .db
            .count(
                "SELECT COUNT(*) FROM players WHERE alliance_id=$1",
                args![*a],
            )
            .await?;
        m.insert(*a, n);
    }
    Ok(m)
}

/// Create one commander in `sector` with a base grown to about `target_level`.
/// Returns its player id, or `None` if the sector has no room left.
pub async fn spawn_commander(
    state: &Arc<AppState>,
    sector: i64,
    target_level: u32,
    alliances: &[i64],
    counts: &mut HashMap<i64, i64>,
    now: i64,
) -> R<Option<i64>> {
    // Unique name.
    let mut name = String::new();
    for _ in 0..30 {
        let cand = openspace_npc::commander_name(rand_seed());
        let taken = state
            .db
            .count(
                "SELECT COUNT(*) FROM players WHERE name_key=$1",
                args![cand.to_lowercase()],
            )
            .await?;
        if taken == 0 {
            name = cand;
            break;
        }
    }
    if name.is_empty() {
        name = format!("Cmdr. Unit-{}", rand_seed() % 100_000);
    }
    let c = &state.content;
    let bal = &c.balance;
    let pid = state
        .db
        .insert(
            "INSERT INTO players (name, name_key, pass_hash, is_npc, level, shards, ferrite, helium3, plasma, last_settled, created_at) \
             VALUES ($1,$2,'!',1,1,0,$3,$4,$5,$6,$6) RETURNING id",
            args![
                &name,
                name.to_lowercase(),
                bal.starting_resources.ferrite,
                bal.starting_resources.helium3,
                bal.starting_resources.plasma,
                now
            ],
        )
        .await?;
    // Grow the base off the async threads.
    let grown = {
        let content = state.content.clone();
        let seed = rand_seed();
        tokio::task::spawn_blocking(move || {
            openspace_npc::catch_up(&content, pid, seed, target_level)
        })
        .await
        .map_err(|_| Fail(ApiError::Internal))?
    };
    let alliance = alliances
        .iter()
        .copied()
        .filter(|a| counts.get(a).copied().unwrap_or(0) < c.balance.alliance_max_members as i64)
        .min_by_key(|a| counts.get(a).copied().unwrap_or(0));
    let rank: i64 = match alliance {
        Some(a) if counts.get(&a).copied().unwrap_or(0) == 0 => 2,
        _ => 0,
    };
    let sql_base = "INSERT INTO bases (sector_id, slot, kind, owner_id, name, level, layout) VALUES ($1,$2,1,$3,$4,$5,$6) RETURNING id";
    let placed = {
        let _w = state.world_lock.lock().await;
        let taken: Vec<i64> = state
            .db
            .all("SELECT slot FROM bases WHERE sector_id=$1", args![sector])
            .await?
            .iter()
            .map(|r| r.i("slot"))
            .collect();
        let slots = bal.sector_slots as i64;
        let free: Vec<i64> = (0..slots).filter(|s| !taken.contains(s)).collect();
        if (free.len() as u32) <= state.cfg.npc.free_slots_reserved {
            None
        } else {
            let slot = free[rand::rng().random_range(0..free.len())];
            state
                .db
                .insert(
                    sql_base,
                    args![
                        sector,
                        slot,
                        pid,
                        &name,
                        grown.level,
                        serde_json::to_string(&grown.layout)?
                    ],
                )
                .await
                .ok()
        }
    };
    if placed.is_none() {
        state
            .db
            .exec("DELETE FROM players WHERE id=$1", args![pid])
            .await?;
        return Ok(None);
    }
    let (aid, joined) = match alliance {
        Some(a) => {
            *counts.entry(a).or_default() += 1;
            (a, now)
        }
        None => (0, 0),
    };
    state
        .db
        .exec(
            "UPDATE players SET level=$1, xp=$2, ferrite=$3, helium3=$4, plasma=$5, army=$6, unit_levels=$7, \
             last_settled=$8, alliance_id=$9, alliance_rank=$10, alliance_joined=$11 WHERE id=$12",
            args![
                grown.level,
                grown.xp,
                grown.res.ferrite,
                grown.res.helium3,
                grown.res.plasma,
                serde_json::to_string(&grown.army)?,
                serde_json::to_string(&grown.unit_levels)?,
                now,
                aid,
                if aid > 0 { rank } else { 0 },
                joined,
                pid
            ],
        )
        .await?;
    // Stagger the first visits a little.
    let first = now - rand::rng().random_range(0..600);
    state
        .db
        .exec(
            "INSERT INTO npc_meta (player_id, last_acted, last_raid) VALUES ($1,$2,0)",
            args![pid, first],
        )
        .await?;
    Ok(Some(pid))
}

/// Remove a commander from the world. Refuses (returns false) while it is
/// locked in a battle.
pub async fn retire_commander(state: &Arc<AppState>, pid: i64, now: i64) -> R<bool> {
    let _a = state.alliance_lock.lock().await;
    let _g = state.lock(&[pid]).await;
    let Some(base) = state
        .db
        .one(
            "SELECT id, locked_until FROM bases WHERE owner_id=$1 AND kind=1",
            args![pid],
        )
        .await?
    else {
        return Ok(false);
    };
    if base.i("locked_until") > now {
        return Ok(false);
    }
    if state
        .db
        .count(
            "SELECT COUNT(*) FROM battles WHERE status=0 AND (attacker_id=$1 OR defender_id=$1)",
            args![pid],
        )
        .await?
        > 0
    {
        return Ok(false);
    }
    if let Some(p) = state
        .db
        .one(
            "SELECT alliance_id, alliance_rank FROM players WHERE id=$1 AND is_npc=1",
            args![pid],
        )
        .await?
    {
        if p.i("alliance_id") > 0 && p.i("alliance_rank") == 2 {
            state
                .db
                .exec(
                    "UPDATE players SET alliance_rank=2 WHERE id = (SELECT id FROM players WHERE alliance_id=$1 AND id<>$2 ORDER BY alliance_joined ASC, id ASC LIMIT 1)",
                    args![p.i("alliance_id"), pid],
                )
                .await?;
        }
    } else {
        return Ok(false);
    }
    state
        .db
        .exec("DELETE FROM bases WHERE owner_id=$1 AND kind=1", args![pid])
        .await?;
    state
        .db
        .exec("DELETE FROM players WHERE id=$1 AND is_npc=1", args![pid])
        .await?;
    state
        .db
        .exec("DELETE FROM npc_meta WHERE player_id=$1", args![pid])
        .await?;
    Ok(true)
}

fn queue_info(c: &Content, pl: &Pl) -> QueueInfo {
    let mut q = QueueInfo::default();
    for item in &pl.queue {
        match &item.kind {
            QueueKind::Build { building, .. } => {
                q.busy_buildings.push(*building);
                q.builds += 1;
            }
            QueueKind::Research { .. } => q.researching = true,
            QueueKind::Train { unit, count } => {
                if let Some(u) = c.unit(unit) {
                    let i = usize::from(u.domain == openspace_data::Domain::Air);
                    q.training_housing[i] += u.housing * count;
                    q.training_items[i] += 1;
                }
            }
        }
    }
    q
}

/// Bases a commander may raid: humans (not shielded, not locked, in its
/// level band, below the daily raid limit) in its sector, and outposts.
async fn raid_targets(state: &AppState, pl: &Pl, now: i64) -> R<Vec<RaidTarget>> {
    let band = state.content.balance.pvp_level_band as i64;
    let (lo, hi) = ((pl.level as i64 - band).max(1), pl.level as i64 + band);
    let mut out = Vec::new();
    let max_raids = state.cfg.npc.max_raids_per_human_per_day as i64;
    if max_raids > 0 {
        let humans = state
            .db
            .all(
                "SELECT b.id AS bid, p.id AS pid, p.level FROM bases b JOIN players p ON p.id=b.owner_id \
                 WHERE b.kind=0 AND b.sector_id=$1 AND p.banned=0 AND p.shield_until<=$2 AND b.locked_until<=$2 \
                 AND p.level>=$3 AND p.level<=$4 ORDER BY b.id LIMIT 12",
                args![pl.sector, now, lo, hi],
            )
            .await?;
        for h in humans {
            if raids_on(state, h.i("pid"), now).await? < max_raids {
                out.push(RaidTarget {
                    base: h.i("bid"),
                    level: h.i("level") as u32,
                    outpost: false,
                });
            }
        }
    }
    let outposts = state
        .db
        .all(
            "SELECT id, level FROM bases WHERE kind=2 AND sector_id=$1 AND respawn_until<=$2 AND locked_until<=$2 \
             AND level>=$3 AND level<=$4 AND id NOT IN (SELECT base_id FROM world_events WHERE status=0) LIMIT 12",
            args![pl.sector, now, lo, hi],
        )
        .await?;
    for o in outposts {
        out.push(RaidTarget {
            base: o.i("id"),
            level: o.i("level") as u32,
            outpost: true,
        });
    }
    Ok(out)
}

/// NPC raids on a human in the last 24 hours.
async fn raids_on(state: &AppState, human: i64, now: i64) -> R<i64> {
    Ok(state
        .db
        .count(
            "SELECT COUNT(*) FROM battles bt JOIN players a ON a.id = bt.attacker_id \
             WHERE a.is_npc=1 AND bt.defender_id=$1 AND bt.started_at > $2",
            args![human, now - 24 * 3600],
        )
        .await?)
}

/// Raid base `target` with commander `npc`, through the same attack and
/// battle-resolution code humans use. Returns the battle id, or `None` when
/// the raid is not allowed or not possible (shield, lock, level band, no army,
/// per-day limit on humans).
pub async fn raid(
    state: &Arc<AppState>,
    npc: i64,
    target: BaseId,
    now: i64,
) -> R<Option<BattleId>> {
    let Some(b) = state
        .db
        .one(
            "SELECT kind, owner_id, level FROM bases WHERE id=$1",
            args![target],
        )
        .await?
    else {
        return Ok(None);
    };
    if b.i("kind") == 0 {
        let human = b.i("owner_id");
        let max = state.cfg.npc.max_raids_per_human_per_day as i64;
        if max == 0 || raids_on(state, human, now).await? >= max {
            return Ok(None);
        }
    } else if b.i("kind") == 1
        || crate::world::active_event_for_base(state, target)
            .await?
            .is_some()
    {
        // Commanders do not raid each other or the world-event bastion.
        return Ok(None);
    }
    let start = match game::start_attack(state, npc, target).await {
        Ok(Response::AttackStarted(a)) => a,
        Ok(_) => return Ok(None),
        Err(e) => {
            tracing::debug!("npc {npc} cannot raid {target}: {:?}", e.0);
            return Ok(None);
        }
    };
    let plan = openspace_npc::plan_raid(
        &state.content,
        &start.setup.defender_layout,
        &start.setup.attacker_army,
        start.setup.seed,
    );
    if let Err(e) = game::finish_attack_with(state, npc, start.battle, plan, None, None).await {
        tracing::warn!("npc raid battle {} failed: {:?}", start.battle, e.0);
        return Ok(None);
    }
    state
        .db
        .exec(
            "UPDATE npc_meta SET last_raid=$1 WHERE player_id=$2",
            args![now, npc],
        )
        .await?;
    Ok(Some(start.battle))
}

/// Let one commander take its turn: settle, think, act (same rules as humans).
/// Returns the base it wants to raid, if any (already executed when `Some`).
pub async fn act(
    state: &Arc<AppState>,
    id: i64,
    now: i64,
    level_cap: u32,
    last_raid: i64,
) -> R<Option<BattleId>> {
    let cfg = &state.cfg.npc;
    let c = state.content.clone();
    let mut raid_target = None;
    {
        let _g = state.lock(&[id]).await;
        let mut pl = match state.load_settled(id, now).await {
            Ok(p) if p.is_npc => p,
            _ => return Ok(None),
        };
        let p = Personality::for_id(id);
        let seed = rand_seed();
        if pl.level < level_cap {
            // One-off salvage so Core 1 commanders can afford their first plasma.
            let short = openspace_npc::needs_plasma_bootstrap(&c, &pl.layout, &pl.res);
            pl.res.plasma += short;
        }
        let targets = if now - last_raid >= RAID_COOLDOWN_SECS
            && openspace_npc::wants_raid(p, cfg.commander_aggression_pct, seed)
        {
            raid_targets(state, &pl, now).await?
        } else {
            Vec::new()
        };
        let actions = {
            let view = NpcView {
                layout: &pl.layout,
                res: pl.res,
                level: pl.level,
                army: &pl.army,
                unit_levels: &pl.unit_levels,
                queue: queue_info(&c, &pl),
                now,
                seed,
                level_cap,
                raid_targets: &targets,
            };
            openspace_npc::decide(&c, &view, p, cfg.actions_per_tick.max(1) as usize)
        };
        for a in &actions {
            let r = match a {
                NpcAction::Place { def, x, y } => {
                    game::apply_place(state, &mut pl, now, def, *x, *y)
                }
                NpcAction::Upgrade { building } => {
                    game::apply_upgrade(state, &mut pl, now, *building)
                }
                NpcAction::Train { unit, count } => {
                    game::apply_train(state, &mut pl, now, unit, *count)
                }
                NpcAction::Research { unit } => game::apply_research(state, &mut pl, now, unit),
                NpcAction::Raid { target } => {
                    raid_target = Some(*target);
                    Ok(())
                }
            };
            if let Err(e) = r {
                tracing::debug!("npc {id} action {a:?} rejected: {:?}", e.0);
            }
            // Zero-length items (walls) complete right away.
            pl.settle(&c, now, state.cfg.shards.level_up);
        }
        state.save_pl(&pl).await?;
    }
    match raid_target {
        Some(t) => raid(state, id, t, now).await,
        None => Ok(None),
    }
}

async fn maybe_chat(state: &Arc<AppState>, now: i64) -> R<()> {
    let every = state.cfg.npc.chat_interval_secs as i64;
    let last = state.npc_chat_last.load(Ordering::Relaxed);
    // An interval of 0 means "every run" (used by tests); otherwise only now and then.
    if now - last < every || (every > 0 && rand::rng().random_range(0..100) >= 40) {
        return Ok(());
    }
    if state
        .npc_chat_last
        .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return Ok(());
    }
    let Some(r) = state
        .db
        .one(
            "SELECT id, name FROM players WHERE is_npc=1 ORDER BY RANDOM() LIMIT 1",
            args![],
        )
        .await?
    else {
        return Ok(());
    };
    let text = openspace_npc::chat_line(rand_seed());
    game::store_and_send_chat(
        state,
        ChatMessage {
            channel: ChatChannel::Global,
            from: r.s("name"),
            from_id: Some(r.i("id")),
            is_npc: true,
            text: text.to_string(),
            at: now,
        },
        0,
    )
    .await
}

fn median(levels: &[u32]) -> u32 {
    if levels.is_empty() {
        0
    } else {
        levels[levels.len() / 2]
    }
}

/// One director run: spawn or retire commanders per sector, then let a batch
/// of them play. Expose it so tests (and admins) can run it on demand.
pub async fn run_director(state: &Arc<AppState>, now: i64) -> R<DirectorReport> {
    // Serialize director runs (background ticker vs. explicit calls) so they
    // can never double-spawn or double-retire commanders.
    static DIRECTOR_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = DIRECTOR_LOCK.lock().await;
    let cfg = &state.cfg.npc;
    let mut rep = DirectorReport::default();
    if !cfg.enabled {
        return Ok(rep);
    }
    let levels = human_levels(state).await?;
    let med = median(&levels);
    let level_cap = (levels.last().copied().unwrap_or(0) + 3).max(6);
    let sectors = state
        .db
        .all("SELECT id FROM sectors ORDER BY id", args![])
        .await?;
    let rows: Vec<Row_> = state
        .db
        .all(
            "SELECT b.id AS bid, b.sector_id, b.kind, b.owner_id, b.locked_until, COALESCE(p.level,0) AS plevel \
             FROM bases b LEFT JOIN players p ON p.id=b.owner_id",
            args![],
        )
        .await?;
    let slots = state.content.balance.sector_slots as i64;
    let mut alliances: Option<(Vec<i64>, HashMap<i64, i64>)> = None;
    for s in &sectors {
        let sid = s.i("id");
        let mine: Vec<&Row_> = rows.iter().filter(|r| r.i("sector_id") == sid).collect();
        let humans = mine.iter().filter(|r| r.i("kind") == 0).count() as i64;
        let mut npcs: Vec<&Row_> = mine.iter().copied().filter(|r| r.i("kind") == 1).collect();
        let others = mine.len() as i64 - npcs.len() as i64;
        let by_density = (cfg.target_density as i64 - humans).max(0);
        let by_free = (slots - cfg.free_slots_reserved as i64 - others).max(0);
        let desired = by_density.min(by_free);
        let have = npcs.len() as i64;
        if have > desired {
            // Retire the lowest-value (lowest level, then newest) commander not in a battle.
            npcs.sort_by_key(|r| (r.i("plevel"), std::cmp::Reverse(r.i("bid"))));
            for cand in npcs {
                if cand.i("locked_until") > now {
                    continue;
                }
                if retire_commander(state, cand.i("owner_id"), now).await? {
                    rep.retired += 1;
                    break;
                }
            }
        } else if have < desired {
            if alliances.is_none() {
                let ids = ensure_alliances(state).await?;
                let counts = alliance_counts(state, &ids).await?;
                alliances = Some((ids, counts));
            }
            let (ids, counts) = alliances.as_mut().expect("set above");
            let n = (desired - have).min(cfg.spawn_per_sector_tick as i64);
            for _ in 0..n {
                let target = if levels.is_empty() {
                    rand::rng().random_range(1..=5)
                } else {
                    (med as i64 + rand::rng().random_range(-3..=3)).max(1) as u32
                };
                match spawn_commander(state, sid, target, ids, counts, now).await? {
                    Some(_) => rep.spawned += 1,
                    None => break,
                }
            }
        }
    }
    // Let a bounded, round-robin batch of commanders play.
    let batch = state
        .db
        .all(
            "SELECT player_id, last_raid FROM npc_meta ORDER BY last_acted ASC, player_id ASC LIMIT $1",
            args![cfg.batch_size as i64],
        )
        .await?;
    for m in batch {
        let id = m.i("player_id");
        state
            .db
            .exec(
                "UPDATE npc_meta SET last_acted=$1 WHERE player_id=$2",
                args![now, id],
            )
            .await?;
        match act(state, id, now, level_cap, m.i("last_raid")).await {
            Ok(r) => {
                rep.acted += 1;
                if r.is_some() {
                    rep.raids += 1;
                }
            }
            Err(e) => tracing::warn!("npc {id} turn failed: {:?}", e.0),
        }
    }
    maybe_chat(state, now).await?;
    Ok(rep)
}
