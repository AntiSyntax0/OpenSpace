//! Scripted UI scenarios (`--script <name>`): a small test facility that drives
//! the real UI code paths after solo autostart and takes screenshots.
//!
//! Scenarios: `build`, `battle`, `replay`, `alliance`, `leaders`.
//! Screenshots are written to `--shot-dir` as `<scenario>_<label>.png`.
//! Nothing here runs unless `--script` was given.

use super::game::*;
use openspace_data::{BuildingKind, TICKS_PER_SEC, TILE};
use openspace_proto::*;

pub const SCENARIOS: [&str; 6] = [
    "build",
    "battle",
    "replay",
    "endbattle",
    "alliance",
    "leaders",
];

pub struct ScriptRun {
    pub name: String,
    pub step: u32,
    pub t0: f64,
    pub started: f64,
    pub tries: u32,
    pub spot: Option<(String, i16, i16)>,
    pub path: Vec<(f32, f32)>,
    pub finished_at: Option<f64>,
    pub failed: bool,
}

impl ScriptRun {
    pub fn new(name: &str) -> Self {
        ScriptRun {
            name: name.to_string(),
            step: 0,
            t0: 0.0,
            started: -1.0,
            tries: 0,
            spot: None,
            path: Vec::new(),
            finished_at: None,
            failed: false,
        }
    }
}

impl Game {
    pub fn script_init(&mut self) {
        if let Some(n) = self.args.script.clone() {
            if !SCENARIOS.contains(&n.as_str()) {
                eprintln!("[script] unknown scenario '{n}', expected one of {SCENARIOS:?}");
            }
            let _ = std::fs::create_dir_all(&self.args.shot_dir);
            self.script = Some(ScriptRun::new(&n));
        }
    }

    /// Scenarios that need more money than a fresh solo account can ever hold
    /// (alliance founding costs more than the level-1 storage capacity) run
    /// against a throw-away server with a cheaper alliance cost. This also
    /// exercises the "download server content" connection path.
    #[cfg(feature = "solo")]
    pub fn start_script_server(&mut self) -> bool {
        use openspace_server::{NpcConfig, ServerConfig};
        let dir = self.dirs.solo_dir();
        let content_dir = dir.join("content");
        if std::fs::create_dir_all(&content_dir).is_err() {
            return false;
        }
        let bal = openspace_data::BUILTIN_BALANCE.replace(
            "alliance_cost: (ferrite: 10000, helium3: 5000)",
            "alliance_cost: (ferrite: 500, helium3: 500)",
        );
        if std::fs::write(content_dir.join("balance.ron"), bal).is_err() {
            return false;
        }
        let cfg = ServerConfig {
            name: "Script test server".into(),
            bind: "127.0.0.1:0".into(),
            database_url: openspace_server::db::sqlite_url(&dir.join("openspace.db")),
            content_dir: Some(content_dir),
            open_registration: true,
            max_connections_per_ip: 0,
            npc: NpcConfig {
                director_interval_secs: 10,
                ..NpcConfig::default()
            },
            ..ServerConfig::default()
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("openspace-script-server".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = tx.send(None);
                    return;
                };
                rt.block_on(async move {
                    match openspace_server::start(cfg).await {
                        Ok(srv) => {
                            let _ = tx.send(Some(srv.addr));
                            std::future::pending::<()>().await;
                        }
                        Err(e) => {
                            eprintln!("[script] server failed: {e}");
                            let _ = tx.send(None);
                        }
                    }
                });
            });
        if spawned.is_err() {
            return false;
        }
        match rx.recv() {
            Ok(Some(addr)) => {
                self.connect_to(&addr.to_string(), true);
                true
            }
            _ => false,
        }
    }

    /// True once the scenario finished and its screenshots were flushed.
    pub fn script_exit_ready(&self, now: f64) -> bool {
        self.script.as_ref().is_some_and(|s| {
            s.finished_at.is_some_and(|t| now - t > 2.5) && self.shot_queue.is_empty()
        })
    }

    fn s(&mut self) -> &mut ScriptRun {
        self.script.as_mut().expect("script")
    }
    fn since(&self) -> f64 {
        self.now - self.script.as_ref().map(|s| s.t0).unwrap_or(0.0)
    }
    fn goto(&mut self, step: u32) {
        let now = self.now;
        let s = self.s();
        eprintln!("[script] {} step {} -> {step}", s.name, s.step);
        s.step = step;
        s.t0 = now;
    }
    fn shot(&mut self, label: &str) {
        let name = self.s().name.clone();
        let path = self.args.shot_dir.join(format!("{name}_{label}.png"));
        eprintln!("[script] screenshot {}", path.display());
        self.shot_queue.push(path);
    }
    fn finish(&mut self, ok: bool, why: &str) {
        let now = self.now;
        let s = self.s();
        eprintln!(
            "[script] {} {} ({why}) at step {}",
            s.name,
            if ok { "finished" } else { "FAILED" },
            s.step
        );
        s.failed = !ok;
        s.finished_at = Some(now);
        self.sptr = ScriptPtr::default();
    }

    fn army_total(&self) -> u32 {
        self.player
            .as_ref()
            .map(|p| p.army.iter().map(|e| e.count).sum())
            .unwrap_or(0)
    }

    fn speed_up_first(&mut self) -> bool {
        let id = self
            .player
            .as_ref()
            .and_then(|p| p.queues.first().map(|q| q.id));
        if let Some(id) = id {
            self.act("Speed up", Request::SpeedUp { item: id });
            true
        } else {
            false
        }
    }

    pub fn script_tick(&mut self) {
        let Some(sc) = self.script.as_ref() else {
            return;
        };
        if sc.finished_at.is_some() {
            return;
        }
        let name = sc.name.clone();
        let ready = self.screen == Screen::Game
            && self.player.is_some()
            && self.textures.is_some()
            && self.base.cam_init;
        if self.script.as_ref().is_some_and(|s| s.started < 0.0) {
            if !ready && self.screen != Screen::Battle {
                if self.now > 90.0 {
                    self.finish(false, "never reached the game screen");
                }
                return;
            }
            let now = self.now;
            let s = self.s();
            s.started = now;
            s.t0 = now;
        }
        let started = self.script.as_ref().map(|s| s.started).unwrap_or(0.0);
        if self.now - started > 240.0 {
            self.finish(false, "global timeout");
            return;
        }
        match name.as_str() {
            "build" => self.script_build(),
            "battle" | "replay" | "endbattle" => self.script_battle(&name),
            "alliance" => self.script_alliance(),
            "leaders" => self.script_leaders(),
            _ => self.finish(false, "unknown scenario"),
        }
    }

    // ---- (a) build / queue / upgrade ---------------------------------------

    fn script_build(&mut self) {
        let step = self.s().step;
        let since = self.since();
        let content = self.content;
        match step {
            0 if since > 1.2 => {
                self.tab = Tab::Base;
                self.shot("1_base");
                self.goto(1);
            }
            1 if since > 0.8 => {
                let Some(p) = self.player.clone() else { return };
                let have = self.current_resources().unwrap_or(p.resources);
                let core = p.layout.core_level(content);
                // pick something useful that we can afford and is not capped
                let def = content.buildings.iter().find(|d| {
                    super::base::category_of(d.kind).is_some()
                        && matches!(d.kind, BuildingKind::Extractor(_) | BuildingKind::Defense)
                        && core >= d.core_required_for(1)
                        && p.layout.count_of(&d.id) < d.max_count_at_core(core.max(1))
                        && have.covers(&d.stats(1).cost)
                });
                let Some(def) = def else {
                    self.finish(false, "nothing placeable");
                    return;
                };
                let mut best: Option<(f32, i16, i16)> = None;
                for x in 6..34i16 {
                    for y in 6..34i16 {
                        if p.layout.check_new(content, &def.id, x, y).is_ok() {
                            let c = (
                                x as f32 + def.size as f32 / 2.0,
                                y as f32 + def.size as f32 / 2.0,
                            );
                            let d = (c.0 - 20.0).powi(2) + (c.1 - 14.0).powi(2);
                            if best.is_none_or(|b| d < b.0) {
                                best = Some((d, x, y));
                            }
                        }
                    }
                }
                let Some((_, x, y)) = best else {
                    self.finish(false, "no valid spot");
                    return;
                };
                let s = def.size as f32;
                self.base.placing = Some(def.id.clone());
                self.sptr.tile = Some((x as f32 + s / 2.0, y as f32 + s / 2.0));
                self.s().spot = Some((def.id.clone(), x, y));
                self.goto(2);
            }
            2 if since > 0.8 => {
                self.shot("2_placing_ghost");
                self.goto(3);
            }
            3 if since > 0.9 => {
                self.sptr.click = true;
                self.goto(4);
            }
            4 => {
                let queued = self.player.as_ref().is_some_and(|p| !p.queues.is_empty());
                if queued && since > 1.6 {
                    self.sptr.tile = None;
                    self.shot("3_queue_countdown");
                    self.goto(5);
                } else if since > 8.0 {
                    self.finish(false, "placement never queued");
                }
            }
            5 if since > 1.2 => {
                self.speed_up_first();
                self.goto(6);
            }
            6 => {
                let empty = self.player.as_ref().is_some_and(|p| p.queues.is_empty());
                if empty && since > 1.0 {
                    // select the ferrite drill by clicking its sprite
                    let Some(p) = self.player.clone() else { return };
                    let target = p
                        .layout
                        .buildings
                        .iter()
                        .find(|b| b.def == "ferrite_drill" && b.level > 0);
                    let Some(b) = target else {
                        self.finish(false, "no drill to upgrade");
                        return;
                    };
                    let s = content.building(&b.def).map(|d| d.size).unwrap_or(1) as f32;
                    self.sptr.tile = Some((b.x as f32 + s / 2.0, b.y as f32 + s / 2.0));
                    self.sptr.click = true;
                    self.goto(7);
                } else if since > 10.0 {
                    self.finish(false, "queue never emptied");
                }
            }
            7 if since > 1.0 => {
                self.sptr.tile = None;
                let sel = self.base.selected;
                eprintln!("[script] selected building by click: {sel:?}");
                self.shot("4_info_panel");
                self.goto(8);
            }
            8 if since > 0.8 => {
                if let Some(id) = self.base.selected {
                    self.act("Upgrade", Request::Upgrade { building: id });
                } else {
                    self.finish(false, "click did not select a building");
                    return;
                }
                self.goto(9);
            }
            9 if since > 1.6 => {
                self.shot("5_upgrade_queue");
                self.goto(10);
            }
            10 if since > 1.0 => self.finish(true, "done"),
            _ => {}
        }
    }

    // ---- (b) battle and (c) replay --------------------------------------------

    fn script_battle(&mut self, name: &str) {
        let step = self.s().step;
        let since = self.since();
        let shots = name == "battle";
        let manual_end = name == "endbattle";
        match step {
            0 if since > 1.0 => {
                self.act(
                    "Train",
                    Request::Train {
                        unit: "trooper".into(),
                        count: 12,
                    },
                );
                self.goto(1);
            }
            1 if since > 0.8 => {
                self.s().t0 = self.now;
                let has_q = self.player.as_ref().is_some_and(|p| !p.queues.is_empty());
                if has_q {
                    self.speed_up_first();
                    return;
                }
                if self.army_total() > 0 {
                    eprintln!("[script] army: {} units", self.army_total());
                    self.tab = Tab::Army;
                    self.goto(2);
                } else {
                    let tries = self.s().tries;
                    self.s().tries += 1;
                    if tries > 5 {
                        self.finish(false, "could not train troopers");
                        return;
                    }
                    self.act(
                        "Train",
                        Request::Train {
                            unit: "trooper".into(),
                            count: 6,
                        },
                    );
                }
            }
            2 if since > 1.2 => {
                if shots {
                    self.shot("1_army");
                }
                self.goto(30);
            }
            30 if since > 1.0 => {
                self.tab = Tab::Map;
                self.map.requested = false;
                self.goto(3);
            }
            3 if since > 2.0 => {
                let target = self.map.sector.as_ref().and_then(|s| {
                    s.slots
                        .iter()
                        .filter_map(|x| x.base.as_ref())
                        .find(|b| matches!(b.kind, BaseKind::Outpost { tier: 1 }) && b.attackable)
                        .map(|b| b.base)
                });
                if target.is_none() {
                    if since > 10.0 {
                        self.finish(false, "no attackable tier 1 outpost");
                    }
                    return;
                }
                if shots {
                    self.shot("2_sector_map");
                }
                self.goto(4);
            }
            4 if since > 1.2 => {
                let target = self.map.sector.as_ref().and_then(|s| {
                    s.slots
                        .iter()
                        .filter_map(|x| x.base.as_ref())
                        .find(|b| matches!(b.kind, BaseKind::Outpost { tier: 1 }) && b.attackable)
                        .map(|b| b.base)
                });
                if let Some(t) = target {
                    self.attack(t);
                }
                self.goto(5);
            }
            5 => {
                if self.screen == Screen::Battle && self.battle.is_some() && since > 1.5 {
                    if shots {
                        self.shot("3_battle_setup_deploy_zone");
                    }
                    self.goto(6);
                } else if since > 10.0 {
                    self.finish(false, "battle never started");
                }
            }
            6 if since > 1.0 => {
                // click-drag around the edge of the no-deploy zone (close to the
                // base so the fight starts quickly)
                let Some(b) = self.battle.as_ref() else {
                    return;
                };
                let mut tiles: Vec<(f32, f32, f32)> = Vec::new();
                for x in 0..40 {
                    for y in 0..40 {
                        if b.battle
                            .can_deploy_at(x * TILE + TILE / 2, y * TILE + TILE / 2)
                        {
                            let (dx, dy) = (x as f32 + 0.5 - 20.0, y as f32 + 0.5 - 20.0);
                            tiles.push((dx.hypot(dy), x as f32 + 0.5, y as f32 + 0.5));
                        }
                    }
                }
                let dmin = tiles.iter().map(|t| t.0).fold(f32::MAX, f32::min);
                let mut ring: Vec<(f32, f32)> = tiles
                    .iter()
                    .filter(|t| t.0 <= dmin + 1.0)
                    .map(|t| (t.1, t.2))
                    .collect();
                ring.sort_by(|a, b| {
                    let ang = |p: &(f32, f32)| (p.1 - 20.0).atan2(p.0 - 20.0);
                    ang(a).total_cmp(&ang(b))
                });
                if ring.is_empty() {
                    self.finish(false, "no deployable tiles");
                    return;
                }
                self.s().path = ring;
                self.sptr.down = true;
                self.goto(7);
            }
            7 => {
                let n_cmds = self.battle.as_ref().map(|b| b.cmds.len()).unwrap_or(0);
                let want = self.army_total_for_battle();
                if n_cmds as u32 >= want.min(12) || since > 14.0 {
                    self.sptr = ScriptPtr::default();
                    eprintln!("[script] deployed {n_cmds}");
                    self.goto(8);
                    return;
                }
                let path = self.s().path.clone();
                let u = ((since / 2.6) % 1.0) as f32;
                let i = ((u * path.len() as f32) as usize).min(path.len() - 1);
                self.sptr.tile = Some(path[i]);
                self.sptr.down = true;
            }
            8 => {
                let tick = self.battle.as_ref().map(|b| b.battle.tick).unwrap_or(0);
                if tick >= 6 * TICKS_PER_SEC + 5 {
                    if shots {
                        self.shot("4_battle_mid_6s");
                    }
                    // endbattle scenario: stop by hand with Space
                    self.goto(if manual_end { 13 } else { 9 });
                } else if since > 30.0 {
                    self.finish(false, "battle clock did not advance");
                }
            }
            9 => {
                let tick = self.battle.as_ref().map(|b| b.battle.tick).unwrap_or(0);
                if tick >= 9 * TICKS_PER_SEC + 5
                    || self.battle.as_ref().is_some_and(|b| b.battle.is_finished())
                {
                    if shots {
                        self.shot("5_battle_mid_9s");
                    }
                    self.goto(10);
                }
            }
            10 => {
                let done = self.battle.as_ref().is_some_and(|b| b.result.is_some());
                if done && since > 1.0 {
                    if shots || manual_end {
                        self.shot("6_results");
                        self.goto(12);
                    } else {
                        self.goto(20);
                    }
                } else if since > 60.0 {
                    if let Some(b) = self.battle.as_mut() {
                        if !b.battle.is_finished() {
                            b.manual_end = true;
                            b.battle.end();
                        }
                    }
                    if since > 90.0 {
                        self.finish(false, "battle never reported a result");
                    }
                }
            }
            12 if since > 2.5 => {
                self.shot("7_results_settled");
                self.goto(11);
            }
            13 if since > 1.0 => {
                self.sptr.space = true;
                self.goto(14);
            }
            14 if since > 1.2 => {
                self.shot("5_end_confirmation_dialog");
                self.goto(15);
            }
            15 if since > 1.2 => {
                self.sptr.space = true;
                self.goto(10);
            }
            11 if since > 1.2 => self.finish(true, "done"),
            // ---- replay part
            20 if since > 1.5 => {
                self.leave_battle(true);
                self.tab = Tab::Log;
                self.goto(21);
            }
            21 if since > 2.5 => {
                if self.log.battles.is_empty() {
                    if since > 10.0 {
                        self.finish(false, "battle log empty");
                    }
                    return;
                }
                self.shot("1_battle_log");
                self.goto(22);
            }
            22 if since > 1.2 => {
                if let Some(b) = self.log.battles.first() {
                    self.request(Request::GetReplay { battle: b.battle }, Tag::Replay);
                }
                self.goto(23);
            }
            23 => {
                if self.screen == Screen::Battle && since > 4.0 {
                    let tick = self.battle.as_ref().map(|b| b.battle.tick).unwrap_or(0);
                    eprintln!("[script] replay tick {tick}");
                    self.shot("2_replay_mid");
                    self.goto(24);
                } else if since > 15.0 {
                    self.finish(false, "replay never started");
                }
            }
            24 if since > 3.0 => {
                // speed up and look at it again
                if let Some(b) = self.battle.as_mut() {
                    if let Some(r) = b.replay.as_mut() {
                        r.speed = 4.0;
                    }
                }
                self.goto(25);
            }
            25 if since > 2.0 => {
                self.shot("3_replay_4x");
                self.goto(26);
            }
            26 if since > 1.2 => self.finish(true, "done"),
            _ => {}
        }
    }

    fn army_total_for_battle(&self) -> u32 {
        self.battle
            .as_ref()
            .map(|b| b.battle.remaining().values().sum::<u32>() + b.cmds.len() as u32)
            .unwrap_or(0)
    }

    // ---- (d) alliance + chat ---------------------------------------------------

    fn script_alliance(&mut self) {
        let step = self.s().step;
        let since = self.since();
        match step {
            0 if since > 1.0 => {
                self.tab = Tab::Alliance;
                self.goto(1);
            }
            1 if since > 1.5 => {
                self.shot("1_alliance_browser");
                self.ally.new_name = "Stellar Vanguard".into();
                self.ally.new_tag = "SVG".into();
                self.ally.new_desc = "Scripted test alliance.".into();
                self.goto(2);
            }
            2 if since > 0.8 => {
                let req = Request::CreateAlliance {
                    name: self.ally.new_name.clone(),
                    tag: self.ally.new_tag.clone(),
                    description: self.ally.new_desc.clone(),
                };
                self.act("Create alliance", req);
                self.ally.requested = false;
                self.goto(3);
            }
            3 => {
                if self.player.as_ref().is_some_and(|p| p.alliance.is_some()) && since > 1.5 {
                    self.chat.open = true;
                    self.chat.channel = ChatChannel::Global;
                    self.act(
                        "Chat",
                        Request::Chat {
                            channel: ChatChannel::Global,
                            text: "Hello sector! Anyone want to ally up?".into(),
                        },
                    );
                    self.goto(31);
                } else if since > 10.0 {
                    self.finish(false, "alliance not created");
                }
            }
            31 if since > 3.5 => {
                // the server rate-limits chat, so space the messages out
                self.act(
                    "Chat",
                    Request::Chat {
                        channel: ChatChannel::Alliance,
                        text: "Alliance channel online. Stay sharp, commanders.".into(),
                    },
                );
                self.goto(4);
            }
            4 if since > 2.5 => {
                self.shot("2_alliance_panel_global_chat");
                self.goto(41);
            }
            41 if since > 1.0 => {
                self.chat.channel = ChatChannel::Alliance;
                self.goto(5);
            }
            5 if since > 1.0 => {
                self.shot("3_chat_alliance_channel");
                self.goto(6);
            }
            6 if since > 1.2 => self.finish(true, "done"),
            _ => {}
        }
    }

    // ---- (e) leaderboards ---------------------------------------------------------

    fn script_leaders(&mut self) {
        let step = self.s().step;
        let since = self.since();
        match step {
            0 if since > 1.0 => {
                self.tab = Tab::Leaders;
                self.goto(1);
            }
            1 if since > 2.0 => {
                self.shot("1_players");
                self.goto(11);
            }
            11 if since > 1.0 => {
                self.leaders.kind = LeaderboardKind::Alliances;
                self.leaders.rows.clear();
                self.leaders.requested = false;
                self.goto(2);
            }
            2 if since > 2.0 => {
                self.shot("2_alliances");
                self.goto(3);
            }
            3 if since > 1.2 => self.finish(true, "done"),
            _ => {}
        }
    }
}
