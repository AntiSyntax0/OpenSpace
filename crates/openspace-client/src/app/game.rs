//! Central game state: connection flow, request routing and server pushes.

use super::net::{NetClient, NetEvent};
use super::storage::{Dirs, Settings, random_password};
use super::textures::Textures;
use crate::econ::{ServerClock, extrapolate};
use crate::iso::Camera;
use crate::sprites::Tint;
use bevy_egui::egui;
use openspace_data::{BASE_SIZE, Content, Resources};
use openspace_proto::*;
use openspace_sim::{Battle, SimEvent};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Menu,
    Settings,
    Connecting,
    Login,
    Game,
    Battle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Base,
    Army,
    Map,
    Log,
    Alliance,
    Leaders,
}

impl Tab {
    pub const ALL: [(Tab, &'static str); 6] = [
        (Tab::Base, "Base"),
        (Tab::Army, "Army"),
        (Tab::Map, "Sector map"),
        (Tab::Log, "Battle log"),
        (Tab::Alliance, "Alliance"),
        (Tab::Leaders, "Leaderboards"),
    ];
    pub fn parse(s: &str) -> Option<Tab> {
        match s.to_ascii_lowercase().as_str() {
            "base" => Some(Tab::Base),
            "army" => Some(Tab::Army),
            "map" | "sector" => Some(Tab::Map),
            "log" => Some(Tab::Log),
            "alliance" => Some(Tab::Alliance),
            "leaders" | "leaderboards" => Some(Tab::Leaders),
            _ => None,
        }
    }
}

/// What to do with a response.
#[derive(Clone, Debug)]
pub enum Tag {
    Hello,
    GetContent,
    Auth,
    Resume,
    Action(&'static str),
    Sectors,
    Sector,
    Scout,
    Attack,
    Finish,
    Battles,
    Replay,
    Alliances,
    Alliance,
    ChatHist(ChatChannel),
    Leaders,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Warn,
    Error,
    Attack,
}

pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    pub born: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Args {
    pub screenshot: Option<std::path::PathBuf>,
    pub after_secs: f32,
    pub solo_autostart: bool,
    pub auto_attack: bool,
    pub tab: Option<String>,
    pub server: Option<String>,
    /// Scripted UI scenario to run after solo autostart (test facility).
    pub script: Option<String>,
    /// Directory the scenario screenshots are written to.
    pub shot_dir: std::path::PathBuf,
    /// Use this directory for settings and solo data (instead of the OS dirs).
    pub data_dir: Option<std::path::PathBuf>,
}

impl Args {
    pub fn parse(it: impl Iterator<Item = String>) -> Args {
        let mut a = Args {
            after_secs: 8.0,
            shot_dir: ".".into(),
            ..Default::default()
        };
        let mut it = it.peekable();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--screenshot" => a.screenshot = it.next().map(Into::into),
                "--after-secs" => {
                    a.after_secs = it.next().and_then(|s| s.parse().ok()).unwrap_or(8.0)
                }
                "--solo-autostart" => a.solo_autostart = true,
                "--auto-attack" => a.auto_attack = true,
                "--tab" => a.tab = it.next(),
                "--server" => a.server = it.next(),
                "--script" => {
                    a.script = it.next();
                    a.solo_autostart = true;
                }
                "--shot-dir" => {
                    a.shot_dir = it.next().map(Into::into).unwrap_or_else(|| ".".into())
                }
                "--data-dir" => a.data_dir = it.next().map(Into::into),
                _ => {}
            }
        }
        a
    }
}

// ---- per-screen UI state ---------------------------------------------------

pub struct BaseUi {
    pub cam: Camera,
    pub selected: Option<u32>,
    /// Building definition being placed.
    pub placing: Option<String>,
    /// Existing building being moved.
    pub moving: Option<u32>,
    pub category: usize,
    pub confirm_demolish: Option<u32>,
    pub cam_init: bool,
    /// Build menu panel visible (toggled with B).
    pub menu_open: bool,
}

/// Synthetic pointer used by scripted scenarios. It feeds the very same
/// hover/click/drag code paths a real mouse does.
#[derive(Default)]
pub struct ScriptPtr {
    /// Pretend the cursor hovers this tile (fractional tile coordinates).
    pub tile: Option<(f32, f32)>,
    /// One-shot primary click at `tile`.
    pub click: bool,
    /// Primary button held (drag).
    pub down: bool,
    /// One-shot Space key press (battle end confirmation).
    pub space: bool,
}

pub struct ArmyUi {
    pub counts: HashMap<String, u32>,
}

#[derive(Default)]
pub struct MapUi {
    pub sectors: Vec<SectorInfo>,
    pub sector: Option<SectorView>,
    pub scout: Option<ScoutView>,
    pub requested: bool,
}

#[derive(Default)]
pub struct LogUi {
    pub battles: Vec<BattleSummary>,
    pub requested: bool,
    pub show_incoming: bool,
    pub show_outgoing: bool,
}

#[derive(Default)]
pub struct AllyUi {
    pub list: Vec<AllianceSummary>,
    pub view: Option<AllianceView>,
    pub search: String,
    pub new_name: String,
    pub new_tag: String,
    pub new_desc: String,
    pub requested: bool,
    /// Alliance the last request was made for (None = not in one).
    pub loaded_for: Option<AllianceId>,
    pub reinforce_target: Option<PlayerId>,
    pub reinforce_unit: String,
    pub reinforce_count: u32,
}

pub struct ChatUi {
    pub open: bool,
    pub channel: ChatChannel,
    pub global: Vec<ChatMessage>,
    pub alliance: Vec<ChatMessage>,
    pub input: String,
}

pub struct LeaderUi {
    pub kind: LeaderboardKind,
    pub rows: Vec<LeaderRow>,
    pub requested: bool,
}

pub struct Fx {
    pub kind: FxKind,
    pub born: f64,
    pub dur: f64,
}

pub enum FxKind {
    Shot { from: (f32, f32), to: (f32, f32) },
    Explosion { at: (f32, f32), scale: f32 },
    Ring { at: (f32, f32), radius_tiles: f32 },
}

pub struct ReplayState {
    pub cmds: Vec<DeployCmd>,
    pub idx: usize,
    pub end_tick: Option<u32>,
    pub speed: f32,
    pub paused: bool,
    pub summary: BattleSummary,
}

pub struct BattleState {
    pub battle: Battle<'static>,
    pub id: Option<BattleId>,
    pub target_name: String,
    pub tint: Tint,
    pub lootable: Resources,
    pub cmds: Vec<DeployCmd>,
    pub pending: Vec<DeployCmd>,
    pub pending_used: HashMap<(String, u8), u32>,
    pub selected: Option<(String, u8)>,
    pub acc: f32,
    pub prev: HashMap<u32, (i32, i32)>,
    pub fx: Vec<Fx>,
    pub cam: Camera,
    pub manual_end: bool,
    pub confirm_end: bool,
    pub sent: bool,
    /// When the result report was last sent (retry back-off).
    pub report_at: f64,
    pub result: Option<AttackResult>,
    pub replay: Option<ReplayState>,
    pub last_drop: f64,
    pub deploy_mask: Vec<bool>,
    pub mask_key: usize,
    pub autoplay: bool,
    pub auto_idx: usize,
    pub setup_units: Vec<(String, u8)>,
}

// ---- the game -----------------------------------------------------------------

pub struct Game {
    pub net: NetClient,
    pub pending: HashMap<u32, Tag>,
    pub dirs: Dirs,
    pub settings: Settings,
    pub args: Args,
    pub content: &'static Content,
    pub textures: Option<std::rc::Rc<Textures>>,
    pub tex_dirty: bool,
    pub screen: Screen,
    pub tab: Tab,
    pub status: String,
    pub menu_error: Option<String>,
    pub login_error: Option<String>,
    pub addr_input: String,
    pub user_input: String,
    pub pass_input: String,
    pub server_addr: String,
    pub server: Option<ServerInfo>,
    pub connected: bool,
    pub solo: bool,
    pub auto_resume: bool,
    pub player: Option<PlayerView>,
    pub clock: ServerClock,
    pub toasts: Vec<Toast>,
    pub base: BaseUi,
    pub army: ArmyUi,
    pub map: MapUi,
    pub log: LogUi,
    pub ally: AllyUi,
    pub chat: ChatUi,
    pub leaders: LeaderUi,
    pub battle: Option<BattleState>,
    pub now: f64,
    pub last_refresh: f64,
    pub quit: bool,
    pub started: bool,
    pub auto_attack_state: u8,
    pub sptr: ScriptPtr,
    pub script: Option<super::script::ScriptRun>,
    pub shot_queue: Vec<std::path::PathBuf>,
    #[cfg(feature = "solo")]
    pub embedded: Option<openspace_server::EmbeddedServer>,
}

pub fn leak_content(c: Content) -> &'static Content {
    Box::leak(Box::new(c))
}

impl Game {
    pub fn new(args: Args) -> Game {
        let dirs = match &args.data_dir {
            Some(d) => Dirs::with_root(d),
            None => Dirs::resolve(),
        };
        let settings = Settings::load(&dirs);
        let addr = args
            .server
            .clone()
            .unwrap_or_else(|| settings.last_server.clone());
        Game {
            net: NetClient::spawn(),
            pending: HashMap::new(),
            dirs,
            settings,
            content: leak_content(Content::builtin()),
            textures: None,
            tex_dirty: true,
            screen: Screen::Menu,
            tab: args
                .tab
                .as_deref()
                .and_then(Tab::parse)
                .unwrap_or(Tab::Base),
            args,
            status: String::new(),
            menu_error: None,
            login_error: None,
            addr_input: addr,
            user_input: String::new(),
            pass_input: String::new(),
            server_addr: String::new(),
            server: None,
            connected: false,
            solo: false,
            auto_resume: false,
            player: None,
            clock: ServerClock::new(0),
            toasts: Vec::new(),
            base: BaseUi {
                cam: Camera::centered_on_base(BASE_SIZE as f32),
                selected: None,
                placing: None,
                moving: None,
                category: 0,
                confirm_demolish: None,
                cam_init: false,
                menu_open: true,
            },
            army: ArmyUi {
                counts: HashMap::new(),
            },
            map: MapUi::default(),
            log: LogUi {
                show_incoming: true,
                show_outgoing: true,
                ..Default::default()
            },
            ally: AllyUi {
                reinforce_count: 1,
                ..Default::default()
            },
            chat: ChatUi {
                open: false,
                channel: ChatChannel::Global,
                global: Vec::new(),
                alliance: Vec::new(),
                input: String::new(),
            },
            leaders: LeaderUi {
                kind: LeaderboardKind::Players,
                rows: Vec::new(),
                requested: false,
            },
            battle: None,
            now: 0.0,
            last_refresh: 0.0,
            quit: false,
            started: false,
            auto_attack_state: 10,
            sptr: ScriptPtr::default(),
            script: None,
            shot_queue: Vec::new(),
            #[cfg(feature = "solo")]
            embedded: None,
        }
    }

    // ---- requests -------------------------------------------------------------

    pub fn request(&mut self, req: Request, tag: Tag) {
        let id = self.net.send(req);
        self.pending.insert(id, tag);
    }

    pub fn act(&mut self, label: &'static str, req: Request) {
        self.request(req, Tag::Action(label));
    }

    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        let text = text.into();
        if self.script.is_some() {
            eprintln!("[script] toast: {text}");
        }
        self.toasts.push(Toast {
            text,
            kind,
            born: self.now,
        });
        if self.toasts.len() > 8 {
            self.toasts.remove(0);
        }
    }

    // ---- derived values -------------------------------------------------------

    pub fn time_scale(&self) -> u32 {
        self.server
            .as_ref()
            .map(|s| s.time_scale_pct)
            .unwrap_or(100)
    }

    pub fn server_now(&self) -> i64 {
        self.clock.now()
    }

    /// Server time with sub-second precision.
    pub fn server_now_f(&self) -> f64 {
        self.clock.server_time as f64 + self.clock.elapsed()
    }

    /// Resources extrapolated to this frame.
    pub fn current_resources(&self) -> Option<Resources> {
        let p = self.player.as_ref()?;
        Some(extrapolate(
            &p.resources,
            &p.capacity,
            &p.production_per_hour,
            self.clock.elapsed(),
        ))
    }

    pub fn unit_level(&self, id: &str) -> u8 {
        self.player
            .as_ref()
            .and_then(|p| p.unit_levels.iter().find(|(u, _)| u == id).map(|(_, l)| *l))
            .unwrap_or(1)
    }

    pub fn set_player(&mut self, p: PlayerView) {
        self.clock = ServerClock::new(p.server_time);
        self.player = Some(p);
    }

    // ---- connection flow ------------------------------------------------------

    pub fn connect_to(&mut self, addr: &str, solo: bool) {
        self.reset_session();
        self.solo = solo;
        self.server_addr = addr.to_string();
        self.screen = Screen::Connecting;
        self.status = format!("Connecting to {addr}...");
        self.menu_error = None;
        self.login_error = None;
        if !solo {
            self.settings.remember_server(addr);
            self.settings.save(&self.dirs);
        }
        self.net.connect(addr);
    }

    pub fn reset_session(&mut self) {
        self.net.close();
        self.pending.clear();
        self.connected = false;
        self.player = None;
        self.server = None;
        self.battle = None;
        self.map = MapUi::default();
        self.log = LogUi {
            show_incoming: true,
            show_outgoing: true,
            ..Default::default()
        };
        self.ally = AllyUi {
            reinforce_count: 1,
            ..Default::default()
        };
        self.chat.global.clear();
        self.chat.alliance.clear();
        self.leaders.requested = false;
        self.base.selected = None;
        self.base.placing = None;
        self.base.moving = None;
        self.auto_attack_state = if self.args.auto_attack { 10 } else { 0 };
    }

    pub fn disconnect_to_menu(&mut self, msg: Option<String>) {
        self.reset_session();
        #[cfg(feature = "solo")]
        {
            self.embedded = None;
        }
        self.screen = Screen::Menu;
        self.menu_error = msg;
    }

    #[cfg(feature = "solo")]
    pub fn start_solo(&mut self) {
        if self.embedded.is_none() {
            let dir = self.dirs.solo_dir();
            let _ = std::fs::create_dir_all(&dir);
            match openspace_server::spawn_embedded(dir) {
                Ok(s) => self.embedded = Some(s),
                Err(e) => {
                    self.menu_error = Some(format!("Could not start the solo server: {e}"));
                    return;
                }
            }
        }
        let Some(srv) = self.embedded.as_ref() else {
            return;
        };
        let mut sa = srv.addr;
        if sa.ip().is_unspecified() {
            sa.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
        }
        self.connect_to(&sa.to_string(), true);
    }

    #[cfg(not(feature = "solo"))]
    pub fn start_solo(&mut self) {
        self.menu_error = Some("This build was compiled without the embedded solo server.".into());
    }

    fn solo_login(&mut self) {
        let dir = self.dirs.solo_dir();
        let pw_file = dir.join("solo_password.txt");
        let name = "Commander".to_string();
        match std::fs::read_to_string(&pw_file) {
            Ok(pw) if !pw.trim().is_empty() => {
                self.request(
                    Request::Login {
                        username: name,
                        password: pw.trim().to_string(),
                    },
                    Tag::Auth,
                );
            }
            _ => {
                let pw = random_password();
                let _ = std::fs::create_dir_all(&dir);
                if let Err(e) = std::fs::write(&pw_file, &pw) {
                    self.disconnect_to_menu(Some(format!("Cannot store the solo password: {e}")));
                    return;
                }
                self.request(
                    Request::Register {
                        username: name,
                        password: pw,
                    },
                    Tag::Auth,
                );
            }
        }
    }

    pub fn process_net(&mut self) {
        for ev in self.net.poll() {
            match ev {
                NetEvent::Connected { .. } => {
                    self.connected = true;
                    let id = self.net.hello();
                    self.pending.insert(id, Tag::Hello);
                }
                NetEvent::Failed { err, .. } => {
                    self.disconnect_to_menu(Some(format!("Connection failed: {err}")));
                }
                NetEvent::Closed { reason, .. } => {
                    if self.screen != Screen::Menu {
                        self.disconnect_to_menu(Some(format!("Disconnected: {reason}")));
                    }
                }
                NetEvent::Msg { msg, .. } => match *msg {
                    ServerMsg::Response { id, result } => self.on_response(id, result),
                    ServerMsg::Event(e) => self.on_event(e),
                },
            }
        }
    }

    fn on_event(&mut self, e: Event) {
        match e {
            Event::PlayerUpdated(p) => self.set_player(*p),
            Event::Chat(m) => {
                let list = match m.channel {
                    ChatChannel::Global => &mut self.chat.global,
                    ChatChannel::Alliance => &mut self.chat.alliance,
                };
                list.push(m);
                if list.len() > 300 {
                    list.remove(0);
                }
            }
            Event::Attacked(b) => {
                let t = format!(
                    "{} attacked your base: {} star(s), {}% destroyed",
                    b.attacker, b.stars, b.destruction_pct
                );
                self.toast(ToastKind::Attack, t);
                self.log.requested = false;
                if self.tab == Tab::Log {
                    self.request(Request::ListBattles, Tag::Battles);
                    self.log.requested = true;
                }
            }
            Event::WorldEvent { text } => {
                self.toast(ToastKind::Info, format!("World event: {text}"))
            }
            Event::Notice(t) => self.toast(ToastKind::Info, t),
        }
    }

    fn after_hello(&mut self) {
        if self.solo {
            self.status = "Signing in...".into();
            self.solo_login();
            return;
        }
        self.screen = Screen::Login;
        if self.auto_resume {
            if let Some(s) = self.settings.session_for(&self.server_addr).cloned() {
                self.user_input = s.username;
                self.request(Request::Resume { token: s.token }, Tag::Resume);
            }
        } else if let Some(s) = self.settings.session_for(&self.server_addr) {
            self.user_input = s.username.clone();
        }
    }

    fn on_response(&mut self, id: u32, result: Result<Response, ApiError>) {
        let Some(tag) = self.pending.remove(&id) else {
            return;
        };
        match (tag, result) {
            (Tag::Hello, Ok(Response::Welcome(info))) => {
                if info.protocol != PROTOCOL_VERSION {
                    let msg = format!(
                        "Protocol mismatch: server speaks v{}, client v{}",
                        info.protocol, PROTOCOL_VERSION
                    );
                    self.disconnect_to_menu(Some(msg));
                    return;
                }
                let need_content = info.content_fingerprint != self.content.fingerprint();
                self.server = Some(info);
                if need_content {
                    self.status = "Downloading server content...".into();
                    self.request(Request::GetContent, Tag::GetContent);
                } else {
                    self.after_hello();
                }
            }
            (Tag::GetContent, Ok(Response::Content(c))) => {
                let mut c = *c;
                match c.finalize() {
                    Ok(()) => {
                        self.content = leak_content(c);
                        self.tex_dirty = true;
                        self.after_hello();
                    }
                    Err(e) => {
                        self.disconnect_to_menu(Some(format!("Server sent invalid content: {e}")))
                    }
                }
            }
            (Tag::Auth | Tag::Resume, Ok(Response::Authed { token, player })) => {
                let name = player.name.clone();
                let has_alliance = player.alliance.is_some();
                self.set_player(*player);
                let addr = self.server_addr.clone();
                self.settings.set_session(&addr, &name, &token);
                self.settings.save(&self.dirs);
                self.screen = Screen::Game;
                self.login_error = None;
                self.pass_input.clear();
                self.base.cam_init = false;
                self.request(
                    Request::ChatHistory {
                        channel: ChatChannel::Global,
                    },
                    Tag::ChatHist(ChatChannel::Global),
                );
                if has_alliance {
                    self.request(
                        Request::ChatHistory {
                            channel: ChatChannel::Alliance,
                        },
                        Tag::ChatHist(ChatChannel::Alliance),
                    );
                }
            }
            (Tag::Resume, Err(_)) => {
                let addr = self.server_addr.clone();
                self.settings.clear_session(&addr);
                self.settings.save(&self.dirs);
                self.login_error = Some("Saved session expired - please log in again.".into());
                self.screen = Screen::Login;
            }
            (Tag::Auth, Err(e)) => {
                if self.solo {
                    let msg = if e == ApiError::NameTaken {
                        "Solo account exists but its password file is missing (delete the solo data folder to reset).".to_string()
                    } else {
                        format!("Solo sign-in failed: {e}")
                    };
                    self.disconnect_to_menu(Some(msg));
                } else {
                    self.login_error = Some(e.to_string());
                    self.screen = Screen::Login;
                }
            }
            (Tag::Action(_), Ok(Response::Player(p))) => self.set_player(*p),
            (Tag::Action(_), Ok(_)) => {}
            (Tag::Sectors, Ok(Response::Sectors(v))) => self.map.sectors = v,
            (Tag::Sector, Ok(Response::Sector(v))) => self.map.sector = Some(v),
            (Tag::Scout, Ok(Response::Scout(v))) => self.map.scout = Some(v),
            (Tag::Attack, Ok(Response::AttackStarted(a))) => self.begin_attack(*a),
            (Tag::Finish, Ok(Response::AttackResult(r))) => {
                if let Some(b) = self.battle.as_mut() {
                    b.result = Some(r);
                }
            }
            (Tag::Battles, Ok(Response::Battles(v))) => {
                self.log.battles = v;
                if let Some(p) = self.player.as_mut() {
                    p.battles_unseen = 0;
                }
            }
            (Tag::Replay, Ok(Response::Replay(r))) => self.begin_replay(*r),
            (Tag::Alliances, Ok(Response::Alliances(v))) => self.ally.list = v,
            (Tag::Alliance, Ok(Response::Alliance(v))) => self.ally.view = Some(v),
            (Tag::ChatHist(ch), Ok(Response::Chat(v))) => match ch {
                ChatChannel::Global => self.chat.global = v,
                ChatChannel::Alliance => self.chat.alliance = v,
            },
            (Tag::Leaders, Ok(Response::Leaderboard(v))) => self.leaders.rows = v,
            (tag, Err(e)) => {
                if e == ApiError::NotAuthenticated && self.screen == Screen::Game {
                    self.screen = Screen::Login;
                    self.login_error = Some("Session ended - please log in again.".into());
                    return;
                }
                if matches!(tag, Tag::Finish) {
                    if let Some(b) = self.battle.as_mut() {
                        b.sent = false;
                        b.manual_end = true;
                    }
                }
                let label = match tag {
                    Tag::Action(l) => l,
                    Tag::Scout => "Scout",
                    Tag::Attack => "Attack",
                    Tag::Finish => "Report battle",
                    Tag::Replay => "Replay",
                    _ => "Request",
                };
                self.toast(ToastKind::Error, format!("{label} failed: {e}"));
                // Refresh state after a failed action so the UI is not stale.
                if matches!(tag, Tag::Action(_)) {
                    self.request(Request::GetPlayer, Tag::Action("Refresh"));
                }
            }
            (tag, Ok(other)) => {
                let _ = (tag, other); // unexpected pairing; ignore
            }
        }
    }

    // ---- battles --------------------------------------------------------------

    pub fn new_battle_state(
        &self,
        setup: openspace_sim::BattleSetup,
        id: Option<BattleId>,
        name: String,
        tint: Tint,
        loot: Resources,
    ) -> BattleState {
        let battle = Battle::new(self.content, setup);
        let setup_units: Vec<(String, u8)> = battle.remaining().keys().cloned().collect();
        let mut cam = Camera::centered_on_base(BASE_SIZE as f32);
        cam.zoom = 0.9;
        let selected = setup_units.first().cloned();
        BattleState {
            battle,
            id,
            target_name: name,
            tint,
            lootable: loot,
            cmds: Vec::new(),
            pending: Vec::new(),
            pending_used: HashMap::new(),
            selected,
            acc: 0.0,
            prev: HashMap::new(),
            fx: Vec::new(),
            cam,
            manual_end: false,
            confirm_end: false,
            sent: false,
            report_at: -100.0,
            result: None,
            replay: None,
            last_drop: -10.0,
            deploy_mask: Vec::new(),
            mask_key: usize::MAX,
            autoplay: self.args.auto_attack,
            auto_idx: 0,
            setup_units,
        }
    }

    fn begin_attack(&mut self, a: AttackStart) {
        let tint = match a.target.kind {
            BaseKind::Player => Tint::Enemy,
            _ => Tint::Npc,
        };
        let st = self.new_battle_state(
            a.setup,
            Some(a.battle),
            a.target.name.clone(),
            tint,
            a.lootable,
        );
        self.battle = Some(st);
        self.screen = Screen::Battle;
    }

    fn begin_replay(&mut self, r: Replay) {
        let mut st = self.new_battle_state(
            r.setup,
            None,
            format!("{} (replay)", r.summary.defender),
            Tint::Enemy,
            Resources::ZERO,
        );
        st.replay = Some(ReplayState {
            cmds: r.commands,
            idx: 0,
            end_tick: r.end_tick,
            speed: 1.0,
            paused: false,
            summary: r.summary,
        });
        self.battle = Some(st);
        self.screen = Screen::Battle;
    }

    /// Advance the battle by real time; returns nothing, effects are queued.
    pub fn advance_battle(&mut self, dt: f32) {
        let now = self.now;
        let Some(b) = self.battle.as_mut() else {
            return;
        };
        let tick_dt = 1.0 / openspace_data::TICKS_PER_SEC as f32;
        let speed = match &b.replay {
            Some(r) if r.paused => 0.0,
            Some(r) => r.speed,
            None => 1.0,
        };
        b.fx.retain(|f| now - f.born < f.dur);
        // (A battle ended by hand is already finished here; it still has to
        // be reported below.)
        if !b.battle.is_finished() {
            b.acc += dt.min(0.25) * speed;
        }
        let mut steps = 0;
        while b.acc >= tick_dt && !b.battle.is_finished() && steps < 12 {
            b.acc -= tick_dt;
            steps += 1;
            b.prev.clear();
            for u in &b.battle.units {
                if u.alive {
                    b.prev.insert(u.id, (u.x, u.y));
                }
            }
            let tick = b.battle.tick;
            let mut cmds: Vec<DeployCmd> = Vec::new();
            if let Some(r) = b.replay.as_mut() {
                if let Some(e) = r.end_tick {
                    if tick >= e {
                        b.battle.end();
                        break;
                    }
                }
                while r.idx < r.cmds.len() && r.cmds[r.idx].tick <= tick {
                    cmds.push(r.cmds[r.idx].clone());
                    r.idx += 1;
                }
            } else {
                cmds = std::mem::take(&mut b.pending);
                b.pending_used.clear();
            }
            let events = b.battle.step(&cmds);
            for e in events {
                push_fx(b, &e, now);
            }
        }
        if b.acc > tick_dt * 3.0 {
            b.acc = tick_dt;
        }
        b.fx.retain(|f| now - f.born < f.dur);
        if b.battle.is_finished() && b.replay.is_none() && !b.sent && now - b.report_at > 3.0 {
            b.sent = true;
            b.report_at = now;
            let end_tick = if b.manual_end {
                Some(b.battle.tick)
            } else {
                None
            };
            if let Some(id) = b.id {
                let req = Request::FinishAttack {
                    battle: id,
                    commands: b.cmds.clone(),
                    end_tick,
                    client_hash: b.battle.state_hash(),
                };
                self.request(req, Tag::Finish);
            }
        }
    }
}

fn push_fx(b: &mut BattleState, e: &SimEvent, now: f64) {
    let tf = |v: i32| v as f32 / openspace_data::TILE as f32;
    match e {
        SimEvent::UnitShot { unit, x, y, splash } => {
            if let Some(u) = b.battle.units.get(*unit as usize) {
                b.fx.push(Fx {
                    kind: FxKind::Shot {
                        from: (tf(u.x), tf(u.y)),
                        to: (tf(*x), tf(*y)),
                    },
                    born: now,
                    dur: 0.18,
                });
            }
            if *splash > 0 {
                b.fx.push(Fx {
                    kind: FxKind::Ring {
                        at: (tf(*x), tf(*y)),
                        radius_tiles: tf(*splash as i32),
                    },
                    born: now,
                    dur: 0.35,
                });
            }
        }
        SimEvent::BuildingShot {
            building,
            x,
            y,
            splash,
        } => {
            if let Some(s) = b.battle.buildings.iter().find(|s| s.id == *building) {
                let (cx, cy) = s.center();
                b.fx.push(Fx {
                    kind: FxKind::Shot {
                        from: (tf(cx), tf(cy)),
                        to: (tf(*x), tf(*y)),
                    },
                    born: now,
                    dur: 0.18,
                });
            }
            if *splash > 0 {
                b.fx.push(Fx {
                    kind: FxKind::Ring {
                        at: (tf(*x), tf(*y)),
                        radius_tiles: tf(*splash as i32),
                    },
                    born: now,
                    dur: 0.35,
                });
            }
        }
        SimEvent::BuildingDestroyed { building } => {
            if let Some(s) = b.battle.buildings.iter().find(|s| s.id == *building) {
                let (cx, cy) = s.center();
                let size = (s.x1 - s.x0) as f32 / openspace_data::TILE as f32;
                b.fx.push(Fx {
                    kind: FxKind::Explosion {
                        at: (tf(cx), tf(cy)),
                        scale: 0.8 + size * 0.5,
                    },
                    born: now,
                    dur: 0.7,
                });
            }
        }
        SimEvent::UnitDied { unit } => {
            if let Some(u) = b.battle.units.get(*unit as usize) {
                b.fx.push(Fx {
                    kind: FxKind::Explosion {
                        at: (tf(u.x), tf(u.y)),
                        scale: 0.5,
                    },
                    born: now,
                    dur: 0.5,
                });
            }
        }
        _ => {}
    }
}

pub fn star_text(n: u8) -> String {
    (0..3).map(|i| if i < n { "★" } else { "☆" }).collect()
}

pub fn text_color(kind: ToastKind) -> egui::Color32 {
    match kind {
        ToastKind::Info => egui::Color32::from_rgb(120, 210, 255),
        ToastKind::Warn => egui::Color32::from_rgb(250, 210, 90),
        ToastKind::Error => egui::Color32::from_rgb(255, 110, 100),
        ToastKind::Attack => egui::Color32::from_rgb(255, 150, 70),
    }
}
