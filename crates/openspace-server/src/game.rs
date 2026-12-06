//! Request handlers: the game rules behind every protocol `Request`.

use crate::args;
use crate::db::Row_;
use crate::model::*;
use crate::state::*;
use crate::world;
use openspace_data::{BuildingKind, Content, ResourceKind, Resources};
use openspace_proto::*;
use openspace_sim::econ;
use openspace_sim::{ArmyEntry, BaseLayout, BattleSetup};
use rand::Rng;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

/// Per-connection session context.
pub struct Ctx {
    pub conn_id: u64,
    pub hello: bool,
    pub player: Option<i64>,
    pub tx: UnboundedSender<ServerMsg>,
}

impl Ctx {
    fn me(&self) -> Result<i64, Fail> {
        self.player.ok_or(Fail(ApiError::NotAuthenticated))
    }
}

const MAX_COMMANDS: usize = 5000;

fn placement(e: openspace_sim::PlacementError) -> Fail {
    Fail(ApiError::Invalid(e.to_string()))
}

pub async fn handle(
    state: &Arc<AppState>,
    ctx: &mut Ctx,
    req: Request,
) -> Result<Response, ApiError> {
    dispatch(state, ctx, req).await.map_err(|f| f.0)
}

async fn dispatch(state: &Arc<AppState>, ctx: &mut Ctx, req: Request) -> R<Response> {
    use Request::*;
    match req {
        Hello { protocol, client } => {
            if protocol != PROTOCOL_VERSION {
                return Err(ApiError::ProtocolMismatch {
                    server: PROTOCOL_VERSION,
                }
                .into());
            }
            tracing::debug!("hello from {client}");
            ctx.hello = true;
            Ok(Response::Welcome(server_info(state).await?))
        }
        GetContent => {
            if !ctx.hello {
                return Err(ApiError::NotAuthenticated.into());
            }
            Ok(Response::Content(Box::new((*state.content).clone())))
        }
        Register { username, password } => register(state, ctx, username, password).await,
        Login { username, password } => login(state, ctx, username, password).await,
        Resume { token } => resume(state, ctx, token).await,
        Logout => {
            if let Some(p) = ctx.player.take() {
                state.conns.lock().unwrap().remove(&ctx.conn_id);
                let _ = state
                    .db
                    .exec("DELETE FROM sessions WHERE player_id=$1", args![p])
                    .await;
            }
            Ok(Response::Ok)
        }
        other => {
            let me = ctx.me()?;
            authed(state, me, other).await
        }
    }
}

async fn authed(state: &Arc<AppState>, me: i64, req: Request) -> R<Response> {
    use Request::*;
    match req {
        GetPlayer => {
            let _g = state.lock(&[me]).await;
            let n = now();
            let pl = state.load_settled(me, n).await?;
            state.save_pl(&pl).await?;
            Ok(Response::Player(Box::new(state.view(&pl, n).await?)))
        }
        Place { def, x, y } => place(state, me, def, x, y).await,
        Upgrade { building } => upgrade(state, me, building).await,
        Move { building, x, y } => {
            mutate(state, me, |st, pl, _| {
                let b = pl
                    .layout
                    .get(building)
                    .ok_or(Fail(ApiError::NotFound))?
                    .clone();
                pl.layout
                    .check_spot(&st.content, &b.def, x, y, Some(building))
                    .map_err(placement)?;
                let b = pl.layout.get_mut(building).expect("exists");
                b.x = x;
                b.y = y;
                Ok(())
            })
            .await
        }
        Demolish { building } => {
            mutate(state, me, |st, pl, _| {
                let b = pl.layout.get(building).ok_or(Fail(ApiError::NotFound))?;
                if st
                    .content
                    .building(&b.def)
                    .is_some_and(|d| d.kind == BuildingKind::Core)
                {
                    return invalid("the Command Core cannot be demolished");
                }
                if building_in_queue(pl, building) {
                    return invalid("building is under construction");
                }
                pl.layout.buildings.retain(|b| b.id != building);
                Ok(())
            })
            .await
        }
        Train { unit, count } => train(state, me, unit, count).await,
        Research { unit } => research(state, me, unit).await,
        SpeedUp { item } => speed_up(state, me, item).await,
        Cancel { item } => cancel(state, me, item).await,
        ClaimDaily => {
            mutate(state, me, |st, pl, n| {
                if n - pl.last_daily < DAILY_SECS {
                    return invalid("daily bonus already claimed");
                }
                pl.last_daily = n;
                pl.shards += st.cfg.shards.daily_login;
                Ok(())
            })
            .await
        }
        ListSectors => list_sectors(state).await,
        GetSector { sector } => get_sector(state, me, sector).await,
        Relocate { sector } => relocate(state, me, sector).await,
        Scout { base } => scout(state, me, base).await,
        StartAttack { base } => start_attack(state, me, base).await,
        FinishAttack {
            battle,
            commands,
            end_tick,
            client_hash,
        } => finish_attack(state, me, battle, commands, end_tick, client_hash).await,
        ListBattles => list_battles(state, me).await,
        GetReplay { battle } => get_replay(state, me, battle).await,
        ListAlliances => Ok(Response::Alliances(alliance_summaries(state, None).await?)),
        GetAlliance { alliance } => get_alliance(state, alliance).await,
        CreateAlliance {
            name,
            tag,
            description,
        } => create_alliance(state, me, name, tag, description).await,
        JoinAlliance { alliance } => join_alliance(state, me, alliance).await,
        LeaveAlliance => leave_alliance(state, me).await,
        KickMember { player } => kick_member(state, me, player).await,
        SetRank { player, rank } => set_rank(state, me, player, rank).await,
        Reinforce {
            player,
            unit,
            count,
        } => reinforce(state, me, player, unit, count).await,
        Chat { channel, text } => chat(state, me, channel, text).await,
        ChatHistory { channel } => chat_history(state, me, channel).await,
        Leaderboard { kind } => leaderboard(state, kind).await,
        Hello { .. } | GetContent | Register { .. } | Login { .. } | Resume { .. } | Logout => {
            unreachable!("handled earlier")
        }
    }
}

/// Lock, settle, run `f`, settle again (completing zero-length items), save, notify.
async fn mutate<F>(state: &Arc<AppState>, me: i64, f: F) -> R<Response>
where
    F: FnOnce(&AppState, &mut Pl, i64) -> R<()>,
{
    let _g = state.lock(&[me]).await;
    let n = now();
    let mut pl = state.load_settled(me, n).await?;
    f(state, &mut pl, n)?;
    pl.settle(&state.content, n, state.cfg.shards.level_up);
    state.save_and_notify(&pl, n).await?;
    Ok(Response::Ok)
}

pub async fn server_info(state: &AppState) -> R<ServerInfo> {
    let total = state
        .db
        .count("SELECT COUNT(*) FROM players WHERE is_npc = 0", args![])
        .await?;
    Ok(ServerInfo {
        name: state.cfg.name.clone(),
        motd: state.cfg.motd.clone(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        protocol: PROTOCOL_VERSION,
        content_fingerprint: state.content.fingerprint(),
        time_scale_pct: state.cfg.time_scale_pct,
        players_online: state.online_players().len() as u32,
        players_total: total as u32,
        open_registration: state.cfg.open_registration,
    })
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

fn hash_password(password: &str) -> Result<String, Fail> {
    use argon2::password_hash::{PasswordHasher, SaltString};
    let bytes: [u8; 16] = rand::random();
    let salt = SaltString::encode_b64(&bytes).map_err(|_| Fail(ApiError::Internal))?;
    argon2::Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| {
            tracing::error!("hash error: {e}");
            Fail(ApiError::Internal)
        })
}

fn verify_password(password: &str, hash: &str) -> bool {
    use argon2::password_hash::{PasswordHash, PasswordVerifier};
    PasswordHash::new(hash).is_ok_and(|h| {
        argon2::Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

fn require_hello(ctx: &Ctx) -> R<()> {
    if ctx.hello {
        Ok(())
    } else {
        Err(ApiError::NotAuthenticated.into())
    }
}

async fn register(
    state: &Arc<AppState>,
    ctx: &mut Ctx,
    username: String,
    password: String,
) -> R<Response> {
    require_hello(ctx)?;
    if !state.cfg.open_registration {
        return Err(ApiError::Forbidden.into());
    }
    if !valid_name(&username, 3, 20) {
        return invalid("name must be 3-20 letters, digits, spaces, '_' or '-'");
    }
    if password.len() < 6 || password.len() > 128 {
        return invalid("password must be 6-128 characters");
    }
    let key = username.to_lowercase();
    if state
        .db
        .count(
            "SELECT COUNT(*) FROM players WHERE name_key=$1",
            args![&key],
        )
        .await?
        > 0
    {
        return Err(ApiError::NameTaken.into());
    }
    let hash = tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|_| Fail(ApiError::Internal))??;
    let n = now();
    let c = &state.content;
    let _w = state.world_lock.lock().await;
    let (sector, slot) = world::pick_slot(state).await?;
    let bal = &c.balance;
    let pid = state
        .db
        .insert(
            "INSERT INTO players (name, name_key, pass_hash, level, shards, ferrite, helium3, plasma, last_settled, shield_until, created_at) \
             VALUES ($1,$2,$3,1,$4,$5,$6,$7,$8,$9,$10) RETURNING id",
            args![
                &username,
                &key,
                hash,
                bal.starting_shards,
                bal.starting_resources.ferrite,
                bal.starting_resources.helium3,
                bal.starting_resources.plasma,
                n,
                n + bal.newbie_shield_secs as i64,
                n
            ],
        )
        .await
        .map_err(|e| {
            if e.as_database_error().is_some_and(|d| d.is_unique_violation()) { Fail(ApiError::NameTaken) } else { e.into() }
        })?;
    let layout = openspace_sim::layout::starter_layout(c);
    let base = state
        .db
        .insert(
            "INSERT INTO bases (sector_id, slot, kind, owner_id, name, level, layout) VALUES ($1,$2,0,$3,$4,1,$5) RETURNING id",
            args![sector, slot, pid, &username, serde_json::to_string(&layout)?],
        )
        .await;
    if let Err(e) = base {
        let _ = state
            .db
            .exec("DELETE FROM players WHERE id=$1", args![pid])
            .await;
        return Err(e.into());
    }
    drop(_w);
    begin_session(state, ctx, pid).await
}

async fn login(
    state: &Arc<AppState>,
    ctx: &mut Ctx,
    username: String,
    password: String,
) -> R<Response> {
    require_hello(ctx)?;
    let row = state
        .db
        .one(
            "SELECT id, pass_hash, banned, is_npc FROM players WHERE name_key=$1",
            args![username.to_lowercase()],
        )
        .await?;
    let Some(row) = row else {
        // Spend comparable time so unknown names are not distinguishable.
        let _ = tokio::task::spawn_blocking(move || {
            verify_password(
                &password,
                "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$c29tZWhhc2g",
            )
        })
        .await;
        return Err(ApiError::BadCredentials.into());
    };
    let hash = row.s("pass_hash");
    let ok = tokio::task::spawn_blocking(move || verify_password(&password, &hash))
        .await
        .unwrap_or(false);
    if !ok || row.b("is_npc") {
        return Err(ApiError::BadCredentials.into());
    }
    if row.b("banned") {
        return Err(ApiError::Forbidden.into());
    }
    begin_session(state, ctx, row.i("id")).await
}

async fn resume(state: &Arc<AppState>, ctx: &mut Ctx, token: String) -> R<Response> {
    require_hello(ctx)?;
    let row = state
        .db
        .one("SELECT s.player_id, p.banned FROM sessions s JOIN players p ON p.id = s.player_id WHERE s.token=$1", args![&token])
        .await?;
    let Some(row) = row else {
        return Err(ApiError::BadCredentials.into());
    };
    if row.b("banned") {
        return Err(ApiError::Forbidden.into());
    }
    let pid = row.i("player_id");
    attach(state, ctx, pid).await?;
    let _g = state.lock(&[pid]).await;
    let n = now();
    let pl = state.load_settled(pid, n).await?;
    state.save_pl(&pl).await?;
    Ok(Response::Authed {
        token,
        player: Box::new(state.view(&pl, n).await?),
    })
}

async fn attach(state: &Arc<AppState>, ctx: &mut Ctx, pid: i64) -> R<()> {
    ctx.player = Some(pid);
    state.conns.lock().unwrap().insert(
        ctx.conn_id,
        Conn {
            player: pid,
            tx: ctx.tx.clone(),
        },
    );
    Ok(())
}

async fn begin_session(state: &Arc<AppState>, ctx: &mut Ctx, pid: i64) -> R<Response> {
    let token: String = rand::rng()
        .sample_iter(rand::distr::Alphanumeric)
        .take(40)
        .map(char::from)
        .collect();
    let n = now();
    state
        .db
        .exec(
            "INSERT INTO sessions (token, player_id, created_at) VALUES ($1,$2,$3)",
            args![&token, pid, n],
        )
        .await?;
    attach(state, ctx, pid).await?;
    let _g = state.lock(&[pid]).await;
    let pl = state.load_settled(pid, n).await?;
    state.save_pl(&pl).await?;
    Ok(Response::Authed {
        token,
        player: Box::new(state.view(&pl, n).await?),
    })
}

// ---------------------------------------------------------------------------
// Building, training, research
// ---------------------------------------------------------------------------

fn building_in_queue(pl: &Pl, building: u32) -> bool {
    pl.queue
        .iter()
        .any(|q| matches!(&q.kind, QueueKind::Build { building: b, .. } if *b == building))
}

fn check_builders(st: &AppState, pl: &Pl) -> R<()> {
    let busy = pl
        .queue
        .iter()
        .filter(|q| matches!(q.kind, QueueKind::Build { .. }))
        .count() as u32;
    if busy >= pl.stats(&st.content).builders.max(1) {
        Err(ApiError::BuildersBusy.into())
    } else {
        Ok(())
    }
}

fn pay(pl: &mut Pl, cost: &Resources) -> R<()> {
    pl.res = pl
        .res
        .checked_sub(cost)
        .ok_or(Fail(ApiError::InsufficientResources))?;
    Ok(())
}

async fn place(state: &Arc<AppState>, me: i64, def: String, x: i16, y: i16) -> R<Response> {
    mutate(state, me, move |st, pl, n| {
        apply_place(st, pl, n, &def, x, y)
    })
    .await
}

/// Start constructing a new building. Shared by human requests and NPC commanders.
pub fn apply_place(st: &AppState, pl: &mut Pl, n: i64, def: &str, x: i16, y: i16) -> R<()> {
    let d = st
        .content
        .building(def)
        .ok_or_else(|| Fail(ApiError::Invalid("unknown building".into())))?;
    pl.layout
        .check_new(&st.content, def, x, y)
        .map_err(placement)?;
    check_builders(st, pl)?;
    let s = d.stats(1);
    pay(pl, &s.cost)?;
    let id = pl.layout.next_id();
    pl.layout.buildings.push(openspace_sim::PlacedBuilding {
        id,
        def: def.to_string(),
        level: 0,
        x,
        y,
    });
    pl.queue.push(QueueItem {
        id: st.new_queue_id(),
        kind: QueueKind::Build {
            building: id,
            level: 1,
        },
        started_at: n,
        finish_at: n + st.scaled(s.build_secs) as i64,
    });
    Ok(())
}

async fn upgrade(state: &Arc<AppState>, me: i64, building: u32) -> R<Response> {
    mutate(state, me, move |st, pl, n| {
        apply_upgrade(st, pl, n, building)
    })
    .await
}

/// Start upgrading a building. Shared by human requests and NPC commanders.
pub fn apply_upgrade(st: &AppState, pl: &mut Pl, n: i64, building: u32) -> R<()> {
    if building_in_queue(pl, building) {
        return invalid("building is already under construction");
    }
    let target = pl
        .layout
        .check_upgrade(&st.content, building)
        .map_err(placement)?;
    check_builders(st, pl)?;
    let def = &pl.layout.get(building).expect("checked").def;
    let s = *st.content.building(def).expect("checked").stats(target);
    pay(pl, &s.cost)?;
    pl.queue.push(QueueItem {
        id: st.new_queue_id(),
        kind: QueueKind::Build {
            building,
            level: target,
        },
        started_at: n,
        finish_at: n + st.scaled(s.build_secs) as i64,
    });
    Ok(())
}

async fn train(state: &Arc<AppState>, me: i64, unit: String, count: u32) -> R<Response> {
    mutate(state, me, move |st, pl, n| {
        apply_train(st, pl, n, &unit, count)
    })
    .await
}

/// Queue unit training. Shared by human requests and NPC commanders.
pub fn apply_train(st: &AppState, pl: &mut Pl, n: i64, unit: &str, count: u32) -> R<()> {
    let u = st
        .content
        .unit(unit)
        .ok_or_else(|| Fail(ApiError::Invalid("unknown unit".into())))?;
    if count == 0 || count > 10_000 {
        return invalid("bad unit count");
    }
    let stats = pl.stats(&st.content);
    let fl = stats.factory_level(u.domain);
    if fl == 0 || fl < u.factory_required {
        return invalid("requires a more advanced factory");
    }
    let queued: u32 = pl
        .queue
        .iter()
        .filter_map(|q| match &q.kind {
            QueueKind::Train { unit, count } => st
                .content
                .unit(unit)
                .filter(|d| d.domain == u.domain)
                .map(|d| d.housing * count),
            _ => None,
        })
        .sum();
    let used = housing_used(&st.content, &pl.army, u.domain) + queued;
    if used + u.housing * count > stats.housing_for(u.domain) {
        return Err(ApiError::NoHousing.into());
    }
    let level = pl.unit_level(unit);
    let s = u.stats(level);
    pay(pl, &s.train_cost.mul(count as u64))?;
    // Each domain's factories train one item after another.
    let start = pl
        .queue
        .iter()
        .filter(|q| matches!(&q.kind, QueueKind::Train { unit, .. } if st.content.unit(unit).is_some_and(|d| d.domain == u.domain)))
        .map(|q| q.finish_at)
        .max()
        .unwrap_or(n)
        .max(n);
    let secs = st.scaled(s.train_secs.saturating_mul(count as u64)) as i64;
    pl.queue.push(QueueItem {
        id: st.new_queue_id(),
        kind: QueueKind::Train {
            unit: unit.to_string(),
            count,
        },
        started_at: start,
        finish_at: start + secs,
    });
    Ok(())
}

async fn research(state: &Arc<AppState>, me: i64, unit: String) -> R<Response> {
    mutate(state, me, move |st, pl, n| apply_research(st, pl, n, &unit)).await
}

/// Start researching the next level of a unit. Shared by humans and NPC commanders.
pub fn apply_research(st: &AppState, pl: &mut Pl, n: i64, unit: &str) -> R<()> {
    let u = st
        .content
        .unit(unit)
        .ok_or_else(|| Fail(ApiError::Invalid("unknown unit".into())))?;
    let next = pl.unit_level(unit) + 1;
    if next > u.max_level {
        return invalid("already at max level");
    }
    if pl
        .queue
        .iter()
        .any(|q| matches!(q.kind, QueueKind::Research { .. }))
    {
        return invalid("research already in progress");
    }
    let s = u.stats(next);
    let lab = pl.stats(&st.content).lab_level;
    if lab == 0 || lab < s.lab_required {
        return invalid("requires a more advanced Research Lab");
    }
    pay(pl, &s.research_cost)?;
    pl.queue.push(QueueItem {
        id: st.new_queue_id(),
        kind: QueueKind::Research {
            unit: unit.to_string(),
            level: next,
        },
        started_at: n,
        finish_at: n + st.scaled(s.research_secs) as i64,
    });
    Ok(())
}

async fn speed_up(state: &Arc<AppState>, me: i64, item: QueueId) -> R<Response> {
    mutate(state, me, move |st, pl, n| {
        let i = pl
            .queue
            .iter()
            .position(|q| q.id == item)
            .ok_or(Fail(ApiError::NotFound))?;
        let remaining = (pl.queue[i].finish_at - n).max(0) as u64;
        let cost = econ::shards_to_skip(remaining, st.content.balance.secs_per_shard);
        if pl.shards < cost {
            return Err(ApiError::InsufficientShards.into());
        }
        pl.shards -= cost;
        pl.queue[i].finish_at = n;
        Ok(())
    })
    .await
}

async fn cancel(state: &Arc<AppState>, me: i64, item: QueueId) -> R<Response> {
    mutate(state, me, move |st, pl, n| {
        let i = pl
            .queue
            .iter()
            .position(|q| q.id == item)
            .ok_or(Fail(ApiError::NotFound))?;
        let q = pl.queue.remove(i);
        let c: &Content = &st.content;
        let cost = match &q.kind {
            QueueKind::Build { building, level } => {
                let b = pl.layout.get(*building).ok_or(Fail(ApiError::NotFound))?;
                let cost = c
                    .building(&b.def)
                    .map(|d| d.stats(*level).cost)
                    .unwrap_or_default();
                if b.level == 0 {
                    pl.layout.buildings.retain(|b| b.id != *building);
                }
                cost
            }
            QueueKind::Train { unit, count } => {
                // Later items of the same domain move up by the freed time.
                let dom = c.unit(unit).map(|u| u.domain);
                let freed = q.finish_at - q.started_at.max(n);
                for o in pl.queue.iter_mut() {
                    if let QueueKind::Train { unit: ou, .. } = &o.kind
                        && c.unit(ou).map(|u| u.domain) == dom
                        && o.started_at >= q.finish_at
                    {
                        o.started_at -= freed;
                        o.finish_at -= freed;
                    }
                }
                c.unit(unit)
                    .map(|u| u.stats(pl.unit_level(unit)).train_cost.mul(*count as u64))
                    .unwrap_or_default()
            }
            QueueKind::Research { unit, level } => c
                .unit(unit)
                .map(|u| u.stats(*level).research_cost)
                .unwrap_or_default(),
        };
        pl.res = pl.res.add(&cost.scale(1, 2));
        Ok(())
    })
    .await
}

// ---------------------------------------------------------------------------
// Sectors and bases
// ---------------------------------------------------------------------------

const BASE_SQL: &str = "SELECT b.id AS bid, b.sector_id, b.slot, b.kind, b.tier, b.owner_id, b.name AS bname, b.level AS blevel, \
     b.layout AS blayout, b.locked_until, b.respawn_until, COALESCE(p.name,'') AS pname, COALESCE(p.level,0) AS plevel, \
     COALESCE(p.shield_until,0) AS pshield, COALESCE(a.tag,'') AS atag \
     FROM bases b LEFT JOIN players p ON p.id = b.owner_id LEFT JOIN alliances a ON a.id = p.alliance_id";

struct BaseRow {
    id: i64,
    slot: i64,
    kind: BaseKind,
    owner: i64,
    name: String,
    level: u32,
    layout_json: String,
    locked_until: i64,
    respawn_until: i64,
    shield_until: i64,
    tag: String,
}

impl BaseRow {
    fn from(r: &Row_) -> BaseRow {
        let kind = match r.i("kind") {
            0 => BaseKind::Player,
            1 => BaseKind::NpcCommander,
            _ => BaseKind::Outpost {
                tier: r.i("tier") as u8,
            },
        };
        let outpost = matches!(kind, BaseKind::Outpost { .. });
        BaseRow {
            id: r.i("bid"),
            slot: r.i("slot"),
            kind,
            owner: r.i("owner_id"),
            name: if outpost { r.s("bname") } else { r.s("pname") },
            level: if outpost {
                r.i("blevel")
            } else {
                r.i("plevel")
            } as u32,
            layout_json: r.s("blayout"),
            locked_until: r.i("locked_until"),
            respawn_until: r.i("respawn_until"),
            shield_until: if outpost { 0 } else { r.i("pshield") },
            tag: r.s("atag"),
        }
    }

    fn hidden(&self, now: i64) -> bool {
        self.respawn_until > now
    }

    fn attackable(&self, viewer: i64, viewer_level: u32, band: u32, now: i64) -> bool {
        if self.hidden(now) {
            return false;
        }
        match self.kind {
            BaseKind::Outpost { .. } => true,
            _ => {
                self.owner != viewer
                    && self.shield_until <= now
                    && self.locked_until <= now
                    && self.level.abs_diff(viewer_level) <= band
            }
        }
    }

    fn summary(&self, viewer: i64, viewer_level: u32, band: u32, now: i64) -> BaseSummary {
        BaseSummary {
            base: self.id,
            kind: self.kind,
            owner: (self.owner > 0).then_some(self.owner),
            name: self.name.clone(),
            level: self.level,
            alliance_tag: (!self.tag.is_empty()).then(|| self.tag.clone()),
            shield_until: self.shield_until,
            attackable: self.attackable(viewer, viewer_level, band, now),
        }
    }
}

async fn base_row(state: &AppState, id: i64) -> R<BaseRow> {
    let sql = format!("{BASE_SQL} WHERE b.id = $1");
    state
        .db
        .one(&sql, args![id])
        .await?
        .map(|r| BaseRow::from(&r))
        .ok_or(Fail(ApiError::NotFound))
}

async fn player_level(state: &AppState, id: i64) -> R<u32> {
    let r = state
        .db
        .one("SELECT level FROM players WHERE id=$1", args![id])
        .await?
        .ok_or(Fail(ApiError::NotFound))?;
    Ok(r.i("level") as u32)
}

async fn list_sectors(state: &Arc<AppState>) -> R<Response> {
    let sectors = state
        .db
        .all("SELECT id, name FROM sectors ORDER BY id", args![])
        .await?;
    let bases = state
        .db
        .all("SELECT sector_id, kind FROM bases", args![])
        .await?;
    let slots = state.content.balance.sector_slots;
    let out = sectors
        .iter()
        .map(|s| {
            let id = s.i("id");
            let (mut players, mut npcs, mut outposts) = (0u32, 0u32, 0u32);
            for b in bases.iter().filter(|b| b.i("sector_id") == id) {
                match b.i("kind") {
                    0 => players += 1,
                    1 => npcs += 1,
                    _ => outposts += 1,
                }
            }
            SectorInfo {
                id,
                name: s.s("name"),
                players,
                npcs,
                outposts,
                free_slots: slots.saturating_sub(players + npcs + outposts),
            }
        })
        .collect();
    Ok(Response::Sectors(out))
}

async fn get_sector(state: &Arc<AppState>, me: i64, sector: SectorId) -> R<Response> {
    let s = state
        .db
        .one("SELECT id, name FROM sectors WHERE id=$1", args![sector])
        .await?
        .ok_or(Fail(ApiError::NotFound))?;
    let level = player_level(state, me).await?;
    let n = now();
    let sql = format!("{BASE_SQL} WHERE b.sector_id = $1");
    let rows = state.db.all(&sql, args![sector]).await?;
    let band = state.content.balance.pvp_level_band;
    let mut slots: Vec<SectorSlot> = (0..state.content.balance.sector_slots)
        .map(|slot| SectorSlot { slot, base: None })
        .collect();
    for r in rows {
        let b = BaseRow::from(&r);
        if b.hidden(n) {
            continue;
        }
        if let Some(sl) = slots.get_mut(b.slot as usize) {
            sl.base = Some(b.summary(me, level, band, n));
        }
    }
    Ok(Response::Sector(SectorView {
        id: s.i("id"),
        name: s.s("name"),
        slots,
    }))
}

async fn relocate(state: &Arc<AppState>, me: i64, sector: SectorId) -> R<Response> {
    state
        .db
        .one("SELECT id FROM sectors WHERE id=$1", args![sector])
        .await?
        .ok_or(Fail(ApiError::NotFound))?;
    let _w = state.world_lock.lock().await;
    let slots = state.content.balance.sector_slots as i64;
    let taken: Vec<i64> = state
        .db
        .all("SELECT slot FROM bases WHERE sector_id=$1", args![sector])
        .await?
        .iter()
        .map(|r| r.i("slot"))
        .collect();
    let free: Vec<i64> = (0..slots).filter(|s| !taken.contains(s)).collect();
    if free.is_empty() {
        return invalid("sector is full");
    }
    let slot = free[rand::rng().random_range(0..free.len())];
    let _g = state.lock(&[me]).await;
    let n = now();
    let mut pl = state.load_settled(me, n).await?;
    if pl.sector == sector {
        return invalid("already in that sector");
    }
    let locked = state
        .db
        .one(
            "SELECT locked_until FROM bases WHERE id=$1",
            args![pl.base_id],
        )
        .await?
        .map(|r| r.i("locked_until"))
        .unwrap_or(0);
    if locked > n {
        return Err(ApiError::TargetBusy.into());
    }
    pay(&mut pl, &state.content.balance.relocate_cost)?;
    state
        .db
        .exec(
            "UPDATE bases SET sector_id=$1, slot=$2 WHERE id=$3",
            args![sector, slot, pl.base_id],
        )
        .await?;
    pl.sector = sector;
    pl.slot = slot as u32;
    state.save_and_notify(&pl, n).await?;
    Ok(Response::Ok)
}

async fn scout(state: &Arc<AppState>, me: i64, base: BaseId) -> R<Response> {
    let b = base_row(state, base).await?;
    let n = now();
    if b.hidden(n) {
        return Err(ApiError::NotFound.into());
    }
    let level = player_level(state, me).await?;
    let summary = b.summary(me, level, state.content.balance.pvp_level_band, n);
    let c = &state.content;
    let (layout, lootable, garrison_size) = match b.kind {
        BaseKind::Outpost { tier } => {
            let t = c.outpost_tier(tier).ok_or(Fail(ApiError::NotFound))?;
            (
                serde_json::from_str::<BaseLayout>(&b.layout_json)?,
                t.loot,
                0,
            )
        }
        _ => {
            let _g = state.lock(&[b.owner]).await;
            let pl = state.load_settled(b.owner, n).await?;
            state.save_pl(&pl).await?;
            let loot = econ::lootable(c, &pl.res, &pl.stats(c));
            let g = pl.garrison.iter().map(|e| e.count).sum();
            (pl.layout.clone(), loot, g)
        }
    };
    Ok(Response::Scout(ScoutView {
        summary,
        layout,
        lootable,
        garrison_size,
    }))
}

// ---------------------------------------------------------------------------
// Attacks
// ---------------------------------------------------------------------------

fn finished_layout(l: &BaseLayout) -> BaseLayout {
    BaseLayout {
        buildings: l
            .buildings
            .iter()
            .filter(|b| b.level > 0)
            .cloned()
            .collect(),
    }
}

pub async fn start_attack(state: &Arc<AppState>, me: i64, base: BaseId) -> R<Response> {
    let c = state.content.clone();
    let pre = base_row(state, base).await?;
    let mut keys = vec![me];
    keys.push(if pre.owner > 0 { pre.owner } else { -base });
    let _g = state.lock(&keys).await;
    let n = now();
    let b = base_row(state, base).await?;
    if b.hidden(n) {
        return Err(ApiError::NotFound.into());
    }
    if b.owner == me {
        return Err(ApiError::Forbidden.into());
    }
    let mut atk = state.load_settled(me, n).await?;
    let pvp = !matches!(b.kind, BaseKind::Outpost { .. });
    if b.locked_until > n {
        return Err(ApiError::TargetBusy.into());
    }
    if pvp {
        if b.shield_until > n {
            return Err(ApiError::Shielded.into());
        }
        if b.level.abs_diff(atk.level) > c.balance.pvp_level_band {
            return Err(ApiError::OutOfRange.into());
        }
    }
    if atk.army.is_empty() {
        return invalid("you have no units at home");
    }
    let (layout, garrison, lootable) = if pvp {
        let def = state.load_settled(b.owner, n).await?;
        let loot = econ::lootable(&c, &def.res, &def.stats(&c));
        state.save_pl(&def).await?;
        (finished_layout(&def.layout), def.garrison.clone(), loot)
    } else {
        let BaseKind::Outpost { tier } = b.kind else {
            unreachable!()
        };
        (
            serde_json::from_str(&b.layout_json)?,
            vec![],
            c.outpost_tier(tier).map(|t| t.loot).unwrap_or_default(),
        )
    };
    let seed: u64 = rand::rng().random();
    let setup = BattleSetup::new(&c, seed, layout, garrison, atk.army.clone());
    let expires = n + c.balance.battle_secs as i64 + 60;
    let battle = state
        .db
        .insert(
            "INSERT INTO battles (attacker_id, attacker_name, base_id, defender_id, defender_name, started_at, expires_at, setup, lootable) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id",
            args![
                me,
                &atk.name,
                base,
                b.owner,
                &b.name,
                n,
                expires,
                serde_json::to_string(&setup)?,
                serde_json::to_string(&lootable)?
            ],
        )
        .await?;
    state
        .db
        .exec(
            "UPDATE bases SET locked_until=$1 WHERE id=$2",
            args![expires, base],
        )
        .await?;
    atk.army.clear();
    if b.kind == BaseKind::Player {
        atk.shield_until = 0;
    }
    state.save_and_notify(&atk, n).await?;
    let target = b.summary(me, atk.level, c.balance.pvp_level_band, n);
    Ok(Response::AttackStarted(Box::new(AttackStart {
        battle,
        target,
        setup,
        lootable,
        expires_at: expires,
    })))
}

struct BattleRow {
    id: i64,
    attacker_id: i64,
    attacker_name: String,
    base_id: i64,
    defender_id: i64,
    defender_name: String,
    expires_at: i64,
    status: i64,
    setup: String,
    lootable: String,
    commands: String,
    end_tick: i64,
    at: i64,
    stars: i64,
    destruction_pct: i64,
    loot: String,
}

impl BattleRow {
    fn from(r: &Row_) -> BattleRow {
        BattleRow {
            id: r.i("id"),
            attacker_id: r.i("attacker_id"),
            attacker_name: r.s("attacker_name"),
            base_id: r.i("base_id"),
            defender_id: r.i("defender_id"),
            defender_name: r.s("defender_name"),
            expires_at: r.i("expires_at"),
            status: r.i("status"),
            setup: r.s("setup"),
            lootable: r.s("lootable"),
            commands: r.s("commands"),
            end_tick: r.i("end_tick"),
            at: r.i("at"),
            stars: r.i("stars"),
            destruction_pct: r.i("destruction_pct"),
            loot: r.s("loot"),
        }
    }
    fn lock_keys(&self) -> Vec<i64> {
        vec![
            self.attacker_id,
            if self.defender_id > 0 {
                self.defender_id
            } else {
                -self.base_id
            },
        ]
    }
    fn summary(&self, viewer: i64) -> BattleSummary {
        BattleSummary {
            battle: self.id,
            at: self.at,
            attacker: self.attacker_name.clone(),
            attacker_id: Some(self.attacker_id),
            defender: self.defender_name.clone(),
            defender_id: (self.defender_id > 0).then_some(self.defender_id),
            stars: self.stars as u8,
            destruction_pct: self.destruction_pct as u8,
            loot: serde_json::from_str(&self.loot).unwrap_or_default(),
            outgoing: self.attacker_id == viewer,
        }
    }
}

async fn battle_row(state: &AppState, id: i64) -> R<BattleRow> {
    state
        .db
        .one("SELECT * FROM battles WHERE id=$1", args![id])
        .await?
        .map(|r| BattleRow::from(&r))
        .ok_or(Fail(ApiError::NotFound))
}

/// Return the army of a pending battle that nobody finished.
async fn abort_battle(state: &AppState, id: i64, n: i64) -> R<()> {
    let pre = battle_row(state, id).await?;
    let _g = state.lock(&pre.lock_keys()).await;
    let b = battle_row(state, id).await?;
    if b.status != 0 {
        return Ok(());
    }
    let setup: BattleSetup = serde_json::from_str(&b.setup)?;
    let mut atk = state.load_settled(b.attacker_id, n).await?;
    merge_army(&mut atk.army, &setup.attacker_army);
    state.save_and_notify(&atk, n).await?;
    state
        .db
        .exec(
            "UPDATE bases SET locked_until=0 WHERE id=$1",
            args![b.base_id],
        )
        .await?;
    state
        .db
        .exec(
            "UPDATE battles SET status=2, at=$1 WHERE id=$2",
            args![n, id],
        )
        .await?;
    Ok(())
}

pub async fn sweep_expired_battles(state: &AppState, n: i64) -> R<()> {
    for r in state
        .db
        .all(
            "SELECT id FROM battles WHERE status=0 AND expires_at < $1",
            args![n],
        )
        .await?
    {
        if let Err(e) = abort_battle(state, r.i("id"), n).await {
            tracing::warn!("aborting battle {}: {:?}", r.i("id"), e.0);
        }
    }
    Ok(())
}

async fn finish_attack(
    state: &Arc<AppState>,
    me: i64,
    battle: BattleId,
    commands: Vec<DeployCmd>,
    end_tick: Option<u32>,
    client_hash: u64,
) -> R<Response> {
    finish_attack_with(state, me, battle, commands, end_tick, Some(client_hash)).await
}

/// Resolve a battle from a command log with the deterministic simulator and
/// apply loot, XP, shields, replays and the `Attacked` push. `client_hash` is
/// `None` when the attacker is the server itself (NPC raids).
pub async fn finish_attack_with(
    state: &Arc<AppState>,
    me: i64,
    battle: BattleId,
    commands: Vec<DeployCmd>,
    end_tick: Option<u32>,
    client_hash: Option<u64>,
) -> R<Response> {
    let pre = battle_row(state, battle).await?;
    if pre.attacker_id != me {
        return Err(ApiError::Forbidden.into());
    }
    if pre.status != 0 {
        return invalid("battle already finished");
    }
    if now() > pre.expires_at {
        abort_battle(state, battle, now()).await?;
        return invalid("battle expired");
    }
    if commands.len() > MAX_COMMANDS {
        return invalid("too many commands");
    }
    let _g = state.lock(&pre.lock_keys()).await;
    let b = battle_row(state, battle).await?;
    if b.status != 0 {
        return invalid("battle already finished");
    }
    let n = now();
    let c = state.content.clone();
    let setup: BattleSetup = serde_json::from_str(&b.setup)?;
    let outcome = {
        let (c, setup, cmds) = (c.clone(), setup.clone(), commands.clone());
        tokio::task::spawn_blocking(move || openspace_sim::simulate(&c, setup, &cmds, end_tick))
            .await
            .map_err(|_| Fail(ApiError::Internal))?
    };
    let hash_matched = client_hash.is_none_or(|h| outcome.state_hash == h);
    if !hash_matched {
        tracing::warn!(
            "battle {battle}: client hash {:#x?} != server {:#x} (desync)",
            client_hash,
            outcome.state_hash
        );
    }
    let base = base_row(state, b.base_id).await?;
    let lootable: Resources = serde_json::from_str(&b.lootable)?;
    let mut atk = state.load_settled(me, n).await?;
    let mut shards = 0u64;
    let mut event = None;
    let mut event_won = None;
    let (loot, xp);
    if let BaseKind::Outpost { tier } = base.kind {
        let t = c.outpost_tier(tier).ok_or(Fail(ApiError::NotFound))?;
        let pct = outcome.destruction_pct as u64;
        loot = t.loot.scale(pct, 100);
        xp = t.xp * pct / 100;
        if outcome.stars >= 3 {
            shards = t.shards * state.cfg.shards.outpost_multiplier;
        }
        event = world::active_event_for_base(state, base.id).await?;
        if let Some(ev) = &event {
            // A world-event bastion never respawns; 3 stars end the event.
            if outcome.stars >= 3 && !atk.is_npc {
                shards += state.cfg.events.shards;
                event_won = Some(ev.clone());
            }
            state
                .db
                .exec(
                    "UPDATE bases SET locked_until=0 WHERE id=$1",
                    args![base.id],
                )
                .await?;
        } else if pct >= 50 {
            world::respawn_outpost(state, base.id, tier, n).await?;
        } else {
            state
                .db
                .exec(
                    "UPDATE bases SET locked_until=0 WHERE id=$1",
                    args![base.id],
                )
                .await?;
        }
    } else {
        // Loot scales with how many storage buildings (and the Core) fell.
        let mut l = Resources::ZERO;
        for k in ResourceKind::ALL {
            let storage: Vec<u32> = setup
                .defender_layout
                .buildings
                .iter()
                .filter(|pb| {
                    c.building(&pb.def)
                        .is_some_and(|d| d.kind == BuildingKind::Storage(k))
                })
                .map(|pb| pb.id)
                .collect();
            let destroyed = storage
                .iter()
                .filter(|id| outcome.destroyed_buildings.contains(id))
                .count() as u64
                + outcome.core_destroyed as u64;
            *l.get_mut(k) = lootable.get(k) * destroyed / (storage.len() as u64 + 1);
        }
        loot = l;
        xp = outcome.stars as u64 * 10 * base.level.max(1) as u64;
        let mut def = state.load_settled(base.owner, n).await?;
        let taken = loot.min(&def.res);
        def.res = def.res.saturating_sub(&taken);
        def.garrison = outcome.garrison_survivors.clone();
        let shield = c
            .balance
            .shield_secs_by_stars
            .get(outcome.stars as usize)
            .copied()
            .unwrap_or(0) as i64;
        if shield > 0 {
            def.shield_until = def.shield_until.max(n + shield);
        }
        def.battles_unseen += 1;
        state.save_and_notify(&def, n).await?;
        state
            .db
            .exec(
                "UPDATE bases SET locked_until=0 WHERE id=$1",
                args![base.id],
            )
            .await?;
    }
    // The attacker gets everything the defender lost (even beyond capacity).
    atk.res = atk.res.add(&loot);
    atk.shards += shards;
    let undeployed = subtract_army(&setup.attacker_army, &outcome.deployed);
    merge_army(&mut atk.army, &outcome.survivors);
    merge_army(&mut atk.army, &undeployed);
    atk.add_xp(&c, xp, state.cfg.shards.level_up);
    state.save_and_notify(&atk, n).await?;
    state
        .db
        .exec(
            "UPDATE battles SET status=1, at=$1, stars=$2, destruction_pct=$3, loot=$4, commands=$5, end_tick=$6 WHERE id=$7",
            args![
                n,
                outcome.stars,
                outcome.destruction_pct,
                serde_json::to_string(&loot)?,
                serde_json::to_string(&commands)?,
                end_tick.map(|t| t as i64).unwrap_or(-1),
                battle
            ],
        )
        .await?;
    if b.defender_id > 0 {
        let row = battle_row(state, battle).await?;
        state.push(b.defender_id, Event::Attacked(row.summary(b.defender_id)));
    }
    let _ = event;
    if let Some(ev) = event_won {
        world::complete_event(state, &ev, &atk).await?;
    }
    Ok(Response::AttackResult(AttackResult {
        battle,
        outcome,
        loot,
        shards,
        xp,
        hash_matched,
    }))
}

async fn list_battles(state: &Arc<AppState>, me: i64) -> R<Response> {
    let _g = state.lock(&[me]).await;
    let rows = state
        .db
        .all("SELECT * FROM battles WHERE status=1 AND (attacker_id=$1 OR defender_id=$1) ORDER BY id DESC LIMIT 50", args![me])
        .await?;
    state
        .db
        .exec("UPDATE players SET battles_unseen=0 WHERE id=$1", args![me])
        .await?;
    Ok(Response::Battles(
        rows.iter()
            .map(|r| BattleRow::from(r).summary(me))
            .collect(),
    ))
}

async fn get_replay(state: &Arc<AppState>, me: i64, battle: BattleId) -> R<Response> {
    let b = battle_row(state, battle).await?;
    if b.status != 1 {
        return Err(ApiError::NotFound.into());
    }
    if b.attacker_id != me && b.defender_id != me {
        return Err(ApiError::Forbidden.into());
    }
    Ok(Response::Replay(Box::new(Replay {
        summary: b.summary(me),
        setup: serde_json::from_str(&b.setup)?,
        commands: serde_json::from_str(&b.commands)?,
        end_tick: (b.end_tick >= 0).then_some(b.end_tick as u32),
    })))
}

// ---------------------------------------------------------------------------
// Alliances
// ---------------------------------------------------------------------------

async fn alliance_summaries(state: &AppState, only: Option<i64>) -> R<Vec<AllianceSummary>> {
    let rows = match only {
        Some(id) => {
            state
                .db
                .all(
                    "SELECT id, name, tag, is_npc FROM alliances WHERE id=$1",
                    args![id],
                )
                .await?
        }
        None => {
            state
                .db
                .all(
                    "SELECT id, name, tag, is_npc FROM alliances ORDER BY id",
                    args![],
                )
                .await?
        }
    };
    let members = state
        .db
        .all(
            "SELECT alliance_id, level FROM players WHERE alliance_id > 0",
            args![],
        )
        .await?;
    let mut out: Vec<AllianceSummary> = rows
        .iter()
        .map(|r| {
            let id = r.i("id");
            let m: Vec<_> = members
                .iter()
                .filter(|m| m.i("alliance_id") == id)
                .collect();
            AllianceSummary {
                id,
                name: r.s("name"),
                tag: r.s("tag"),
                members: m.len() as u32,
                score: m.iter().map(|m| m.i("level") as u64).sum(),
                is_npc: r.b("is_npc"),
            }
        })
        .collect();
    out.sort_by(|a, b| b.score.cmp(&a.score).then(a.id.cmp(&b.id)));
    Ok(out)
}

async fn get_alliance(state: &Arc<AppState>, id: i64) -> R<Response> {
    let summary = alliance_summaries(state, Some(id))
        .await?
        .into_iter()
        .next()
        .ok_or(Fail(ApiError::NotFound))?;
    let desc = state
        .db
        .one("SELECT description FROM alliances WHERE id=$1", args![id])
        .await?
        .map(|r| r.s("description"))
        .unwrap_or_default();
    let rows = state
        .db
        .all(
            "SELECT id, name, level, alliance_rank, is_npc FROM players WHERE alliance_id=$1 ORDER BY alliance_rank DESC, alliance_joined ASC, id ASC",
            args![id],
        )
        .await?;
    let members = rows
        .iter()
        .map(|r| AllianceMember {
            player: r.i("id"),
            name: r.s("name"),
            level: r.i("level") as u32,
            rank: rank_from_i(r.i("alliance_rank")),
            is_npc: r.b("is_npc"),
        })
        .collect();
    Ok(Response::Alliance(AllianceView {
        summary,
        description: desc,
        members,
    }))
}

async fn create_alliance(
    state: &Arc<AppState>,
    me: i64,
    name: String,
    tag: String,
    description: String,
) -> R<Response> {
    if !valid_name(&name, 3, 24) {
        return invalid("alliance name must be 3-24 letters, digits, spaces, '_' or '-'");
    }
    if !(2..=5).contains(&tag.chars().count()) || !tag.chars().all(|c| c.is_ascii_alphanumeric()) {
        return invalid("tag must be 2-5 letters or digits");
    }
    let tag = tag.to_uppercase();
    let description: String = description.chars().take(200).collect();
    let _a = state.alliance_lock.lock().await;
    let _g = state.lock(&[me]).await;
    let n = now();
    let mut pl = state.load_settled(me, n).await?;
    if pl.alliance_id != 0 {
        return invalid("already in an alliance");
    }
    pay(&mut pl, &state.content.balance.alliance_cost)?;
    let id = state
        .db
        .insert(
            "INSERT INTO alliances (name, tag, description) VALUES ($1,$2,$3) RETURNING id",
            args![&name, &tag, &description],
        )
        .await
        .map_err(|e| {
            if e.as_database_error()
                .is_some_and(|d| d.is_unique_violation())
            {
                Fail(ApiError::NameTaken)
            } else {
                e.into()
            }
        })?;
    state
        .db
        .exec(
            "UPDATE players SET alliance_id=$1, alliance_rank=2, alliance_joined=$2 WHERE id=$3",
            args![id, n, me],
        )
        .await?;
    pl.alliance_id = id;
    pl.alliance_rank = 2;
    state.save_and_notify(&pl, n).await?;
    get_alliance(state, id).await
}

async fn join_alliance(state: &Arc<AppState>, me: i64, alliance: i64) -> R<Response> {
    let _a = state.alliance_lock.lock().await;
    let _g = state.lock(&[me]).await;
    let n = now();
    let pl = state.load_settled(me, n).await?;
    if pl.alliance_id != 0 {
        return invalid("already in an alliance");
    }
    state
        .db
        .one("SELECT id FROM alliances WHERE id=$1", args![alliance])
        .await?
        .ok_or(Fail(ApiError::NotFound))?;
    let members = state
        .db
        .count(
            "SELECT COUNT(*) FROM players WHERE alliance_id=$1",
            args![alliance],
        )
        .await?;
    if members >= state.content.balance.alliance_max_members as i64 {
        return invalid("alliance is full");
    }
    state
        .db
        .exec(
            "UPDATE players SET alliance_id=$1, alliance_rank=0, alliance_joined=$2 WHERE id=$3",
            args![alliance, n, me],
        )
        .await?;
    let pl = state.load_pl(me).await?;
    state.save_and_notify(&pl, n).await?;
    get_alliance(state, alliance).await
}

async fn leave_alliance(state: &Arc<AppState>, me: i64) -> R<Response> {
    let _a = state.alliance_lock.lock().await;
    let _g = state.lock(&[me]).await;
    let pl = state.load_pl(me).await?;
    if pl.alliance_id == 0 {
        return invalid("not in an alliance");
    }
    state
        .db
        .exec(
            "UPDATE players SET alliance_id=0, alliance_rank=0, alliance_joined=0 WHERE id=$1",
            args![me],
        )
        .await?;
    let next = state
        .db
        .one(
            "SELECT id FROM players WHERE alliance_id=$1 ORDER BY alliance_rank DESC, alliance_joined ASC, id ASC LIMIT 1",
            args![pl.alliance_id],
        )
        .await?;
    match next {
        Some(r) if pl.alliance_rank == 2 => {
            state
                .db
                .exec(
                    "UPDATE players SET alliance_rank=2 WHERE id=$1",
                    args![r.i("id")],
                )
                .await?;
        }
        Some(_) => {}
        None => {
            state
                .db
                .exec("DELETE FROM alliances WHERE id=$1", args![pl.alliance_id])
                .await?;
            state
                .db
                .exec(
                    "DELETE FROM chat WHERE channel=1 AND alliance_id=$1",
                    args![pl.alliance_id],
                )
                .await?;
        }
    }
    let pl = state.load_pl(me).await?;
    state.save_and_notify(&pl, now()).await?;
    Ok(Response::Ok)
}

async fn kick_member(state: &Arc<AppState>, me: i64, target: i64) -> R<Response> {
    if target == me {
        return invalid("use leave instead");
    }
    let _a = state.alliance_lock.lock().await;
    let _g = state.lock(&[me, target]).await;
    let (a, t) = (state.load_pl(me).await?, state.load_pl(target).await?);
    if a.alliance_id == 0 || a.alliance_id != t.alliance_id {
        return Err(ApiError::NotFound.into());
    }
    if a.alliance_rank < 1 || a.alliance_rank <= t.alliance_rank {
        return Err(ApiError::Forbidden.into());
    }
    state
        .db
        .exec(
            "UPDATE players SET alliance_id=0, alliance_rank=0, alliance_joined=0 WHERE id=$1",
            args![target],
        )
        .await?;
    let t = state.load_pl(target).await?;
    state.save_and_notify(&t, now()).await?;
    state.push(
        target,
        Event::Notice("You were removed from your alliance.".into()),
    );
    Ok(Response::Ok)
}

async fn set_rank(state: &Arc<AppState>, me: i64, target: i64, rank: AllianceRank) -> R<Response> {
    if target == me {
        return invalid("cannot change your own rank");
    }
    let _a = state.alliance_lock.lock().await;
    let _g = state.lock(&[me, target]).await;
    let (a, t) = (state.load_pl(me).await?, state.load_pl(target).await?);
    if a.alliance_id == 0 || a.alliance_id != t.alliance_id {
        return Err(ApiError::NotFound.into());
    }
    if a.alliance_rank != 2 {
        return Err(ApiError::Forbidden.into());
    }
    if rank == AllianceRank::Leader {
        state
            .db
            .exec("UPDATE players SET alliance_rank=1 WHERE id=$1", args![me])
            .await?;
    }
    state
        .db
        .exec(
            "UPDATE players SET alliance_rank=$1 WHERE id=$2",
            args![rank_to_i(rank), target],
        )
        .await?;
    for id in [me, target] {
        let p = state.load_pl(id).await?;
        state.save_and_notify(&p, now()).await?;
    }
    Ok(Response::Ok)
}

async fn reinforce(
    state: &Arc<AppState>,
    me: i64,
    target: i64,
    unit: String,
    count: u32,
) -> R<Response> {
    if target == me || count == 0 {
        return invalid("invalid reinforcement");
    }
    let _g = state.lock(&[me, target]).await;
    let n = now();
    let c = state.content.clone();
    let mut a = state.load_settled(me, n).await?;
    let mut t = state.load_settled(target, n).await?;
    if a.alliance_id == 0 || a.alliance_id != t.alliance_id {
        return Err(ApiError::Forbidden.into());
    }
    let u = c
        .unit(&unit)
        .ok_or_else(|| Fail(ApiError::Invalid("unknown unit".into())))?;
    if a.army
        .iter()
        .filter(|e| e.unit == unit)
        .map(|e| e.count)
        .sum::<u32>()
        < count
    {
        return invalid("not enough units at home");
    }
    let cap = t.stats(&c).comms_capacity;
    let used: u32 = t
        .garrison
        .iter()
        .filter_map(|e| c.unit(&e.unit).map(|d| d.housing * e.count))
        .sum();
    if used + u.housing * count > cap {
        return Err(ApiError::NoHousing.into());
    }
    // Take from the lowest levels first.
    let mut moved = Vec::new();
    let mut left = count;
    let mut entries: Vec<usize> = (0..a.army.len())
        .filter(|&i| a.army[i].unit == unit)
        .collect();
    entries.sort_by_key(|&i| a.army[i].level);
    for i in entries {
        let take = left.min(a.army[i].count);
        a.army[i].count -= take;
        left -= take;
        moved.push(ArmyEntry {
            unit: unit.clone(),
            level: a.army[i].level,
            count: take,
        });
        if left == 0 {
            break;
        }
    }
    a.army.retain(|e| e.count > 0);
    merge_army(&mut t.garrison, &moved);
    state.save_and_notify(&a, n).await?;
    state.save_and_notify(&t, n).await?;
    Ok(Response::Ok)
}

// ---------------------------------------------------------------------------
// Chat and leaderboards
// ---------------------------------------------------------------------------

fn chan_i(c: ChatChannel) -> i64 {
    match c {
        ChatChannel::Global => 0,
        ChatChannel::Alliance => 1,
    }
}

fn chat_from(r: &Row_, channel: ChatChannel) -> ChatMessage {
    ChatMessage {
        channel,
        from: r.s("from_name"),
        from_id: Some(r.i("from_id")).filter(|i| *i != 0),
        is_npc: r.b("is_npc"),
        text: r.s("text"),
        at: r.i("at"),
    }
}

async fn chat(state: &Arc<AppState>, me: i64, channel: ChatChannel, text: String) -> R<Response> {
    let text: String = text.trim().chars().take(300).collect();
    if text.is_empty() {
        return invalid("empty message");
    }
    {
        let mut last = state.chat_last.lock().unwrap();
        let t = std::time::Instant::now();
        if last
            .get(&me)
            .is_some_and(|p| t.duration_since(*p) < std::time::Duration::from_secs(1))
        {
            return Err(ApiError::RateLimited.into());
        }
        last.insert(me, t);
    }
    let p = state
        .db
        .one(
            "SELECT name, alliance_id, is_npc FROM players WHERE id=$1",
            args![me],
        )
        .await?
        .ok_or(Fail(ApiError::NotFound))?;
    let aid = if channel == ChatChannel::Alliance {
        p.i("alliance_id")
    } else {
        0
    };
    if channel == ChatChannel::Alliance && aid == 0 {
        return Err(ApiError::Forbidden.into());
    }
    let n = now();
    let msg = ChatMessage {
        channel,
        from: p.s("name"),
        from_id: Some(me),
        is_npc: p.b("is_npc"),
        text,
        at: n,
    };
    store_and_send_chat(state, msg, aid).await?;
    Ok(Response::Ok)
}

/// Store a chat message (keeping the newest 100 per channel) and deliver it:
/// Global goes to every connection, Alliance to the members of `aid`.
/// `msg.from_id` of `None` is stored as 0 (system message).
pub async fn store_and_send_chat(state: &Arc<AppState>, msg: ChatMessage, aid: i64) -> R<()> {
    let ch = chan_i(msg.channel);
    state
        .db
        .insert(
            "INSERT INTO chat (channel, alliance_id, from_id, from_name, is_npc, text, at) VALUES ($1,$2,$3,$4,$5,$6,$7) RETURNING id",
            args![ch, aid, msg.from_id.unwrap_or(0), &msg.from, msg.is_npc, &msg.text, msg.at],
        )
        .await?;
    // Keep only the newest 100 messages per channel.
    if let Some(r) = state
        .db
        .one("SELECT id FROM chat WHERE channel=$1 AND alliance_id=$2 ORDER BY id DESC LIMIT 1 OFFSET 100", args![ch, aid])
        .await?
    {
        state.db.exec("DELETE FROM chat WHERE channel=$1 AND alliance_id=$2 AND id <= $3", args![ch, aid, r.i("id")]).await?;
    }
    match msg.channel {
        ChatChannel::Global => state.broadcast(Event::Chat(msg)),
        ChatChannel::Alliance => {
            for m in state
                .db
                .all("SELECT id FROM players WHERE alliance_id=$1", args![aid])
                .await?
            {
                state.push(m.i("id"), Event::Chat(msg.clone()));
            }
        }
    }
    Ok(())
}

async fn chat_history(state: &Arc<AppState>, me: i64, channel: ChatChannel) -> R<Response> {
    let aid = if channel == ChatChannel::Alliance {
        let a = state
            .db
            .one("SELECT alliance_id FROM players WHERE id=$1", args![me])
            .await?
            .map(|r| r.i("alliance_id"))
            .unwrap_or(0);
        if a == 0 {
            return Err(ApiError::Forbidden.into());
        }
        a
    } else {
        0
    };
    let mut rows = state
        .db
        .all(
            "SELECT * FROM chat WHERE channel=$1 AND alliance_id=$2 ORDER BY id DESC LIMIT 100",
            args![chan_i(channel), aid],
        )
        .await?;
    rows.reverse();
    Ok(Response::Chat(
        rows.iter().map(|r| chat_from(r, channel)).collect(),
    ))
}

async fn leaderboard(state: &Arc<AppState>, kind: LeaderboardKind) -> R<Response> {
    match kind {
        LeaderboardKind::Players => {
            let rows = state
                .db
                .all(
                    "SELECT p.name, p.level, p.xp, p.is_npc, COALESCE(a.tag,'') AS atag FROM players p LEFT JOIN alliances a ON a.id = p.alliance_id \
                     WHERE p.banned = 0 ORDER BY p.level DESC, p.xp DESC, p.id ASC LIMIT 100",
                    args![],
                )
                .await?;
            Ok(Response::Leaderboard(
                rows.iter()
                    .enumerate()
                    .map(|(i, r)| LeaderRow {
                        rank: i as u32 + 1,
                        name: r.s("name"),
                        tag: Some(r.s("atag")).filter(|t| !t.is_empty()),
                        level: r.i("level") as u32,
                        score: r.i("xp") as u64,
                        is_npc: r.b("is_npc"),
                    })
                    .collect(),
            ))
        }
        LeaderboardKind::Alliances => {
            let mut v = alliance_summaries(state, None).await?;
            v.truncate(50);
            Ok(Response::Leaderboard(
                v.into_iter()
                    .enumerate()
                    .map(|(i, a)| LeaderRow {
                        rank: i as u32 + 1,
                        name: a.name,
                        tag: Some(a.tag),
                        level: a.members,
                        score: a.score,
                        is_npc: a.is_npc,
                    })
                    .collect(),
            ))
        }
    }
}
