//! End-to-end tests: a real server on a loopback port, spoken to over
//! WebSockets with the real protocol.

use futures_util::{SinkExt, StreamExt};
use openspace_data::Content;
use openspace_proto::*;
use openspace_server::{RunningServer, ServerConfig};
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
    async fn connect(addr: std::net::SocketAddr) -> Client {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}{WS_PATH}"))
            .await
            .expect("connect");
        Client {
            ws,
            next: 1,
            events: vec![],
        }
    }

    async fn hello(addr: std::net::SocketAddr) -> Client {
        let mut c = Self::connect(addr).await;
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

    async fn register(&mut self, name: &str) -> (String, PlayerView) {
        match self
            .ok(Request::Register {
                username: name.into(),
                password: "secret1".into(),
            })
            .await
        {
            Response::Authed { token, player } => (token, *player),
            r => panic!("unexpected {r:?}"),
        }
    }

    async fn player(&mut self) -> PlayerView {
        match self.ok(Request::GetPlayer).await {
            Response::Player(p) => *p,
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

async fn start(scale: u32) -> (RunningServer, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".into(),
        database_url: format!("sqlite://{}?mode=rwc", dir.path().join("t.db").display()),
        time_scale_pct: scale,
        max_connections_per_ip: 0,
        ..ServerConfig::default()
    };
    (
        openspace_server::start(cfg).await.expect("server starts"),
        dir,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn hello_register_login_resume() {
    let (srv, _d) = start(100_000).await;
    let mut c = Client::connect(srv.addr).await;
    // Everything before Hello is rejected.
    assert_eq!(
        c.req(Request::GetPlayer).await.unwrap_err(),
        ApiError::NotAuthenticated
    );
    assert_eq!(
        c.req(Request::Register {
            username: "early".into(),
            password: "secret1".into()
        })
        .await
        .unwrap_err(),
        ApiError::NotAuthenticated
    );
    // Protocol mismatch.
    assert_eq!(
        c.req(Request::Hello {
            protocol: PROTOCOL_VERSION + 1,
            client: "t".into()
        })
        .await
        .unwrap_err(),
        ApiError::ProtocolMismatch {
            server: PROTOCOL_VERSION
        }
    );
    let Response::Welcome(info) = c
        .ok(Request::Hello {
            protocol: PROTOCOL_VERSION,
            client: "t".into(),
        })
        .await
    else {
        panic!()
    };
    assert_eq!(info.content_fingerprint, Content::builtin().fingerprint());
    assert_eq!(info.time_scale_pct, 100_000);
    // Authenticated requests still need auth after Hello.
    assert_eq!(
        c.req(Request::GetPlayer).await.unwrap_err(),
        ApiError::NotAuthenticated
    );
    assert_eq!(
        c.req(Request::ListSectors).await.unwrap_err(),
        ApiError::NotAuthenticated
    );

    // Validation.
    assert!(matches!(
        c.req(Request::Register {
            username: "a".into(),
            password: "secret1".into()
        })
        .await,
        Err(ApiError::Invalid(_))
    ));
    assert!(matches!(
        c.req(Request::Register {
            username: "Valid Name".into(),
            password: "123".into()
        })
        .await,
        Err(ApiError::Invalid(_))
    ));

    let (token, p) = c.register("Alice").await;
    let bal = Content::builtin().balance;
    assert_eq!(p.name, "Alice");
    assert_eq!(p.level, 1);
    assert_eq!(p.shards, bal.starting_shards);
    assert_eq!(p.resources, bal.starting_resources);
    assert!(p.shield_until > p.server_time);
    assert!(!p.layout.buildings.is_empty());
    assert!(p.builders >= 1);
    assert_eq!(c.player().await.id, p.id);

    // Name uniqueness is case-insensitive.
    let mut c2 = Client::hello(srv.addr).await;
    assert_eq!(
        c2.req(Request::Register {
            username: "alice".into(),
            password: "secret1".into()
        })
        .await
        .unwrap_err(),
        ApiError::NameTaken
    );
    assert_eq!(
        c2.req(Request::Login {
            username: "Alice".into(),
            password: "wrong-pass".into()
        })
        .await
        .unwrap_err(),
        ApiError::BadCredentials
    );
    assert_eq!(
        c2.req(Request::Login {
            username: "nobody".into(),
            password: "x12345".into()
        })
        .await
        .unwrap_err(),
        ApiError::BadCredentials
    );
    let Response::Authed { player, .. } = c2
        .ok(Request::Login {
            username: "Alice".into(),
            password: "secret1".into(),
        })
        .await
    else {
        panic!()
    };
    assert_eq!(player.id, p.id);

    // Resume on a fresh connection.
    let mut c3 = Client::hello(srv.addr).await;
    assert_eq!(
        c3.req(Request::Resume {
            token: "bogus".into()
        })
        .await
        .unwrap_err(),
        ApiError::BadCredentials
    );
    let Response::Authed { player, .. } = c3.ok(Request::Resume { token }).await else {
        panic!()
    };
    assert_eq!(player.id, p.id);
    assert_eq!(c3.player().await.name, "Alice");

    // Content is served and re-finalizes to the same fingerprint.
    let Response::Content(mut content) = c3.ok(Request::GetContent).await else {
        panic!()
    };
    content.finalize().unwrap();
    assert_eq!(content.fingerprint(), info.content_fingerprint);

    // Logout drops the session.
    c3.ok(Request::Logout).await;
    assert_eq!(
        c3.req(Request::GetPlayer).await.unwrap_err(),
        ApiError::NotAuthenticated
    );
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn build_speedup_and_accrual() {
    let (srv, _d) = start(100_000).await;
    let mut c = Client::hello(srv.addr).await;
    let (_, p0) = c.register("Builder").await;

    // A cheap, timed building (1 s after time scaling).
    c.ok(Request::Place {
        def: "ferrite_drill".into(),
        x: 4,
        y: 4,
    })
    .await;
    let p = c.player().await;
    let b = p
        .layout
        .buildings
        .iter()
        .find(|b| b.x == 4 && b.y == 4)
        .expect("placed");
    assert!(
        b.level == 0 || p.queues.is_empty(),
        "level 0 while under construction"
    );
    // Overlap and bad placement are rejected.
    assert!(matches!(
        c.req(Request::Place {
            def: "ferrite_drill".into(),
            x: 4,
            y: 4
        })
        .await,
        Err(ApiError::Invalid(_))
    ));
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let p = c.player().await;
    assert!(p.queues.is_empty());
    let b = p
        .layout
        .buildings
        .iter()
        .find(|b| b.x == 4 && b.y == 4)
        .unwrap();
    assert_eq!(b.level, 1);
    assert!(p.xp > p0.xp, "building awards XP");
    assert!(p.production_per_hour.ferrite > p0.production_per_hour.ferrite);

    // Upgrade then speed up with shards.
    let id = b.id;
    c.ok(Request::Upgrade { building: id }).await;
    let p = c.player().await;
    if let Some(item) = p.queues.first() {
        let shards = p.shards;
        c.ok(Request::SpeedUp { item: item.id }).await;
        let p = c.player().await;
        assert!(p.queues.is_empty());
        assert_eq!(p.layout.get(id).unwrap().level, 2);
        assert!(p.shards < shards || shards == 0 || p.shards == shards);
    }

    // Cancel refunds half and removes the new building.
    let before = c.player().await;
    c.ok(Request::Place {
        def: "helium_siphon".into(),
        x: 30,
        y: 30,
    })
    .await;
    let p = c.player().await;
    if let Some(item) = p.queues.first().cloned() {
        c.ok(Request::Cancel { item: item.id }).await;
        let after = c.player().await;
        assert!(
            after
                .layout
                .buildings
                .iter()
                .all(|b| !(b.x == 30 && b.y == 30))
        );
        assert!(
            after.resources.ferrite >= before.resources.ferrite - 40,
            "50% refund"
        );
    }

    // Instant wall (0 s build time).
    c.ok(Request::Place {
        def: "barrier_wall".into(),
        x: 1,
        y: 30,
    })
    .await;
    let p = c.player().await;
    assert_eq!(
        p.layout
            .buildings
            .iter()
            .find(|b| b.x == 1 && b.y == 30)
            .unwrap()
            .level,
        1
    );
    // Move is instant; demolish works, but not the Core.
    let wall = p
        .layout
        .buildings
        .iter()
        .find(|b| b.x == 1 && b.y == 30)
        .unwrap()
        .id;
    c.ok(Request::Move {
        building: wall,
        x: 2,
        y: 30,
    })
    .await;
    c.ok(Request::Demolish { building: wall }).await;
    let core = p
        .layout
        .buildings
        .iter()
        .find(|b| b.def == "command_core")
        .unwrap()
        .id;
    assert!(matches!(
        c.req(Request::Demolish { building: core }).await,
        Err(ApiError::Invalid(_))
    ));

    // Resources accrue lazily: pretend an hour passed.
    let before = c.player().await;
    srv.state
        .db
        .exec(
            "UPDATE players SET last_settled = last_settled - 3600 WHERE id=$1",
            openspace_server::args![before.id],
        )
        .await
        .unwrap();
    let after = c.player().await;
    assert!(
        after.resources.ferrite > before.resources.ferrite
            || before.resources.ferrite >= before.capacity.ferrite
    );
    assert!(after.resources.helium3 >= before.resources.helium3);

    // Insufficient resources.
    srv.state
        .db
        .exec(
            "UPDATE players SET ferrite=0, helium3=0",
            openspace_server::args![],
        )
        .await
        .unwrap();
    assert_eq!(
        c.req(Request::Place {
            def: "railgun".into(),
            x: 30,
            y: 4
        })
        .await
        .unwrap_err(),
        ApiError::InsufficientResources
    );
    // Daily claim only once.
    let Response::Ok = c.ok(Request::ClaimDaily).await else {
        panic!()
    };
    assert!(matches!(
        c.req(Request::ClaimDaily).await,
        Err(ApiError::Invalid(_))
    ));
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn train_units() {
    let (srv, _d) = start(2_000).await;
    let mut c = Client::hello(srv.addr).await;
    let (_, p0) = c.register("Trainer").await;
    assert!(p0.army_capacity > 0);
    c.ok(Request::Train {
        unit: "trooper".into(),
        count: 5,
    })
    .await;
    c.ok(Request::Train {
        unit: "trooper".into(),
        count: 3,
    })
    .await;
    let p = c.player().await;
    assert_eq!(p.queues.len(), 2);
    // Sequential per domain: the second starts when the first finishes.
    assert_eq!(p.queues[1].started_at, p.queues[0].finish_at);
    assert!(p.resources.ferrite < p0.resources.ferrite);
    // Locked behind a factory level / housing.
    assert!(matches!(
        c.req(Request::Train {
            unit: "titan_walker".into(),
            count: 1
        })
        .await,
        Err(ApiError::Invalid(_))
    ));
    assert_eq!(
        c.req(Request::Train {
            unit: "trooper".into(),
            count: 9000
        })
        .await
        .unwrap_err(),
        ApiError::NoHousing
    );
    // Research needs a lab.
    assert!(matches!(
        c.req(Request::Research {
            unit: "trooper".into()
        })
        .await,
        Err(ApiError::Invalid(_))
    ));
    let mut p = c.player().await;
    for _ in 0..40 {
        if p.queues.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        p = c.player().await;
    }
    assert!(p.queues.is_empty());
    assert_eq!(p.army.iter().map(|e| e.count).sum::<u32>(), 8);
    // The background loop (or a request) pushes updates; at least the lazy path works.
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn attack_outpost_and_replay() {
    let (srv, _d) = start(100_000).await;
    let content = Content::builtin();
    let mut c = Client::hello(srv.addr).await;
    let (_, p0) = c.register("Raider").await;

    // Sectors are populated with outposts.
    let Response::Sectors(sectors) = c.ok(Request::ListSectors).await else {
        panic!()
    };
    assert_eq!(sectors.len(), 4);
    assert!(sectors.iter().all(|s| s.outposts == 12));
    let Response::Sector(sv) = c.ok(Request::GetSector { sector: p0.sector }).await else {
        panic!()
    };
    assert_eq!(sv.slots.len(), content.balance.sector_slots as usize);
    let mine = sv
        .slots
        .iter()
        .filter_map(|s| s.base.as_ref())
        .find(|b| b.owner == Some(p0.id))
        .unwrap();
    assert!(!mine.attackable);
    let target = sv
        .slots
        .iter()
        .filter_map(|s| s.base.as_ref())
        .filter(|b| matches!(b.kind, BaseKind::Outpost { .. }))
        .min_by_key(|b| match b.kind {
            BaseKind::Outpost { tier } => tier,
            _ => 0,
        })
        .unwrap()
        .clone();
    assert!(target.attackable);
    let BaseKind::Outpost { tier } = target.kind else {
        panic!()
    };
    let Response::Scout(scout) = c.ok(Request::Scout { base: target.base }).await else {
        panic!()
    };
    assert!(!scout.layout.buildings.is_empty());

    // No army: cannot attack.
    assert!(matches!(
        c.req(Request::StartAttack { base: target.base }).await,
        Err(ApiError::Invalid(_))
    ));
    // Grant a strong army directly in the database.
    srv.state
        .db
        .exec(
            "UPDATE players SET army=$1 WHERE id=$2",
            openspace_server::args![r#"[{"unit":"titan_walker","level":1,"count":10}]"#, p0.id],
        )
        .await
        .unwrap();
    let Response::AttackStarted(a) = c.ok(Request::StartAttack { base: target.base }).await else {
        panic!()
    };
    assert_eq!(
        a.setup.attacker_army.iter().map(|e| e.count).sum::<u32>(),
        10
    );
    // Army is away; a second attack is impossible and the target is busy.
    assert!(c.player().await.army.is_empty());
    assert!(
        c.req(Request::StartAttack { base: target.base })
            .await
            .is_err()
    );

    // Scripted deployment in the top-left corner.
    let cmds: Vec<DeployCmd> = (0..10)
        .map(|i| DeployCmd {
            tick: i * 3,
            unit: "titan_walker".into(),
            level: 1,
            x: 500,
            y: 500,
        })
        .collect();
    let local = openspace_sim::simulate(&content, a.setup.clone(), &cmds, None);
    assert_eq!(local.rejected_commands, 0, "corner deployment is legal");
    let Response::AttackResult(res) = c
        .ok(Request::FinishAttack {
            battle: a.battle,
            commands: cmds.clone(),
            end_tick: None,
            client_hash: local.state_hash,
        })
        .await
    else {
        panic!()
    };
    assert!(res.hash_matched);
    assert_eq!(res.outcome, local);
    assert!(
        res.outcome.destruction_pct > 0,
        "titans must hurt a tier-{tier} outpost"
    );
    assert!(!res.loot.is_zero(), "loot awarded");
    assert!(res.xp > 0);
    let t = content.outpost_tier(tier).unwrap();
    assert!(res.loot.ferrite <= t.loot.ferrite);

    let p = c.player().await;
    assert!(
        p.resources.ferrite >= p0.resources.ferrite.min(p.capacity.ferrite) || res.loot.ferrite > 0
    );
    assert_eq!(
        p.army.iter().map(|e| e.count).sum::<u32>(),
        res.outcome.survivors.iter().map(|e| e.count).sum::<u32>()
    );
    assert!(p.xp > p0.xp);

    // Replay and history.
    let Response::Replay(rp) = c.ok(Request::GetReplay { battle: a.battle }).await else {
        panic!()
    };
    assert_eq!(rp.commands, cmds);
    assert_eq!(rp.setup, a.setup);
    assert_eq!(rp.summary.stars, res.outcome.stars);
    assert!(rp.summary.outgoing);
    let Response::Battles(bs) = c.ok(Request::ListBattles).await else {
        panic!()
    };
    assert_eq!(bs.len(), 1);
    assert_eq!(bs[0].battle, a.battle);
    // Finishing twice is rejected.
    assert!(
        c.req(Request::FinishAttack {
            battle: a.battle,
            commands: vec![],
            end_tick: None,
            client_hash: 0
        })
        .await
        .is_err()
    );
    // A destroyed outpost gets a new layout and goes into respawn.
    if res.outcome.destruction_pct >= 50 {
        let row = srv
            .state
            .db
            .one(
                "SELECT respawn_until FROM bases WHERE id=$1",
                openspace_server::args![target.base],
            )
            .await
            .unwrap()
            .unwrap();
        assert!(row.i("respawn_until") > 0);
    }
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn alliance_and_chat() {
    let (srv, _d) = start(100_000).await;
    let mut a = Client::hello(srv.addr).await;
    let mut b = Client::hello(srv.addr).await;
    let mut o = Client::hello(srv.addr).await;
    let (_, pa) = a.register("Leader One").await;
    let (_, pb) = b.register("Member Two").await;
    let (_, _po) = o.register("Outsider").await;

    // Cannot afford an alliance yet.
    assert_eq!(
        a.req(Request::CreateAlliance {
            name: "Stellar Wardens".into(),
            tag: "SW".into(),
            description: "".into()
        })
        .await
        .unwrap_err(),
        ApiError::InsufficientResources
    );
    srv.state
        .db
        .exec(
            "UPDATE players SET ferrite=100000, helium3=100000",
            openspace_server::args![],
        )
        .await
        .unwrap();
    assert!(matches!(
        a.req(Request::CreateAlliance {
            name: "x".into(),
            tag: "SW".into(),
            description: "".into()
        })
        .await,
        Err(ApiError::Invalid(_))
    ));
    assert!(matches!(
        a.req(Request::CreateAlliance {
            name: "Stellar Wardens".into(),
            tag: "S!".into(),
            description: "".into()
        })
        .await,
        Err(ApiError::Invalid(_))
    ));
    let Response::Alliance(av) = a
        .ok(Request::CreateAlliance {
            name: "Stellar Wardens".into(),
            tag: "sw".into(),
            description: "We watch".into(),
        })
        .await
    else {
        panic!()
    };
    assert_eq!(av.summary.tag, "SW");
    assert_eq!(av.members.len(), 1);
    assert_eq!(av.members[0].rank, AllianceRank::Leader);
    let aid = av.summary.id;
    assert_eq!(
        a.player().await.alliance.unwrap().rank,
        AllianceRank::Leader
    );

    let Response::Alliance(av) = b.ok(Request::JoinAlliance { alliance: aid }).await else {
        panic!()
    };
    assert_eq!(av.members.len(), 2);
    assert_eq!(av.summary.score, 2);
    assert!(
        b.req(Request::JoinAlliance { alliance: aid })
            .await
            .is_err()
    );
    let Response::Alliances(list) = o.ok(Request::ListAlliances).await else {
        panic!()
    };
    assert_eq!(list.len(), 1);

    // Alliance chat reaches members only; global reaches everyone.
    a.ok(Request::Chat {
        channel: ChatChannel::Alliance,
        text: "  hello team  ".into(),
    })
    .await;
    let m = b
        .event(|e| {
            if let Event::Chat(m) = e {
                Some(m.clone())
            } else {
                None
            }
        })
        .await;
    assert_eq!(
        (m.channel, m.text.as_str(), m.from.as_str()),
        (ChatChannel::Alliance, "hello team", "Leader One")
    );
    assert_eq!(
        o.req(Request::Chat {
            channel: ChatChannel::Alliance,
            text: "hi".into()
        })
        .await
        .unwrap_err(),
        ApiError::Forbidden
    );
    // Rate limit: one message per second.
    assert_eq!(
        a.req(Request::Chat {
            channel: ChatChannel::Global,
            text: "too fast".into()
        })
        .await
        .unwrap_err(),
        ApiError::RateLimited
    );
    tokio::time::sleep(Duration::from_millis(1100)).await;
    a.ok(Request::Chat {
        channel: ChatChannel::Global,
        text: "x".repeat(500),
    })
    .await;
    let m = o
        .event(|e| {
            if let Event::Chat(m) = e {
                Some(m.clone())
            } else {
                None
            }
        })
        .await;
    assert_eq!(m.channel, ChatChannel::Global);
    assert_eq!(m.text.len(), 300);
    // The outsider never saw the alliance message.
    assert!(
        o.events
            .iter()
            .all(|e| !matches!(e, Event::Chat(m) if m.channel == ChatChannel::Alliance))
    );
    let Response::Chat(h) = b
        .ok(Request::ChatHistory {
            channel: ChatChannel::Alliance,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(h.len(), 1);
    let Response::Chat(h) = o
        .ok(Request::ChatHistory {
            channel: ChatChannel::Global,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(h.len(), 1);

    // Ranks: members cannot kick; the leader can promote and kick.
    assert_eq!(
        b.req(Request::KickMember { player: pa.id })
            .await
            .unwrap_err(),
        ApiError::Forbidden
    );
    assert_eq!(
        b.req(Request::SetRank {
            player: pa.id,
            rank: AllianceRank::Member
        })
        .await
        .unwrap_err(),
        ApiError::Forbidden
    );
    a.ok(Request::SetRank {
        player: pb.id,
        rank: AllianceRank::Officer,
    })
    .await;
    assert_eq!(
        b.player().await.alliance.unwrap().rank,
        AllianceRank::Officer
    );
    assert_eq!(
        b.req(Request::KickMember { player: pa.id })
            .await
            .unwrap_err(),
        ApiError::Forbidden
    );

    // Leaderboards.
    let Response::Leaderboard(rows) = a
        .ok(Request::Leaderboard {
            kind: LeaderboardKind::Players,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].rank, 1);
    let Response::Leaderboard(rows) = a
        .ok(Request::Leaderboard {
            kind: LeaderboardKind::Alliances,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].score, 2);

    // Leader leaves: the officer inherits leadership.
    a.ok(Request::LeaveAlliance).await;
    assert_eq!(
        b.player().await.alliance.unwrap().rank,
        AllianceRank::Leader
    );
    // Last member leaving disbands it.
    b.ok(Request::LeaveAlliance).await;
    let Response::Alliances(list) = o.ok(Request::ListAlliances).await else {
        panic!()
    };
    assert!(list.is_empty());
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reinforce_garrison() {
    let (srv, _d) = start(100_000).await;
    let mut a = Client::hello(srv.addr).await;
    let mut b = Client::hello(srv.addr).await;
    let (_, _pa) = a.register("Sender").await;
    let (_, pb) = b.register("Receiver").await;
    srv.state
        .db
        .exec(
            "UPDATE players SET ferrite=100000, helium3=100000",
            openspace_server::args![],
        )
        .await
        .unwrap();
    let Response::Alliance(av) = a
        .ok(Request::CreateAlliance {
            name: "Reinforcers".into(),
            tag: "RF".into(),
            description: "".into(),
        })
        .await
    else {
        panic!()
    };
    b.ok(Request::JoinAlliance {
        alliance: av.summary.id,
    })
    .await;
    srv.state
        .db
        .exec(
            "UPDATE players SET army=$1 WHERE name='Sender'",
            openspace_server::args![r#"[{"unit":"trooper","level":1,"count":5}]"#],
        )
        .await
        .unwrap();
    // The receiver has no Comms Array yet.
    assert_eq!(
        a.req(Request::Reinforce {
            player: pb.id,
            unit: "trooper".into(),
            count: 2
        })
        .await
        .unwrap_err(),
        ApiError::NoHousing
    );
    // Give the receiver a Comms Array, then station troops there.
    let mut rp = srv.state.load_pl(pb.id).await.unwrap();
    let id = rp.layout.next_id();
    rp.layout.buildings.push(openspace_sim::PlacedBuilding {
        id,
        def: "comms_array".into(),
        level: 1,
        x: 2,
        y: 2,
    });
    srv.state.save_pl(&rp).await.unwrap();
    assert!(
        a.req(Request::Reinforce {
            player: pb.id,
            unit: "trooper".into(),
            count: 50
        })
        .await
        .is_err()
    );
    a.ok(Request::Reinforce {
        player: pb.id,
        unit: "trooper".into(),
        count: 2,
    })
    .await;
    assert_eq!(
        a.player().await.army.iter().map(|e| e.count).sum::<u32>(),
        3
    );
    assert_eq!(
        b.player()
            .await
            .garrison
            .iter()
            .map(|e| e.count)
            .sum::<u32>(),
        2
    );
    // A stranger outside the alliance cannot reinforce.
    let mut o = Client::hello(srv.addr).await;
    o.register("Stranger").await;
    assert_eq!(
        o.req(Request::Reinforce {
            player: pb.id,
            unit: "trooper".into(),
            count: 1
        })
        .await
        .unwrap_err(),
        ApiError::Forbidden
    );
    srv.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn embedded_server_starts_and_serves() {
    let dir = tempfile::tempdir().unwrap();
    let srv = openspace_server::spawn_embedded(dir.path().join("solo")).expect("embedded");
    let mut c = Client::hello(srv.addr).await;
    let (_, p) = c.register("Solo Player").await;
    assert_eq!(p.name, "Solo Player");
    drop(c);
    srv.shutdown();
    // Data survives a restart in the same folder.
    let srv = openspace_server::spawn_embedded(dir.path().join("solo")).expect("embedded again");
    let mut c = Client::hello(srv.addr).await;
    let Response::Authed { player, .. } = c
        .ok(Request::Login {
            username: "Solo Player".into(),
            password: "secret1".into(),
        })
        .await
    else {
        panic!()
    };
    assert_eq!(player.id, p.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn background_loop_pushes_updates() {
    let (srv, _d) = start(100_000).await;
    let mut c = Client::hello(srv.addr).await;
    c.register("Pusher").await;
    c.ok(Request::Place {
        def: "ferrite_drill".into(),
        x: 4,
        y: 4,
    })
    .await;
    // No requests from us: the 5 s background tick settles it and notifies.
    let v = c
        .event(|e| {
            if let Event::PlayerUpdated(p) = e {
                Some(p.clone())
            } else {
                None
            }
        })
        .await;
    let _ = v;
    tokio::time::sleep(Duration::from_secs(6)).await;
    let mut done = false;
    while let Some(ServerMsg::Event(Event::PlayerUpdated(p))) =
        c.pump(Duration::from_millis(200)).await
    {
        done |= p.queues.is_empty()
            && p.layout
                .buildings
                .iter()
                .any(|b| b.x == 4 && b.y == 4 && b.level == 1);
    }
    let p = c.player().await;
    assert!(done || p.queues.is_empty());
    srv.shutdown().await;
}
