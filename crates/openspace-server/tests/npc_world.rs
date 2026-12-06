//! NPC world tests: the director, commander raids and world events.
//! The background director is switched off (huge interval) and driven by hand.

use futures_util::{SinkExt, StreamExt};
use openspace_proto::*;
use openspace_server::state::now;
use openspace_server::{EventsConfig, NpcConfig, RunningServer, ServerConfig, args, npc, world};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    next: u32,
    events: Vec<Event>,
}

impl Client {
    async fn hello(addr: std::net::SocketAddr) -> Client {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}{WS_PATH}"))
            .await
            .expect("connect");
        let mut c = Client {
            ws,
            next: 1,
            events: vec![],
        };
        let r = c
            .ok(Request::Hello {
                protocol: PROTOCOL_VERSION,
                client: "test".into(),
            })
            .await;
        assert!(matches!(r, Response::Welcome(_)));
        c
    }

    async fn pump(&mut self, wait: Duration) -> Option<ServerMsg> {
        let m = tokio::time::timeout(wait, self.ws.next())
            .await
            .ok()??
            .ok()?;
        match m {
            Message::Binary(b) => Some(decode::<ServerMsg>(&b).expect("decodes")),
            _ => None,
        }
    }

    async fn req(&mut self, req: Request) -> Result<Response, ApiError> {
        let id = self.next;
        self.next += 1;
        self.ws
            .send(Message::Binary(encode(&ClientMsg { id, req }).into()))
            .await
            .unwrap();
        loop {
            match self
                .pump(Duration::from_secs(60))
                .await
                .expect("server reply")
            {
                ServerMsg::Response { id: rid, result } if rid == id => return result,
                ServerMsg::Response { .. } => {}
                ServerMsg::Event(e) => self.events.push(e),
            }
        }
    }

    async fn ok(&mut self, req: Request) -> Response {
        let dbg = format!("{req:?}");
        self.req(req)
            .await
            .unwrap_or_else(|e| panic!("{dbg} failed: {e:?}"))
    }

    async fn register(&mut self, name: &str) -> PlayerView {
        match self
            .ok(Request::Register {
                username: name.into(),
                password: "secret1".into(),
            })
            .await
        {
            Response::Authed { player, .. } => *player,
            r => panic!("unexpected {r:?}"),
        }
    }

    async fn sector(&mut self, id: i64) -> SectorView {
        match self.ok(Request::GetSector { sector: id }).await {
            Response::Sector(s) => s,
            r => panic!("unexpected {r:?}"),
        }
    }

    /// Wait for an event matching `f` (checking already-received ones first).
    async fn event<T>(&mut self, f: impl Fn(&Event) -> Option<T>) -> T {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(i) = self.events.iter().position(|e| f(e).is_some()) {
                return f(&self.events.remove(i)).unwrap();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for event"
            );
            if let Some(ServerMsg::Event(e)) = self.pump(Duration::from_millis(500)).await {
                self.events.push(e);
            }
        }
    }
}

async fn start(npc: NpcConfig, events: EventsConfig) -> (RunningServer, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".into(),
        database_url: format!("sqlite://{}?mode=rwc", dir.path().join("t.db").display()),
        time_scale_pct: 100,
        max_connections_per_ip: 0,
        initial_sectors: 1,
        npc: NpcConfig {
            director_interval_secs: 1_000_000,
            outposts_per_sector: 2,
            ..npc
        },
        events,
        ..ServerConfig::default()
    };
    (
        openspace_server::start(cfg).await.expect("server starts"),
        dir,
    )
}

fn density(n: u32) -> NpcConfig {
    NpcConfig {
        target_density: n,
        ..NpcConfig::default()
    }
}

async fn count(srv: &RunningServer, sql: &str) -> i64 {
    srv.state.db.count(sql, args![]).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_server_fills_up_to_target_density() {
    let (srv, _d) = start(density(10), EventsConfig::default()).await;
    let st = &srv.state;
    let t = now();
    let mut spawned = 0;
    for i in 0..3 {
        let r = npc::run_director(st, t + i).await.unwrap();
        spawned += r.spawned;
    }
    assert_eq!(spawned, 10);
    assert_eq!(
        count(&srv, "SELECT COUNT(*) FROM bases WHERE kind=1").await,
        10
    );
    assert_eq!(
        count(&srv, "SELECT COUNT(*) FROM players WHERE is_npc=1").await,
        10
    );
    // Further runs change nothing.
    assert_eq!(npc::run_director(st, t + 10).await.unwrap().spawned, 0);
    // Levels follow the 1..5 spread (a little growth from play is fine).
    let rows = st
        .db
        .all(
            "SELECT name, level, alliance_id FROM players WHERE is_npc=1",
            args![],
        )
        .await
        .unwrap();
    assert!(rows.iter().all(|r| (1..=14).contains(&r.i("level"))));
    assert!(
        rows.iter().any(|r| r.i("level") >= 3),
        "no developed commanders"
    );
    // Unique, original names; all in one of the 3 NPC alliances.
    let names: std::collections::HashSet<_> = rows.iter().map(|r| r.s("name")).collect();
    assert_eq!(names.len(), 10);
    assert_eq!(
        count(&srv, "SELECT COUNT(*) FROM alliances WHERE is_npc=1").await,
        3
    );
    assert!(rows.iter().all(|r| r.i("alliance_id") > 0));
    // They are fully developed bases with an army housed.
    let strong = count(
        &srv,
        "SELECT COUNT(*) FROM players WHERE is_npc=1 AND army<>'[]'",
    )
    .await;
    assert!(strong >= 5, "only {strong} commanders have an army");
    // Free slots are kept for humans.
    let used = count(&srv, "SELECT COUNT(*) FROM bases").await;
    assert!(used <= 64 - 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn commanders_step_aside_as_humans_arrive() {
    let npc_cfg = NpcConfig {
        commander_aggression_pct: 100,
        ..density(10)
    };
    let (srv, _d) = start(npc_cfg, EventsConfig::default()).await;
    let st = &srv.state;
    let t = now();
    for i in 0..3 {
        npc::run_director(st, t + i).await.unwrap();
    }
    assert_eq!(
        count(&srv, "SELECT COUNT(*) FROM bases WHERE kind=1").await,
        10
    );

    let mut c = Client::hello(srv.addr).await;
    let first = c.register("Human0").await;
    let mut humans = vec![c];
    for i in 1..5 {
        let mut h = Client::hello(srv.addr).await;
        let v = h.register(&format!("Human{i}")).await;
        assert_eq!(v.sector, first.sector, "all humans share the only sector");
        humans.push(h);
    }
    // At most one commander retires per sector per run.
    let mut counts = vec![];
    for i in 0..7 {
        let before = count(&srv, "SELECT COUNT(*) FROM bases WHERE kind=1").await;
        let rep = npc::run_director(st, t + 100 + i).await.unwrap();
        let after = count(&srv, "SELECT COUNT(*) FROM bases WHERE kind=1").await;
        assert!(before - after <= 1);
        assert_eq!(rep.retired as i64, before - after);
        assert_eq!(rep.spawned, 0);
        counts.push(after);
    }
    assert_eq!(counts[0], 9, "{counts:?}");
    assert_eq!(*counts.last().unwrap(), 5, "{counts:?}");
    assert_eq!(
        count(&srv, "SELECT COUNT(*) FROM players WHERE is_npc=1").await,
        5
    );
    assert_eq!(count(&srv, "SELECT COUNT(*) FROM npc_meta").await, 5);
    // Humans are still under their newbie shield: no commander ever raided them.
    assert_eq!(
        count(
            &srv,
            "SELECT COUNT(*) FROM battles WHERE defender_id IN (SELECT id FROM players WHERE is_npc=0)"
        )
        .await,
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn commanders_are_labelled_npc_everywhere() {
    let npc_cfg = NpcConfig {
        chat_interval_secs: 0,
        ..density(8)
    };
    let (srv, _d) = start(npc_cfg, EventsConfig::default()).await;
    let t = now();
    for i in 0..2 {
        npc::run_director(&srv.state, t + i).await.unwrap();
    }
    let mut c = Client::hello(srv.addr).await;
    let me = c.register("Observer").await;

    let sv = c.sector(me.sector).await;
    let npcs: Vec<_> = sv
        .slots
        .iter()
        .filter_map(|s| s.base.as_ref())
        .filter(|b| b.kind == BaseKind::NpcCommander)
        .collect();
    // One human arrived, so the director has not yet retired anyone.
    assert_eq!(npcs.len(), 8);
    assert!(npcs.iter().all(|b| b.owner.is_some() && b.level >= 1));
    assert!(npcs.iter().all(|b| b.alliance_tag.is_some()));
    assert!(npcs.iter().all(|b| b.shield_until == 0));

    let Response::Sectors(secs) = c.ok(Request::ListSectors).await else {
        panic!()
    };
    assert_eq!(secs[0].npcs, 8);

    let Response::Leaderboard(rows) = c
        .ok(Request::Leaderboard {
            kind: LeaderboardKind::Players,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(rows.iter().filter(|r| r.is_npc).count(), 8);
    assert!(rows.iter().any(|r| !r.is_npc && r.name == "Observer"));

    let Response::Alliances(al) = c.ok(Request::ListAlliances).await else {
        panic!()
    };
    assert_eq!(al.iter().filter(|a| a.is_npc).count(), 3);
    let big = al.iter().max_by_key(|a| a.members).unwrap();
    let Response::Alliance(view) = c.ok(Request::GetAlliance { alliance: big.id }).await else {
        panic!()
    };
    assert!(view.members.iter().all(|m| m.is_npc));
    assert!(view.members.iter().any(|m| m.rank == AllianceRank::Leader));

    // NPCs cannot be logged in as.
    let name = npcs[0].name.clone();
    let mut other = Client::hello(srv.addr).await;
    assert_eq!(
        other
            .req(Request::Login {
                username: name,
                password: "secret1".into()
            })
            .await
            .unwrap_err(),
        ApiError::BadCredentials
    );

    // Global chat gets NPC lines, flagged is_npc (chat interval 0 = every run).
    let ev_before = now() + 5000;
    npc::run_director(&srv.state, ev_before).await.unwrap();
    let Response::Chat(msgs) = c
        .ok(Request::ChatHistory {
            channel: ChatChannel::Global,
        })
        .await
    else {
        panic!()
    };
    assert!(!msgs.is_empty());
    assert!(msgs.iter().all(|m| m.is_npc));
    // Server-wide rate limit: a second run right after posts nothing new.
    let n = msgs.len();
    let slow = 3600;
    let (srv2, _d2) = start(
        NpcConfig {
            chat_interval_secs: slow,
            ..density(2)
        },
        EventsConfig::default(),
    )
    .await;
    let t2 = now();
    for i in 0..4 {
        npc::run_director(&srv2.state, t2 + 10_000 + i)
            .await
            .unwrap();
    }
    assert!(count(&srv2, "SELECT COUNT(*) FROM chat").await <= 1);
    assert!(n >= 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn npc_raid_produces_battle_and_respects_daily_limit() {
    let (srv, _d) = start(density(6), EventsConfig::default()).await;
    let st = &srv.state;
    let t = now();
    for i in 0..2 {
        npc::run_director(st, t + i).await.unwrap();
    }
    let mut c = Client::hello(srv.addr).await;
    let me = c.register("Victim").await;
    let raider = st
        .db
        .one(
            "SELECT id, name FROM players WHERE is_npc=1 ORDER BY level, id LIMIT 1",
            args![],
        )
        .await
        .unwrap()
        .unwrap();
    let (rid, rname) = (raider.i("id"), raider.s("name"));
    let give_army = || async {
        st.db
            .exec(
                "UPDATE players SET army=$1 WHERE id=$2",
                args![r#"[{"unit":"trooper","level":1,"count":40}]"#, rid],
            )
            .await
            .unwrap();
    };
    let reset_victim = || async {
        st.db
            .exec(
                "UPDATE players SET shield_until=0 WHERE id=$1",
                args![me.id],
            )
            .await
            .unwrap();
        st.db
            .exec(
                "UPDATE bases SET locked_until=0 WHERE id=$1",
                args![me.base_id],
            )
            .await
            .unwrap();
    };
    give_army().await;

    // Newbie shield: no raid.
    assert_eq!(npc::raid(st, rid, me.base_id, now()).await.unwrap(), None);
    let on_victim = format!(
        "SELECT COUNT(*) FROM battles WHERE defender_id={} AND status=1",
        me.id
    );
    assert_eq!(count(&srv, &on_victim).await, 0);

    reset_victim().await;
    let battle = npc::raid(st, rid, me.base_id, now())
        .await
        .unwrap()
        .expect("raid happens");
    // The defender is told, and sees the battle and a replay.
    let summary = c
        .event(|e| match e {
            Event::Attacked(s) => Some(s.clone()),
            _ => None,
        })
        .await;
    assert_eq!(summary.battle, battle);
    assert_eq!(summary.attacker, rname);
    assert_eq!(summary.attacker_id, Some(rid));
    let Response::Battles(list) = c.ok(Request::ListBattles).await else {
        panic!()
    };
    assert!(list.iter().any(|b| b.battle == battle && !b.outgoing));
    let Response::Replay(rp) = c.ok(Request::GetReplay { battle }).await else {
        panic!()
    };
    assert!(!rp.commands.is_empty());
    assert_eq!(rp.setup.attacker_army[0].unit, "trooper");
    // The commander's army came back (survivors) or died: never negative, never stuck away.
    let locked = count(&srv, "SELECT COUNT(*) FROM bases WHERE locked_until>0").await;
    assert_eq!(locked, 0);

    // Second raid is allowed (limit 2 per day) ...
    reset_victim().await;
    give_army().await;
    assert!(
        npc::raid(st, rid, me.base_id, now())
            .await
            .unwrap()
            .is_some()
    );
    // ... the third is not, even though the victim is unshielded and idle.
    reset_victim().await;
    give_army().await;
    assert_eq!(npc::raid(st, rid, me.base_id, now()).await.unwrap(), None);
    assert_eq!(
        count(
            &srv,
            &format!(
                "SELECT COUNT(*) FROM battles WHERE defender_id={} AND status=1",
                me.id
            )
        )
        .await,
        2
    );
    // A day later it is allowed again.
    assert!(
        npc::raid(st, rid, me.base_id, now() + 25 * 3600)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rift_incursion_spawns_broadcasts_and_pays_out() {
    let (srv, _d) = start(density(0), EventsConfig::default()).await;
    let st = &srv.state;
    let mut hero = Client::hello(srv.addr).await;
    let hv = hero.register("Hero").await;
    let mut mate = Client::hello(srv.addr).await;
    let mv = mate.register("Mate").await;
    // Hero founds an alliance, Mate joins.
    st.db
        .exec(
            "UPDATE players SET ferrite=50000, helium3=50000 WHERE id=$1",
            args![hv.id],
        )
        .await
        .unwrap();
    let Response::Alliance(al) = hero
        .ok(Request::CreateAlliance {
            name: "Rift Hunters".into(),
            tag: "RH".into(),
            description: String::new(),
        })
        .await
    else {
        panic!()
    };
    mate.ok(Request::JoinAlliance {
        alliance: al.summary.id,
    })
    .await;

    // Schedule: first run records a baseline, nothing spawns before the interval.
    let t = now();
    world::tick_events(st, t).await.unwrap();
    assert!(world::active_event(st).await.unwrap().is_none());
    world::tick_events(st, t + 3600).await.unwrap();
    assert!(world::active_event(st).await.unwrap().is_none());
    world::tick_events(st, t + 24 * 3600).await.unwrap();
    let ev = world::active_event(st)
        .await
        .unwrap()
        .expect("event started");
    assert_eq!(ev.ends_at, t + 24 * 3600 + 6 * 3600);

    // Everyone online hears about it, and Global chat carries a system message.
    for c in [&mut hero, &mut mate] {
        let text = c
            .event(|e| match e {
                Event::WorldEvent { text } => Some(text.clone()),
                _ => None,
            })
            .await;
        assert!(text.contains("Rift Bastion"), "{text}");
    }
    let Response::Chat(msgs) = hero
        .ok(Request::ChatHistory {
            channel: ChatChannel::Global,
        })
        .await
    else {
        panic!()
    };
    let sys = msgs.iter().find(|m| m.text.contains("Rift")).unwrap();
    assert!(sys.is_npc && sys.from_id.is_none());

    // The bastion is a special outpost in the sector view.
    let sv = hero.sector(ev.sector).await;
    let base = sv
        .slots
        .iter()
        .filter_map(|s| s.base.as_ref())
        .find(|b| b.name == "Rift Bastion")
        .expect("bastion visible");
    assert!(matches!(base.kind, BaseKind::Outpost { tier } if tier >= 3));
    assert!(base.attackable);
    // Commanders never raid it.
    assert_eq!(npc::raid(st, hv.id, base.base, now()).await.unwrap(), None);

    // Hero crushes it with a huge army and a planned drop. (The layout is
    // swapped for an easy one so the test is not at the mercy of the dice.)
    let content = openspace_data::Content::builtin();
    let easy = openspace_npc::outpost_layout(&content, content.outpost_tier(1).unwrap(), 1);
    st.db
        .exec(
            "UPDATE bases SET layout=$1 WHERE id=$2",
            args![serde_json::to_string(&easy).unwrap(), base.base],
        )
        .await
        .unwrap();
    st.db
        .exec(
            "UPDATE players SET army=$1 WHERE id=$2",
            args![
                r#"[{"unit":"trooper","level":6,"count":300},{"unit":"breacher","level":6,"count":200},{"unit":"siege_crawler","level":6,"count":100}]"#,
                hv.id
            ],
        )
        .await
        .unwrap();
    let Response::AttackStarted(a) = hero.ok(Request::StartAttack { base: base.base }).await else {
        panic!()
    };
    let plan = openspace_npc::plan_raid(
        &content,
        &a.setup.defender_layout,
        &a.setup.attacker_army,
        1,
    );
    let Response::AttackResult(res) = hero
        .ok(Request::FinishAttack {
            battle: a.battle,
            commands: plan,
            end_tick: None,
            client_hash: 0,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(res.outcome.stars, 3, "{:?}", res.outcome.destruction_pct);
    let tier = content
        .outpost_tier(match base.kind {
            BaseKind::Outpost { tier } => tier,
            _ => unreachable!(),
        })
        .unwrap();
    assert_eq!(res.shards, tier.shards + 25);

    // The event is over: announced, bastion gone, alliance mate paid 5.
    let text = hero
        .event(|e| match e {
            Event::WorldEvent { text } if text.contains("destroyed") => Some(text.clone()),
            _ => None,
        })
        .await;
    assert!(text.contains("Hero"));
    assert!(world::active_event(st).await.unwrap().is_none());
    assert_eq!(
        count(&srv, "SELECT COUNT(*) FROM bases WHERE name='Rift Bastion'").await,
        0
    );
    let before = mv.shards;
    let mut after = before;
    for _ in 0..20 {
        let Response::Player(p) = mate.ok(Request::GetPlayer).await else {
            panic!()
        };
        after = p.shards;
        if after > before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(after, before + 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn rift_incursion_expires() {
    let (srv, _d) = start(density(0), EventsConfig::default()).await;
    let st = &srv.state;
    let mut c = Client::hello(srv.addr).await;
    c.register("Watcher").await;
    let t = now();
    let ev = world::spawn_world_event(st, t).await.unwrap().unwrap();
    assert_eq!(world::active_event(st).await.unwrap(), Some(ev.clone()));
    // Still running before the deadline.
    world::tick_events(st, t + 3600).await.unwrap();
    assert!(world::active_event(st).await.unwrap().is_some());
    world::tick_events(st, ev.ends_at + 1).await.unwrap();
    assert!(world::active_event(st).await.unwrap().is_none());
    assert_eq!(
        count(&srv, "SELECT COUNT(*) FROM bases WHERE name='Rift Bastion'").await,
        0
    );
    let end = c
        .event(|e| match e {
            Event::WorldEvent { text } if text.contains("ended") => Some(text.clone()),
            _ => None,
        })
        .await;
    assert!(end.contains("Rift Bastion"));
}
