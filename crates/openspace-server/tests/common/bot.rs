//! A scripted "bot player" that speaks the real WebSocket protocol.
//!
//! Shared by `tests/e2e.rs` and the `openspace-bots` load-test binary.
#![allow(dead_code)]

use futures_util::{SinkExt, StreamExt};
use openspace_npc::{NpcAction, NpcView, Personality, QueueInfo};
use openspace_proto::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// One battle this bot fought.
#[derive(Clone, Debug)]
pub struct AttackRec {
    pub battle: BattleId,
    pub outpost: bool,
    pub pvp_human: bool,
    pub stars: u8,
    pub destruction_pct: u8,
    pub loot: Resources,
    pub shards: u64,
    pub xp: u64,
    pub hash_matched: bool,
    pub server_hash: u64,
    pub commands: usize,
}

#[derive(Default)]
pub struct BotStats {
    pub requests: u64,
    pub errors: BTreeMap<String, u64>,
    /// Requests the server answered with `ApiError::Internal`.
    pub internal: Vec<String>,
    /// Transport failures / timeouts.
    pub transport: Vec<String>,
    pub attacks: Vec<AttackRec>,
    pub attacked_by: Vec<BattleSummary>,
    pub spent: Resources,
    pub loot: Resources,
    pub daily_claims: u32,
    pub chats: u32,
    pub trains: u32,
    pub builds: u32,
    pub researches: u32,
    pub replays_checked: u32,
    pub invariant_violations: Vec<String>,
    pub max_request_ms: u128,
}

pub struct Bot {
    ws: Ws,
    next: u32,
    pub name: String,
    pub idx: usize,
    pub content: Arc<Content>,
    pub view: Option<PlayerView>,
    pub stats: BotStats,
    pub start_core: u8,
    pub start_level: u32,
    seed: u64,
    dead: bool,
}

fn label(e: &ApiError) -> String {
    match e {
        ApiError::Invalid(m) => format!("Invalid({})", m.chars().take(40).collect::<String>()),
        other => format!("{other:?}"),
    }
}

pub fn housing(content: &Content, army: &[ArmyEntry]) -> u32 {
    army.iter()
        .map(|e| content.unit(&e.unit).map(|u| u.housing).unwrap_or(1) * e.count)
        .sum()
}

impl Bot {
    /// Connect, say hello and fetch the server's content if it differs from ours.
    pub async fn connect(url: &str, name: &str, idx: usize) -> Result<Bot, String> {
        let (ws, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(|e| format!("connect {url}: {e}"))?;
        let mut b = Bot {
            ws,
            next: 1,
            name: name.to_string(),
            idx,
            content: Arc::new(Content::builtin()),
            view: None,
            stats: BotStats::default(),
            start_core: 0,
            start_level: 0,
            seed: 0x1234_5678 ^ (idx as u64).wrapping_mul(0x9E37_79B9),
            dead: false,
        };
        let info = match b
            .call(Request::Hello {
                protocol: PROTOCOL_VERSION,
                client: "bot".into(),
            })
            .await
        {
            Ok(Response::Welcome(i)) => i,
            other => return Err(format!("hello: {other:?}")),
        };
        if info.content_fingerprint != b.content.fingerprint() {
            match b.call(Request::GetContent).await {
                Ok(Response::Content(c)) => {
                    let mut c = *c;
                    c.finalize().map_err(|e| format!("content: {e}"))?;
                    b.content = Arc::new(c);
                }
                other => return Err(format!("get content: {other:?}")),
            }
        }
        Ok(b)
    }

    pub async fn register(&mut self, password: &str) -> Result<(), String> {
        match self
            .call(Request::Register {
                username: self.name.clone(),
                password: password.into(),
            })
            .await
        {
            Ok(Response::Authed { player, .. }) => {
                self.start_core = player.layout.core_level(&self.content);
                self.start_level = player.level;
                self.view = Some(*player);
                Ok(())
            }
            other => Err(format!("register {}: {other:?}", self.name)),
        }
    }

    fn rnd(&mut self) -> u64 {
        self.seed = self
            .seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.seed >> 33
    }

    fn on_event(&mut self, e: Event) {
        match e {
            Event::Attacked(s) => self.stats.attacked_by.push(s),
            Event::PlayerUpdated(p) => self.view = Some(*p),
            _ => {}
        }
    }

    /// Send one request and wait for its response, collecting pushed events.
    pub async fn call(&mut self, req: Request) -> Result<Response, ApiError> {
        if self.dead {
            return Err(ApiError::Internal);
        }
        let id = self.next;
        self.next += 1;
        let dbg = format!("{req:?}");
        let t0 = Instant::now();
        self.stats.requests += 1;
        if let Err(e) = self
            .ws
            .send(Message::Binary(encode(&ClientMsg { id, req }).into()))
            .await
        {
            self.stats.transport.push(format!("send {dbg}: {e}"));
            self.dead = true;
            return Err(ApiError::Internal);
        }
        loop {
            let m = match tokio::time::timeout(Duration::from_secs(120), self.ws.next()).await {
                Ok(Some(Ok(m))) => m,
                other => {
                    self.stats
                        .transport
                        .push(format!("recv for {dbg}: {:?}", other.map(|o| o.is_some())));
                    self.dead = true;
                    return Err(ApiError::Internal);
                }
            };
            let Message::Binary(b) = m else { continue };
            match decode::<ServerMsg>(&b).expect("decodes") {
                ServerMsg::Event(e) => self.on_event(e),
                ServerMsg::Response { id: rid, result } if rid == id => {
                    self.stats.max_request_ms =
                        self.stats.max_request_ms.max(t0.elapsed().as_millis());
                    if let Err(e) = &result {
                        let rn: String = dbg.chars().take_while(|c| c.is_alphanumeric()).collect();
                        *self
                            .stats
                            .errors
                            .entry(format!("{rn}:{}", label(e)))
                            .or_default() += 1;
                        if *e == ApiError::Internal {
                            self.stats.internal.push(dbg.chars().take(200).collect());
                        }
                    }
                    return result;
                }
                ServerMsg::Response { .. } => {}
            }
        }
    }

    pub async fn refresh(&mut self) -> Option<&PlayerView> {
        if let Ok(Response::Player(p)) = self.call(Request::GetPlayer).await {
            self.check_invariants(&p);
            self.view = Some(*p);
        }
        self.view.as_ref()
    }

    fn check_invariants(&mut self, p: &PlayerView) {
        let mut bad = |m: String| {
            self.stats
                .invariant_violations
                .push(format!("{}: {m}", self.name))
        };
        let c = &self.content;
        if let Some(q) = p.queues.iter().find(|q| q.finish_at <= p.server_time) {
            bad(format!(
                "overdue queue item after settle: {q:?} at {}",
                p.server_time
            ));
        }
        let builds = p
            .queues
            .iter()
            .filter(|q| matches!(q.kind, QueueKind::Build { .. }))
            .count() as u32;
        if builds > p.builders.max(1) {
            bad(format!("{builds} builds with {} builders", p.builders));
        }
        if housing(c, &p.army) > p.army_capacity {
            bad(format!(
                "army {} over capacity {}",
                housing(c, &p.army),
                p.army_capacity
            ));
        }
        if p.army.iter().any(|e| e.count == 0) {
            bad("army entry with count 0".into());
        }
        for b in &p.layout.buildings {
            if c.building(&b.def).is_none() {
                bad(format!("unknown building {}", b.def));
            }
        }
        // Production must not exceed what storage can hold forever: resources
        // can exceed capacity only through loot, never through production.
        let _ = p.capacity;
    }

    /// Army at home right now (fresh from the server).
    pub async fn view_army(&mut self) -> Vec<ArmyEntry> {
        self.refresh()
            .await
            .map(|v| v.army.clone())
            .unwrap_or_default()
    }

    pub fn core_level(&self) -> u8 {
        self.view
            .as_ref()
            .map(|v| v.layout.core_level(&self.content))
            .unwrap_or(0)
    }

    fn queue_info(&self, v: &PlayerView) -> QueueInfo {
        let mut q = QueueInfo::default();
        for item in &v.queues {
            match &item.kind {
                QueueKind::Build { building, .. } => {
                    q.busy_buildings.push(*building);
                    q.builds += 1;
                }
                QueueKind::Research { .. } => q.researching = true,
                QueueKind::Train { unit, count } => {
                    if let Some(u) = self.content.unit(unit) {
                        let i = usize::from(u.domain == openspace_data::Domain::Air);
                        q.training_housing[i] += u.housing * count;
                        q.training_items[i] += 1;
                    }
                }
            }
        }
        q
    }

    fn account(&mut self, v: &PlayerView, a: &NpcAction) {
        let c = self.content.clone();
        match a {
            NpcAction::Place { def, .. } => {
                if let Some(d) = c.building(def) {
                    self.stats.spent = self.stats.spent.add(&d.stats(1).cost);
                }
                self.stats.builds += 1;
            }
            NpcAction::Upgrade { building } => {
                if let Some(b) = v.layout.get(*building)
                    && let Some(d) = c.building(&b.def)
                {
                    self.stats.spent = self.stats.spent.add(&d.stats(b.level + 1).cost);
                }
                self.stats.builds += 1;
            }
            NpcAction::Train { unit, count } => {
                if let Some(u) = c.unit(unit) {
                    let lvl = v
                        .unit_levels
                        .iter()
                        .find(|(n, _)| n == unit)
                        .map(|(_, l)| *l)
                        .unwrap_or(1);
                    self.stats.spent = self
                        .stats
                        .spent
                        .add(&u.stats(lvl).train_cost.mul(*count as u64));
                }
                self.stats.trains += 1;
            }
            NpcAction::Research { unit } => {
                if let Some(u) = c.unit(unit) {
                    let lvl = v
                        .unit_levels
                        .iter()
                        .find(|(n, _)| n == unit)
                        .map(|(_, l)| *l)
                        .unwrap_or(1);
                    self.stats.spent = self.stats.spent.add(&u.stats(lvl + 1).research_cost);
                }
                self.stats.researches += 1;
            }
            NpcAction::Raid { .. } => {}
        }
    }

    /// Use the NPC brain to plan builds/training/research and send them as
    /// real requests. Repeats a few times so a long gap between rounds is used.
    pub async fn economy(&mut self, passes: usize) {
        for _ in 0..passes {
            let Some(v) = self.refresh().await.cloned() else {
                return;
            };
            let levels: BTreeMap<String, u8> = v.unit_levels.iter().cloned().collect();
            let seed = self.rnd();
            let actions = {
                let view = NpcView {
                    layout: &v.layout,
                    res: v.resources,
                    level: v.level,
                    army: &v.army,
                    unit_levels: &levels,
                    queue: self.queue_info(&v),
                    now: v.server_time,
                    seed,
                    level_cap: u32::MAX,
                    raid_targets: &[],
                };
                openspace_npc::decide(
                    &self.content,
                    &view,
                    Personality::for_id(self.idx as i64),
                    4,
                )
            };
            if actions.is_empty() {
                return;
            }
            let mut ok = 0;
            for a in &actions {
                let req = match a {
                    NpcAction::Place { def, x, y } => Request::Place {
                        def: def.clone(),
                        x: *x,
                        y: *y,
                    },
                    NpcAction::Upgrade { building } => Request::Upgrade {
                        building: *building,
                    },
                    NpcAction::Train { unit, count } => Request::Train {
                        unit: unit.clone(),
                        count: *count,
                    },
                    NpcAction::Research { unit } => Request::Research { unit: unit.clone() },
                    NpcAction::Raid { .. } => continue,
                };
                if self.call(req).await.is_ok() {
                    self.account(&v, a);
                    ok += 1;
                }
            }
            if ok == 0 {
                return;
            }
        }
    }

    /// Scout the sector and attack something suitable. Returns true if a
    /// battle was fought.
    pub async fn attack(&mut self, round: usize) -> bool {
        let Some(v) = self.view.clone() else {
            return false;
        };
        if housing(&self.content, &v.army) < 6 {
            return false;
        }
        let Ok(Response::Sector(sec)) = self.call(Request::GetSector { sector: v.sector }).await
        else {
            return false;
        };
        let mut cands: Vec<BaseSummary> = sec
            .slots
            .into_iter()
            .filter_map(|s| s.base)
            .filter(|b| b.attackable && b.owner != Some(v.id))
            .collect();
        let hits_humans = self.idx % 3 == 2;
        cands.retain(|b| match b.kind {
            BaseKind::Player => hits_humans,
            BaseKind::NpcCommander => b.level <= v.level + 1,
            BaseKind::Outpost { .. } => true,
        });
        // Easiest outposts first; every third round try a commander instead.
        cands.sort_by_key(|b| (b.level, b.base));
        let want_pvp = round % 3 == 1;
        let pick = cands
            .iter()
            .find(|b| {
                if want_pvp {
                    !matches!(b.kind, BaseKind::Outpost { .. })
                } else {
                    matches!(b.kind, BaseKind::Outpost { .. })
                }
            })
            .or(cands.first())
            .cloned();
        let Some(t) = pick else { return false };
        if let Ok(Response::Scout(s)) = self.call(Request::Scout { base: t.base }).await
            && s.layout.buildings.is_empty()
        {
            self.stats
                .invariant_violations
                .push(format!("{}: scouted empty layout", self.name));
        }
        let start = match self.call(Request::StartAttack { base: t.base }).await {
            Ok(Response::AttackStarted(a)) => a,
            _ => return false,
        };
        let seed = self.rnd();
        let content = self.content.clone();
        let setup = start.setup.clone();
        let (cmds, hash) = tokio::task::spawn_blocking(move || {
            let cmds = openspace_npc::plan_raid(
                &content,
                &setup.defender_layout,
                &setup.attacker_army,
                seed,
            );
            let out = openspace_sim::simulate(&content, setup, &cmds, None);
            (cmds, out.state_hash)
        })
        .await
        .expect("sim thread");
        let n = cmds.len();
        match self
            .call(Request::FinishAttack {
                battle: start.battle,
                commands: cmds,
                end_tick: None,
                client_hash: hash,
            })
            .await
        {
            Ok(Response::AttackResult(r)) => {
                self.stats.loot = self.stats.loot.add(&r.loot);
                self.stats.attacks.push(AttackRec {
                    battle: r.battle,
                    outpost: matches!(t.kind, BaseKind::Outpost { .. }),
                    pvp_human: t.kind == BaseKind::Player,
                    stars: r.outcome.stars,
                    destruction_pct: r.outcome.destruction_pct,
                    loot: r.loot,
                    shards: r.shards,
                    xp: r.xp,
                    hash_matched: r.hash_matched,
                    server_hash: r.outcome.state_hash,
                    commands: n,
                });
                true
            }
            _ => false,
        }
    }

    /// Join (or found) an alliance and chat.
    pub async fn social(&mut self, round: usize) {
        let Some(v) = self.view.clone() else { return };
        if v.alliance.is_none()
            && round >= 1
            && let Ok(Response::Alliances(list)) = self.call(Request::ListAlliances).await
        {
            {
                let cost = self.content.balance.alliance_cost;
                let joinable = list
                    .iter()
                    .filter(|a| !a.is_npc && a.members < self.content.balance.alliance_max_members)
                    .max_by_key(|a| a.members);
                if self.idx.is_multiple_of(5) && v.resources.checked_sub(&cost).is_some() {
                    let _ = self
                        .call(Request::CreateAlliance {
                            name: format!("Fleet {}", self.idx),
                            tag: format!("F{}", self.idx),
                            description: "bots".into(),
                        })
                        .await;
                } else if let Some(a) = joinable {
                    let _ = self.call(Request::JoinAlliance { alliance: a.id }).await;
                }
            }
        }
        let text = format!("o7 from {} (round {round})", self.name);
        if self
            .call(Request::Chat {
                channel: ChatChannel::Global,
                text: text.clone(),
            })
            .await
            .is_ok()
        {
            self.stats.chats += 1;
        }
        if v.alliance.is_some()
            && self
                .call(Request::Chat {
                    channel: ChatChannel::Alliance,
                    text,
                })
                .await
                .is_ok()
        {
            self.stats.chats += 1;
        }
        if round.is_multiple_of(4) {
            let _ = self
                .call(Request::ChatHistory {
                    channel: ChatChannel::Global,
                })
                .await;
            let _ = self
                .call(Request::Leaderboard {
                    kind: LeaderboardKind::Players,
                })
                .await;
        }
    }

    /// One full bot turn.
    pub async fn round(&mut self, round: usize) {
        self.refresh().await;
        if self.view.as_ref().is_some_and(|v| v.daily_available)
            && self.call(Request::ClaimDaily).await.is_ok()
        {
            self.stats.daily_claims += 1;
        }
        self.economy(3).await;
        self.attack(round).await;
        self.economy(1).await;
        self.social(round).await;
        self.refresh().await;
    }

    /// Re-simulate every replay of battles this bot took part in and compare.
    /// Returns mismatch descriptions.
    pub async fn verify_replays(&mut self) -> Vec<String> {
        let mut bad = vec![];
        let Ok(Response::Battles(list)) = self.call(Request::ListBattles).await else {
            return vec![format!("{}: ListBattles failed", self.name)];
        };
        let mut seen = 0;
        for s in list.iter().take(25) {
            let Ok(Response::Replay(rp)) = self.call(Request::GetReplay { battle: s.battle }).await
            else {
                bad.push(format!("{}: no replay for battle {}", self.name, s.battle));
                continue;
            };
            let content = self.content.clone();
            let (setup, cmds, end) = (rp.setup.clone(), rp.commands.clone(), rp.end_tick);
            let out = tokio::task::spawn_blocking(move || {
                openspace_sim::simulate(&content, setup, &cmds, end)
            })
            .await
            .expect("sim");
            if out.stars != rp.summary.stars || out.destruction_pct != rp.summary.destruction_pct {
                bad.push(format!(
                    "{}: replay {} resim {}*/{}% != recorded {}*/{}%",
                    self.name,
                    s.battle,
                    out.stars,
                    out.destruction_pct,
                    rp.summary.stars,
                    rp.summary.destruction_pct
                ));
            }
            if let Some(a) = self.stats.attacks.iter().find(|a| a.battle == s.battle)
                && a.server_hash != out.state_hash
            {
                bad.push(format!("{}: replay {} hash differs", self.name, s.battle));
            }
            seen += 1;
        }
        self.stats.replays_checked += seen;
        bad
    }
}
