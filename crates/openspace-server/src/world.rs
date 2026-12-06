//! Sectors, outposts and the background world tick.

use crate::args;
use crate::state::*;
use openspace_proto::{ChatChannel, ChatMessage, Event};
use rand::Rng;
use sqlx::Row;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const NAME_A: &[&str] = &[
    "Kestrel", "Vanta", "Orrin", "Zephyr", "Halcyon", "Tarsis", "Ember", "Lumen", "Cinder",
    "Auric", "Nyx", "Solace", "Thule", "Meridian", "Carrow", "Eidolon", "Galen", "Riven",
    "Obsidian", "Sable",
];
const NAME_B: &[&str] = &[
    "Reach", "Drift", "Expanse", "Belt", "Verge", "Cluster", "Narrows", "Shoals", "Span", "Hollow",
    "Rim", "Gate",
];

/// An original sci-fi sector name; `n` makes names unique.
pub fn sector_name(rng: &mut impl Rng, n: i64) -> String {
    let a = NAME_A[rng.random_range(0..NAME_A.len())];
    let b = NAME_B[rng.random_range(0..NAME_B.len())];
    format!("{a} {b} {}", n + 100)
}

pub async fn create_sector(state: &AppState) -> R<i64> {
    let n = state
        .db
        .count("SELECT COUNT(*) FROM sectors", args![])
        .await?;
    let name = sector_name(&mut rand::rng(), n);
    Ok(state
        .db
        .insert(
            "INSERT INTO sectors (name) VALUES ($1) RETURNING id",
            args![name],
        )
        .await?)
}

/// Pick a sector (most humans among those with a free slot) and a random
/// free slot, creating a sector if all are full. Caller holds `world_lock`.
pub async fn pick_slot(state: &AppState) -> R<(i64, u32)> {
    let slots = state.content.balance.sector_slots as i64;
    let rows = state
        .db
        .all("SELECT sector_id, slot, kind FROM bases", args![])
        .await?;
    let sectors = state
        .db
        .all("SELECT id FROM sectors ORDER BY id", args![])
        .await?;
    let mut used: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    let mut humans: BTreeMap<i64, i64> = BTreeMap::new();
    for r in &rows {
        used.entry(r.i("sector_id")).or_default().push(r.i("slot"));
        if r.i("kind") == 0 {
            *humans.entry(r.i("sector_id")).or_default() += 1;
        }
    }
    let mut best: Option<(i64, i64)> = None;
    for s in &sectors {
        let id = s.i("id");
        let n = used.get(&id).map(|v| v.len() as i64).unwrap_or(0);
        if n >= slots {
            continue;
        }
        let h = humans.get(&id).copied().unwrap_or(0);
        if best.is_none_or(|(_, bh)| h > bh) {
            best = Some((id, h));
        }
    }
    let sector = match best {
        Some((id, _)) => id,
        None => create_sector(state).await?,
    };
    let taken = used.get(&sector).cloned().unwrap_or_default();
    let free: Vec<i64> = (0..slots).filter(|s| !taken.contains(s)).collect();
    let slot = free[rand::rng().random_range(0..free.len())];
    Ok((sector, slot as u32))
}

pub async fn ensure_sectors(state: &AppState) -> R<()> {
    let _g = state.world_lock.lock().await;
    let have = state
        .db
        .count("SELECT COUNT(*) FROM sectors", args![])
        .await?;
    for _ in have..state.cfg.initial_sectors as i64 {
        create_sector(state).await?;
    }
    Ok(())
}

fn weighted_tier(state: &AppState, rng: &mut impl Rng) -> Option<u8> {
    let max = state.content.outposts.iter().map(|t| t.tier).max()?;
    // Weight (max + 1 - tier)^2: lower tiers are much more common.
    let weights: Vec<(u8, u32)> = state
        .content
        .outposts
        .iter()
        .map(|t| (t.tier, ((max + 1 - t.tier) as u32).pow(2)))
        .collect();
    let total: u32 = weights.iter().map(|w| w.1).sum();
    let mut roll = rng.random_range(0..total.max(1));
    for (t, w) in weights {
        if roll < w {
            return Some(t);
        }
        roll -= w;
    }
    None
}

/// Top up every sector to `npc.outposts_per_sector` outposts.
pub async fn ensure_outposts(state: &AppState) -> R<()> {
    if !state.cfg.npc.enabled {
        return Ok(());
    }
    let _g = state.world_lock.lock().await;
    let slots = state.content.balance.sector_slots as i64;
    let sectors = state
        .db
        .all("SELECT id FROM sectors ORDER BY id", args![])
        .await?;
    let rows = state
        .db
        .all("SELECT sector_id, slot, kind FROM bases", args![])
        .await?;
    for s in sectors {
        let sid = s.i("id");
        let mine: Vec<_> = rows.iter().filter(|r| r.i("sector_id") == sid).collect();
        let mut outposts = mine.iter().filter(|r| r.i("kind") == 2).count() as u32;
        let mut taken: Vec<i64> = mine.iter().map(|r| r.i("slot")).collect();
        while outposts < state.cfg.npc.outposts_per_sector && (taken.len() as i64) < slots {
            let free: Vec<i64> = (0..slots).filter(|x| !taken.contains(x)).collect();
            let (slot, tier, seed) = {
                let mut rng = rand::rng();
                (
                    free[rng.random_range(0..free.len())],
                    weighted_tier(state, &mut rng),
                    rng.random::<u64>() >> 1,
                )
            };
            let Some(tier) = tier else { return Ok(()) };
            let t = state
                .content
                .outpost_tier(tier)
                .expect("tier exists")
                .clone();
            let layout = openspace_npc::outpost_layout(&state.content, &t, seed);
            state
                .db
                .exec(
                    "INSERT INTO bases (sector_id, slot, kind, tier, owner_id, name, level, layout, seed) \
                     VALUES ($1, $2, 2, $3, 0, $4, $5, $6, $7)",
                    args![sid, slot, tier, t.name.clone(), t.recommended_level, serde_json::to_string(&layout)?, seed],
                )
                .await?;
            taken.push(slot);
            outposts += 1;
        }
    }
    Ok(())
}

/// Give a destroyed outpost a fresh layout (it stays hidden until `respawn_until`).
pub async fn respawn_outpost(state: &AppState, base: i64, tier: u8, now: i64) -> R<()> {
    let Some(t) = state.content.outpost_tier(tier) else {
        return Ok(());
    };
    let seed = rand::rng().random::<u64>() >> 1;
    let layout = openspace_npc::outpost_layout(&state.content, t, seed);
    let until = now + state.scaled(t.respawn_secs) as i64;
    state
        .db
        .exec(
            "UPDATE bases SET layout=$1, seed=$2, respawn_until=$3, locked_until=0 WHERE id=$4",
            args![serde_json::to_string(&layout)?, seed, until, base],
        )
        .await?;
    Ok(())
}

/// NPC world upkeep: outposts, the commander director (every
/// `npc.director_interval_secs`) and world events.
pub async fn tick_npcs(state: &Arc<AppState>) -> R<()> {
    ensure_outposts(state).await?;
    let n = now();
    let last = state.director_last.load(Ordering::Relaxed);
    if n - last >= state.cfg.npc.director_interval_secs as i64
        && state
            .director_last
            .compare_exchange(last, n, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        crate::npc::run_director(state, n).await?;
        tick_events(state, n).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// World events: the recurring Rift Incursion
// ---------------------------------------------------------------------------

/// Name of the special outpost spawned by the Rift Incursion.
pub const RIFT_NAME: &str = "Rift Bastion";

/// A running (or finished) world event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldEvent {
    pub id: i64,
    pub sector: i64,
    pub base: i64,
    pub started_at: i64,
    pub ends_at: i64,
}

impl WorldEvent {
    fn from(r: &crate::db::Row_) -> WorldEvent {
        WorldEvent {
            id: r.i("id"),
            sector: r.i("sector_id"),
            base: r.i("base_id"),
            started_at: r.i("started_at"),
            ends_at: r.i("ends_at"),
        }
    }
}

/// The active event whose bastion is `base`, if any.
pub async fn active_event_for_base(state: &AppState, base: i64) -> R<Option<WorldEvent>> {
    Ok(state
        .db
        .one(
            "SELECT id, sector_id, base_id, started_at, ends_at FROM world_events WHERE status=0 AND base_id=$1",
            args![base],
        )
        .await?
        .map(|r| WorldEvent::from(&r)))
}

/// The currently active event.
pub async fn active_event(state: &AppState) -> R<Option<WorldEvent>> {
    Ok(state
        .db
        .one(
            "SELECT id, sector_id, base_id, started_at, ends_at FROM world_events WHERE status=0 ORDER BY id DESC LIMIT 1",
            args![],
        )
        .await?
        .map(|r| WorldEvent::from(&r)))
}

async fn announce(state: &Arc<AppState>, text: String, now: i64) -> R<()> {
    state.broadcast(Event::WorldEvent { text: text.clone() });
    crate::game::store_and_send_chat(
        state,
        ChatMessage {
            channel: ChatChannel::Global,
            from: "Sector Command".into(),
            from_id: None,
            is_npc: true,
            text,
            at: now,
        },
        0,
    )
    .await
}

/// Start a Rift Incursion now: a Rift Bastion appears in a random sector
/// with a free slot. Returns `None` if no sector has room or there are no
/// outpost tiers. Does not check the schedule (see [`tick_events`]).
pub async fn spawn_world_event(state: &Arc<AppState>, now: i64) -> R<Option<WorldEvent>> {
    let c = &state.content;
    let levels: Vec<u32> = state
        .db
        .all(
            "SELECT level FROM players WHERE is_npc=0 AND banned=0 ORDER BY level",
            args![],
        )
        .await?
        .iter()
        .map(|r| r.i("level") as u32)
        .collect();
    let median = levels.get(levels.len() / 2).copied().unwrap_or(1);
    // High tier relative to the humans: recommended level up to median + 5,
    // but never below the third tier (or the best one available).
    let mut tiers: Vec<_> = c.outposts.iter().collect();
    tiers.sort_by_key(|t| t.tier);
    let Some(top) = tiers.last().map(|t| t.tier) else {
        return Ok(None);
    };
    let floor = 3.min(top);
    let tier = tiers
        .iter()
        .filter(|t| t.tier >= floor && t.recommended_level <= median + 5)
        .map(|t| t.tier)
        .max()
        .unwrap_or(floor);
    let t = c.outpost_tier(tier).expect("tier exists").clone();
    let seed = rand::rng().random::<u64>() >> 1;
    let layout = openspace_npc::outpost_layout(c, &t, seed);
    let slots = c.balance.sector_slots as i64;
    let (sector, slot, sector_name) = {
        let _w = state.world_lock.lock().await;
        let sectors = state
            .db
            .all("SELECT id, name FROM sectors ORDER BY id", args![])
            .await?;
        let used = state
            .db
            .all("SELECT sector_id, slot FROM bases", args![])
            .await?;
        let mut open: Vec<(i64, String, Vec<i64>)> = Vec::new();
        for s in &sectors {
            let taken: Vec<i64> = used
                .iter()
                .filter(|u| u.i("sector_id") == s.i("id"))
                .map(|u| u.i("slot"))
                .collect();
            let free: Vec<i64> = (0..slots).filter(|x| !taken.contains(x)).collect();
            if !free.is_empty() {
                open.push((s.i("id"), s.s("name"), free));
            }
        }
        if open.is_empty() {
            return Ok(None);
        }
        let mut rng = rand::rng();
        let (sid, name, free) = open.swap_remove(rng.random_range(0..open.len()));
        (sid, free[rng.random_range(0..free.len())], name)
    };
    let duration = state.cfg.events.duration_hours as i64 * 3600;
    let base = state
        .db
        .insert(
            "INSERT INTO bases (sector_id, slot, kind, tier, owner_id, name, level, layout, seed) \
             VALUES ($1, $2, 2, $3, 0, $4, $5, $6, $7) RETURNING id",
            args![
                sector,
                slot,
                tier,
                RIFT_NAME,
                t.recommended_level,
                serde_json::to_string(&layout)?,
                seed
            ],
        )
        .await?;
    let id = state
        .db
        .insert(
            "INSERT INTO world_events (kind, sector_id, base_id, started_at, ends_at, status) VALUES ('rift', $1, $2, $3, $4, 0) RETURNING id",
            args![sector, base, now, now + duration],
        )
        .await?;
    announce(
        state,
        format!(
            "Rift Incursion! A {RIFT_NAME} has torn open in {sector_name}. Destroy it within {} hours for {} bonus Aether Shards.",
            state.cfg.events.duration_hours, state.cfg.events.shards
        ),
        now,
    )
    .await?;
    Ok(Some(WorldEvent {
        id,
        sector,
        base,
        started_at: now,
        ends_at: now + duration,
    }))
}

/// Close an event, remove its bastion and announce the end.
async fn end_event(
    state: &Arc<AppState>,
    ev: &WorldEvent,
    status: i64,
    winner: i64,
    text: String,
    now: i64,
) -> R<()> {
    state
        .db
        .exec(
            "UPDATE world_events SET status=$1, winner_id=$2 WHERE id=$3",
            args![status, winner, ev.id],
        )
        .await?;
    state
        .db
        .exec("DELETE FROM bases WHERE id=$1 AND kind=2", args![ev.base])
        .await?;
    announce(state, text, now).await
}

/// The first player to destroy the Rift Bastion (3 stars) won: close the
/// event, tell everyone and give their alliance mates a smaller share.
pub async fn complete_event(
    state: &Arc<AppState>,
    ev: &WorldEvent,
    winner: &crate::model::Pl,
) -> R<()> {
    let text = format!(
        "{} destroyed the {RIFT_NAME}! The Rift Incursion is over.",
        winner.name
    );
    end_event(state, ev, 1, winner.id, text, now()).await?;
    if winner.alliance_id > 0 {
        let share = state.cfg.events.alliance_shards;
        let members: Vec<i64> = state
            .db
            .all(
                "SELECT id FROM players WHERE alliance_id=$1 AND id<>$2 AND is_npc=0",
                args![winner.alliance_id, winner.id],
            )
            .await?
            .iter()
            .map(|r| r.i("id"))
            .collect();
        let st = state.clone();
        let who = winner.name.clone();
        // Done in the background: the winner's lock is still held by the caller.
        tokio::spawn(async move {
            for m in members {
                let _g = st.lock(&[m]).await;
                let n = now();
                if let Ok(mut p) = st.load_settled(m, n).await {
                    p.shards += share;
                    if st.save_and_notify(&p, n).await.is_ok() {
                        st.push(
                            m,
                            Event::Notice(format!("{who} destroyed the {RIFT_NAME}: you receive {share} Aether Shards.")),
                        );
                    }
                }
            }
        });
    }
    Ok(())
}

/// Schedule and expire world events. Called by the director tick; `now` is a
/// parameter so tests can move time.
pub async fn tick_events(state: &Arc<AppState>, now: i64) -> R<()> {
    let cfg = &state.cfg.events;
    if !cfg.enabled {
        return Ok(());
    }
    if let Some(ev) = active_event(state).await? {
        if ev.ends_at <= now {
            let busy = state
                .db
                .one("SELECT locked_until FROM bases WHERE id=$1", args![ev.base])
                .await?
                .map(|r| r.i("locked_until") > now)
                .unwrap_or(false);
            if !busy {
                end_event(
                    state,
                    &ev,
                    2,
                    0,
                    format!("The Rift Incursion has ended: the {RIFT_NAME} collapsed back into the void."),
                    now,
                )
                .await?;
            }
        }
        return Ok(());
    }
    let last = state
        .db
        .one("SELECT MAX(started_at) AS m FROM world_events", args![])
        .await?
        .and_then(|r| r.0.try_get::<i64, _>("m").ok());
    match last {
        None => {
            // First run: the interval counts from now.
            state
                .db
                .exec(
                    "INSERT INTO world_events (kind, started_at, ends_at, status) VALUES ('baseline', $1, $1, 3)",
                    args![now],
                )
                .await?;
        }
        Some(l) if now - l >= cfg.interval_hours as i64 * 3600 => {
            spawn_world_event(state, now).await?;
        }
        _ => {}
    }
    Ok(())
}

/// One pass of the background loop.
pub async fn tick(state: &Arc<AppState>) -> R<()> {
    let now = now();
    // Players whose next queue item is due.
    let due = state
        .db
        .all(
            "SELECT id FROM players WHERE is_npc = 0 AND next_due > 0 AND next_due <= $1",
            args![now],
        )
        .await?;
    for r in due {
        let id = r.i("id");
        let _g = state.lock(&[id]).await;
        let pl = state.load_settled(id, now).await?;
        state.save_and_notify(&pl, now).await?;
    }
    crate::game::sweep_expired_battles(state, now).await?;
    tick_npcs(state).await?;
    Ok(())
}
