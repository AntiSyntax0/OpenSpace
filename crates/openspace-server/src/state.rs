//! Shared server state: config, content, database, locks, live connections,
//! and loading/saving/viewing of player records.

use crate::args;
use crate::config::ServerConfig;
use crate::db::{Db, Row_};
use crate::model::Pl;
use openspace_data::{Content, Resources};
use openspace_proto::*;
use openspace_sim::econ;
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::Instant;
use tokio::sync::{OwnedMutexGuard, mpsc};

/// An error that carries the API error to send to the client.
#[derive(Debug)]
pub struct Fail(pub ApiError);

impl From<ApiError> for Fail {
    fn from(e: ApiError) -> Self {
        Fail(e)
    }
}
impl From<sqlx::Error> for Fail {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!("database error: {e}");
        Fail(ApiError::Internal)
    }
}
impl From<serde_json::Error> for Fail {
    fn from(e: serde_json::Error) -> Self {
        tracing::error!("json error: {e}");
        Fail(ApiError::Internal)
    }
}

pub type R<T> = Result<T, Fail>;

pub fn invalid<T>(msg: &str) -> R<T> {
    Err(Fail(ApiError::Invalid(msg.to_string())))
}

static CLOCK_OFFSET: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Jump the server clock forward (simulation / load-test hook: lets tests let
/// many game hours pass in seconds). Never goes backwards.
pub fn advance_clock(secs: i64) {
    CLOCK_OFFSET.fetch_add(secs.max(0), Ordering::Relaxed);
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + CLOCK_OFFSET.load(Ordering::Relaxed)
}

pub struct Conn {
    pub player: i64,
    pub tx: mpsc::UnboundedSender<ServerMsg>,
}

pub struct AppState {
    pub cfg: ServerConfig,
    pub content: Arc<Content>,
    pub db: Db,
    locks: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
    pub conns: Mutex<HashMap<u64, Conn>>,
    pub chat_last: Mutex<HashMap<i64, Instant>>,
    pub ip_counts: Mutex<HashMap<IpAddr, u32>>,
    /// Serialises alliance membership changes.
    pub alliance_lock: tokio::sync::Mutex<()>,
    /// Serialises sector/slot allocation.
    pub world_lock: tokio::sync::Mutex<()>,
    /// Unix time of the last NPC director run (0 = never).
    pub director_last: AtomicI64,
    /// Unix time of the last NPC chat line.
    pub npc_chat_last: AtomicI64,
    next_queue: AtomicI64,
    next_conn: AtomicU64,
}

pub const PLAYER_SQL: &str = "SELECT p.id, p.name, p.is_npc, p.level, p.xp, p.shards, p.ferrite, p.helium3, p.plasma, \
     p.last_settled, p.shield_until, p.queue, p.army, p.unit_levels, p.garrison, p.alliance_id, p.alliance_rank, \
     p.last_daily, p.battles_unseen, b.id AS base_id, b.sector_id, b.slot, b.layout \
     FROM players p JOIN bases b ON b.owner_id = p.id";

impl AppState {
    pub fn new(cfg: ServerConfig, content: Content, db: Db) -> Arc<AppState> {
        Arc::new(AppState {
            cfg,
            content: Arc::new(content),
            db,
            locks: Mutex::new(HashMap::new()),
            conns: Mutex::new(HashMap::new()),
            chat_last: Mutex::new(HashMap::new()),
            ip_counts: Mutex::new(HashMap::new()),
            alliance_lock: tokio::sync::Mutex::new(()),
            world_lock: tokio::sync::Mutex::new(()),
            director_last: AtomicI64::new(now()),
            npc_chat_last: AtomicI64::new(now()),
            next_queue: AtomicI64::new(now() * 1000),
            next_conn: AtomicU64::new(1),
        })
    }

    pub fn new_queue_id(&self) -> i64 {
        self.next_queue.fetch_add(1, Ordering::Relaxed)
    }
    pub fn new_conn_id(&self) -> u64 {
        self.next_conn.fetch_add(1, Ordering::Relaxed)
    }

    /// Lock the given keys (player ids; negative = outpost base ids) in a
    /// global order so concurrent multi-party operations cannot deadlock.
    pub async fn lock(&self, keys: &[i64]) -> Vec<OwnedMutexGuard<()>> {
        let mut keys = keys.to_vec();
        keys.sort_unstable();
        keys.dedup();
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let m = self.locks.lock().unwrap().entry(k).or_default().clone();
            out.push(m.lock_owned().await);
        }
        out
    }

    pub fn scaled(&self, secs: u64) -> u64 {
        econ::scaled_secs(secs, self.cfg.time_scale_pct)
    }

    // -- connections / events ------------------------------------------------

    pub fn push(&self, player: i64, ev: Event) {
        let conns = self.conns.lock().unwrap();
        for c in conns.values().filter(|c| c.player == player) {
            let _ = c.tx.send(ServerMsg::Event(ev.clone()));
        }
    }

    /// Send an event to every online connection.
    pub fn broadcast(&self, ev: Event) {
        for c in self.conns.lock().unwrap().values() {
            let _ = c.tx.send(ServerMsg::Event(ev.clone()));
        }
    }

    pub fn is_online(&self, player: i64) -> bool {
        self.conns
            .lock()
            .unwrap()
            .values()
            .any(|c| c.player == player)
    }

    pub fn online_players(&self) -> Vec<i64> {
        let mut v: Vec<i64> = self
            .conns
            .lock()
            .unwrap()
            .values()
            .map(|c| c.player)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    // -- player persistence ----------------------------------------------------

    fn pl_from_row(r: &Row_) -> R<Pl> {
        Ok(Pl {
            id: r.i("id"),
            name: r.s("name"),
            is_npc: r.b("is_npc"),
            level: r.i("level") as u32,
            xp: r.i("xp") as u64,
            shards: r.i("shards") as u64,
            res: Resources::new(
                r.i("ferrite") as u64,
                r.i("helium3") as u64,
                r.i("plasma") as u64,
            ),
            last_settled: r.i("last_settled"),
            shield_until: r.i("shield_until"),
            queue: serde_json::from_str(&r.s("queue"))?,
            army: serde_json::from_str(&r.s("army"))?,
            unit_levels: serde_json::from_str::<BTreeMap<String, u8>>(&r.s("unit_levels"))?,
            garrison: serde_json::from_str(&r.s("garrison"))?,
            alliance_id: r.i("alliance_id"),
            alliance_rank: r.i("alliance_rank"),
            last_daily: r.i("last_daily"),
            battles_unseen: r.i("battles_unseen") as u32,
            base_id: r.i("base_id"),
            sector: r.i("sector_id"),
            slot: r.i("slot") as u32,
            layout: serde_json::from_str(&r.s("layout"))?,
        })
    }

    pub async fn load_pl(&self, id: i64) -> R<Pl> {
        let sql = format!("{PLAYER_SQL} WHERE p.id = $1");
        let row = self
            .db
            .one(&sql, args![id])
            .await?
            .ok_or(Fail(ApiError::NotFound))?;
        Self::pl_from_row(&row)
    }

    /// Load a player and bring them up to date. The caller must hold the player's lock.
    pub async fn load_settled(&self, id: i64, now: i64) -> R<Pl> {
        let mut pl = self.load_pl(id).await?;
        pl.settle(&self.content, now, self.cfg.shards.level_up);
        Ok(pl)
    }

    pub async fn save_pl(&self, pl: &Pl) -> R<()> {
        self.db
            .exec(
                "UPDATE players SET level=$1, xp=$2, shards=$3, ferrite=$4, helium3=$5, plasma=$6, last_settled=$7, \
                 next_due=$8, shield_until=$9, queue=$10, army=$11, unit_levels=$12, garrison=$13, \
                 last_daily=$14, battles_unseen=$15 WHERE id=$16",
                args![
                    pl.level,
                    pl.xp,
                    pl.shards,
                    pl.res.ferrite,
                    pl.res.helium3,
                    pl.res.plasma,
                    pl.last_settled,
                    pl.next_due(),
                    pl.shield_until,
                    serde_json::to_string(&pl.queue)?,
                    serde_json::to_string(&pl.army)?,
                    serde_json::to_string(&pl.unit_levels)?,
                    serde_json::to_string(&pl.garrison)?,
                    pl.last_daily,
                    pl.battles_unseen,
                    pl.id
                ],
            )
            .await?;
        self.db
            .exec(
                "UPDATE bases SET layout=$1 WHERE id=$2",
                args![serde_json::to_string(&pl.layout)?, pl.base_id],
            )
            .await?;
        Ok(())
    }

    pub async fn alliance_badge(&self, alliance_id: i64, rank: i64) -> R<Option<AllianceBadge>> {
        if alliance_id == 0 {
            return Ok(None);
        }
        let row = self
            .db
            .one(
                "SELECT id, name, tag FROM alliances WHERE id=$1",
                args![alliance_id],
            )
            .await?;
        Ok(row.map(|r| AllianceBadge {
            id: r.i("id"),
            name: r.s("name"),
            tag: r.s("tag"),
            rank: rank_from_i(rank),
        }))
    }

    pub async fn view(&self, pl: &Pl, now: i64) -> R<PlayerView> {
        let stats = pl.stats(&self.content);
        Ok(PlayerView {
            id: pl.id,
            name: pl.name.clone(),
            is_npc: pl.is_npc,
            level: pl.level,
            xp: pl.xp,
            shards: pl.shards,
            resources: pl.res,
            capacity: stats.capacity,
            production_per_hour: stats.production_per_hour,
            base_id: pl.base_id,
            sector: pl.sector,
            slot: pl.slot,
            layout: pl.layout.clone(),
            queues: pl.queue.clone(),
            builders: stats.builders.max(1),
            army: pl.army.clone(),
            army_capacity: stats.army_capacity(),
            unit_levels: pl
                .unit_levels
                .iter()
                .map(|(k, v)| (k.clone(), *v))
                .collect(),
            garrison: pl.garrison.clone(),
            shield_until: pl.shield_until,
            alliance: self
                .alliance_badge(pl.alliance_id, pl.alliance_rank)
                .await?,
            server_time: now,
            daily_available: now - pl.last_daily >= DAILY_SECS,
            battles_unseen: pl.battles_unseen,
        })
    }

    /// Save, then push a `PlayerUpdated` event to the player's connections.
    pub async fn save_and_notify(&self, pl: &Pl, now: i64) -> R<()> {
        self.save_pl(pl).await?;
        if self.is_online(pl.id) {
            let v = self.view(pl, now).await?;
            self.push(pl.id, Event::PlayerUpdated(Box::new(v)));
        }
        Ok(())
    }
}

pub const DAILY_SECS: i64 = 20 * 3600;

pub fn rank_to_i(r: AllianceRank) -> i64 {
    match r {
        AllianceRank::Member => 0,
        AllianceRank::Officer => 1,
        AllianceRank::Leader => 2,
    }
}

pub fn rank_from_i(i: i64) -> AllianceRank {
    match i {
        2 => AllianceRank::Leader,
        1 => AllianceRank::Officer,
        _ => AllianceRank::Member,
    }
}
