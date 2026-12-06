//! End-to-end: scripted bot players play the whole game over the real
//! WebSocket protocol while the NPC director and world events run, with the
//! server clock warped forward so many game hours pass in seconds.

#[path = "common/bot.rs"]
mod bot;

use bot::{Bot, housing};
use openspace_proto::*;
use openspace_server::state::{advance_clock, now};
use openspace_server::{EventsConfig, NpcConfig, RunningServer, ServerConfig, args, npc};
use std::time::Instant;

const SHIELD_SECS: i64 = 7200;
const ROUND_SECS: i64 = 3600;

fn env_usize(k: &str, d: usize) -> usize {
    std::env::var(k)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(d)
}

struct World {
    srv: RunningServer,
    dir: tempfile::TempDir,
}

async fn start_world(density: u32, outposts: u32) -> World {
    let dir = tempfile::tempdir().unwrap();
    // Content override: a short newbie shield so commanders can raid bots.
    let content_dir = dir.path().join("content");
    std::fs::create_dir_all(&content_dir).unwrap();
    let balance = openspace_data::BUILTIN_BALANCE.replace(
        "newbie_shield_secs: 259200",
        &format!("newbie_shield_secs: {SHIELD_SECS}"),
    );
    assert!(balance.contains(&format!("newbie_shield_secs: {SHIELD_SECS}")));
    std::fs::write(content_dir.join("balance.ron"), balance).unwrap();
    let cfg = ServerConfig {
        bind: "127.0.0.1:0".into(),
        database_url: openspace_server::db::sqlite_url(&dir.path().join("e2e.db")),
        content_dir: Some(content_dir),
        time_scale_pct: 20_000,
        max_connections_per_ip: 0,
        initial_sectors: 1,
        npc: NpcConfig {
            director_interval_secs: 2,
            target_density: density,
            outposts_per_sector: outposts,
            commander_aggression_pct: 100,
            batch_size: 60,
            chat_interval_secs: 0,
            ..NpcConfig::default()
        },
        events: EventsConfig::default(),
        ..ServerConfig::default()
    };
    World {
        srv: openspace_server::start(cfg).await.expect("server starts"),
        dir,
    }
}

async fn count(srv: &RunningServer, sql: &str) -> i64 {
    srv.state.db.count(sql, args![]).await.unwrap()
}

async fn npc_count(srv: &RunningServer) -> i64 {
    count(srv, "SELECT COUNT(*) FROM bases WHERE kind=1").await
}

struct Report {
    rounds: usize,
    bots: usize,
    elapsed: std::time::Duration,
    requests: u64,
    slowest_ms: u128,
    attacks: usize,
    outpost_attacks: usize,
    npc_raids_on_bots: i64,
    errors: std::collections::BTreeMap<String, u64>,
    stars: [u32; 4],
    db_bytes: u64,
}

async fn run_scenario(n_bots: usize, rounds: usize, density: u32, outposts: u32) -> Report {
    let t0 = Instant::now();
    let w = start_world(density, outposts).await;
    let srv = &w.srv;
    let st = &srv.state;
    let url = format!("ws://{}{}", srv.addr, WS_PATH);
    let t_start = now();

    // --- NPC commanders fill the sector before anybody arrives -------------
    for i in 0..(density as i64 / 8 + 3) {
        npc::run_director(st, now() + i).await.unwrap();
    }
    let initial_npcs = npc_count(srv).await;
    assert_eq!(initial_npcs, density as i64, "sector not filled by NPCs");

    // --- bots register -------------------------------------------------------
    let mut bots: Vec<Bot> = Vec::new();
    for i in 0..n_bots {
        let mut b = Bot::connect(&url, &format!("Bot{i}"), i).await.unwrap();
        // The override content must have been fetched (fingerprint differs).
        assert_ne!(
            b.content.balance.newbie_shield_secs,
            openspace_data::Content::builtin()
                .balance
                .newbie_shield_secs
        );
        b.register("botpass1").await.unwrap();
        bots.push(b);
    }
    // Commanders step aside, one per sector per run.
    let mut counts = vec![];
    for i in 0..(n_bots as i64 + 3) {
        npc::run_director(st, now() + 100 + i).await.unwrap();
        counts.push(npc_count(srv).await);
    }
    let expect = (density as i64 - n_bots as i64).max(0);
    let final_npcs = *counts.last().unwrap();
    assert!(
        final_npcs < initial_npcs,
        "NPC count did not drop: {counts:?}"
    );
    // With one sector the count is exact; bigger runs spill into new sectors.
    let strict = n_bots <= 16;
    if strict {
        assert_eq!(final_npcs, expect, "NPC counts {counts:?}");
    }

    // --- the game loop -------------------------------------------------------
    for r in 0..rounds {
        if r == 2 {
            // Founding an alliance costs far more than a starting base earns
            // in a few hours; give the founder(s) a loan.
            for b in bots.iter().filter(|b| b.idx % 5 == 0) {
                let id = b.view.as_ref().unwrap().id;
                st.db
                    .exec(
                        "UPDATE players SET ferrite=ferrite+20000, helium3=helium3+10000 WHERE id=$1",
                        args![id],
                    )
                    .await
                    .unwrap();
            }
        }
        let tr = Instant::now();
        futures_util::future::join_all(bots.iter_mut().map(|b| b.round(r))).await;
        let t_bots = tr.elapsed();
        advance_clock(ROUND_SECS);
        npc::run_director(st, now()).await.unwrap();
        openspace_server::world::tick(st).await.unwrap();
        if std::env::var("E2E_TRACE").is_ok() {
            eprintln!("round {r}: bots {t_bots:?}, total {:?}", tr.elapsed());
        }
    }
    let elapsed_play = t0.elapsed();
    for b in &mut bots {
        b.refresh().await;
    }

    // --- assertions: progression ----------------------------------------------
    let hours = (now() - t_start) / 3600;
    assert!(hours >= rounds as i64, "only {hours} game hours passed");
    for b in &bots {
        let v = b.view.as_ref().unwrap();
        let core = b.core_level();
        assert!(
            core > b.start_core,
            "{} core stayed {core} (level {}, res {:?}, queue {:?}, errors {:?})",
            b.name,
            v.level,
            v.resources,
            v.queues,
            b.stats.errors
        );
        assert!(
            v.level > b.start_level,
            "{} player level stayed {}",
            b.name,
            v.level
        );
        assert!(b.stats.spent != Resources::ZERO, "{} spent nothing", b.name);
        assert!(v.production_per_hour.ferrite > 0);
        assert!(v.daily_available || b.stats.daily_claims >= 1);
        assert!(b.stats.transport.is_empty(), "{:?}", b.stats.transport);
        assert!(
            b.stats.invariant_violations.is_empty(),
            "{:?}",
            b.stats.invariant_violations
        );
        assert!(
            b.stats.internal.is_empty(),
            "{} got Internal: {:?}",
            b.name,
            b.stats.internal
        );
        assert!(housing(&b.content, &v.army) <= v.army_capacity);
    }

    // --- battles: hashes, loot, stars -----------------------------------------
    let attacks: Vec<bot::AttackRec> = bots
        .iter()
        .flat_map(|b| b.stats.attacks.iter().cloned())
        .collect();
    assert!(!attacks.is_empty(), "bots never attacked");
    assert!(
        attacks.iter().all(|a| a.hash_matched),
        "client/server desync: {:?}",
        attacks
            .iter()
            .filter(|a| !a.hash_matched)
            .collect::<Vec<_>>()
    );
    assert!(
        attacks.iter().any(|a| a.loot != Resources::ZERO),
        "no raid ever looted anything"
    );
    let outpost_attacks: Vec<_> = attacks.iter().filter(|a| a.outpost).collect();
    assert!(
        outpost_attacks.iter().any(|a| a.stars > 0),
        "no outpost raid earned a star ({} raids)",
        outpost_attacks.len()
    );
    assert!(
        attacks.iter().all(|a| a.commands > 0),
        "a raid sent no commands"
    );

    // --- replays re-simulate identically ----------------------------------------
    let mut checked = 0;
    for b in &mut bots {
        let bad = b.verify_replays().await;
        assert!(bad.is_empty(), "{bad:?}");
        checked += b.stats.replays_checked;
    }
    assert!(checked > 0);

    // --- NPC raids ---------------------------------------------------------------
    let npc_raids = count(
        srv,
        "SELECT COUNT(*) FROM battles bt JOIN players a ON a.id=bt.attacker_id \
         JOIN players d ON d.id=bt.defender_id WHERE a.is_npc=1 AND d.is_npc=0 AND bt.status=1",
    )
    .await;
    assert!(npc_raids > 0, "no NPC commander ever raided a bot");
    assert!(
        bots.iter().any(|b| !b.stats.attacked_by.is_empty()),
        "no bot received an Attacked event"
    );
    // NPC raids respect the newbie shield (for bots that never dropped it by
    // attacking a human themselves).
    for b in bots
        .iter()
        .filter(|b| !b.stats.attacks.iter().any(|a| a.pvp_human))
    {
        let id = b.view.as_ref().unwrap().id;
        let early = srv
            .state
            .db
            .count(
                "SELECT COUNT(*) FROM battles bt JOIN players a ON a.id=bt.attacker_id \
                 JOIN players d ON d.id=bt.defender_id \
                 WHERE a.is_npc=1 AND bt.defender_id=$1 AND bt.started_at < d.created_at + $2",
                args![id, SHIELD_SECS],
            )
            .await
            .unwrap();
        assert_eq!(early, 0, "{} was raided under the newbie shield", b.name);
    }

    edge_cases(srv, &url).await;

    // --- database health ---------------------------------------------------------
    openspace_server::game::sweep_expired_battles(st, now() + 10_000)
        .await
        .unwrap();
    assert_eq!(
        count(srv, "SELECT COUNT(*) FROM battles WHERE status=0").await,
        0,
        "battles never resolved"
    );
    assert_eq!(
        count(srv, "SELECT COUNT(*) FROM bases WHERE locked_until>0").await,
        0,
        "locks not released"
    );
    assert_eq!(
        count(
            srv,
            "SELECT COUNT(*) FROM players WHERE ferrite<0 OR helium3<0 OR plasma<0 OR shards<0 OR xp<0"
        )
        .await,
        0,
        "negative values"
    );
    assert!(count(srv, "SELECT COUNT(*) FROM alliances WHERE is_npc=0").await >= 1);
    assert!(count(srv, "SELECT COUNT(*) FROM chat").await > 0);
    // Every bot is on a base in the sector; commanders never exceed the target.
    if strict {
        assert!(npc_count(srv).await <= expect);
    }

    let _ = elapsed_play;
    let db_bytes = std::fs::metadata(w.dir.path().join("e2e.db"))
        .map(|m| m.len())
        .unwrap_or(0);
    let wal = std::fs::metadata(w.dir.path().join("e2e.db-wal"))
        .map(|m| m.len())
        .unwrap_or(0);
    Report {
        rounds,
        bots: n_bots,
        elapsed: t0.elapsed(),
        requests: bots.iter().map(|b| b.stats.requests).sum(),
        slowest_ms: bots
            .iter()
            .map(|b| b.stats.max_request_ms)
            .max()
            .unwrap_or(0),
        attacks: attacks.len(),
        outpost_attacks: outpost_attacks.len(),
        npc_raids_on_bots: npc_raids,
        errors: {
            let mut m = std::collections::BTreeMap::new();
            for b in &bots {
                for (k, v) in &b.stats.errors {
                    *m.entry(k.clone()).or_default() += v;
                }
            }
            m
        },
        stars: {
            let mut s = [0u32; 4];
            for a in &attacks {
                s[a.stars as usize] += 1;
            }
            s
        },
        db_bytes: db_bytes + wal,
    }
}

/// Protocol edge cases around battles: busy targets, forged hashes, double
/// finish, abandoned battles (swept after expiry, army returns).
async fn edge_cases(srv: &RunningServer, url: &str) {
    let st = &srv.state;
    let mut a = Bot::connect(url, "EdgeA", 900).await.unwrap();
    a.register("botpass1").await.unwrap();
    let mut b = Bot::connect(url, "EdgeB", 901).await.unwrap();
    b.register("botpass1").await.unwrap();
    let id_a = a.view.as_ref().unwrap().id;
    let army = r#"[{"unit":"trooper","level":1,"count":40}]"#;
    st.db
        .exec("UPDATE players SET army=$1 WHERE id=$2", args![army, id_a])
        .await
        .unwrap();
    a.refresh().await;
    let sector = a.view.as_ref().unwrap().sector;
    let Ok(Response::Sector(sv)) = a.call(Request::GetSector { sector }).await else {
        panic!()
    };
    let mut outposts: Vec<_> = sv
        .slots
        .iter()
        .filter_map(|s| s.base.clone())
        .filter(|b| b.attackable && matches!(b.kind, BaseKind::Outpost { .. }))
        .collect();
    outposts.sort_by_key(|b| b.level);
    assert!(outposts.len() >= 2);
    // Start one attack; the target is busy for everybody else.
    let Ok(Response::AttackStarted(s1)) = a
        .call(Request::StartAttack {
            base: outposts[0].base,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(
        b.call(Request::StartAttack {
            base: outposts[0].base
        })
        .await
        .unwrap_err(),
        ApiError::TargetBusy
    );
    // No units left at home while the army is out.
    assert!(matches!(
        a.call(Request::StartAttack {
            base: outposts[1].base
        })
        .await,
        Err(ApiError::Invalid(_))
    ));
    // Wrong hash: still resolved, flagged as a desync.
    let plan = openspace_npc::plan_raid(
        &a.content,
        &s1.setup.defender_layout,
        &s1.setup.attacker_army,
        3,
    );
    let Ok(Response::AttackResult(r)) = a
        .call(Request::FinishAttack {
            battle: s1.battle,
            commands: plan.clone(),
            end_tick: None,
            client_hash: 0xDEAD,
        })
        .await
    else {
        panic!()
    };
    assert!(!r.hash_matched);
    // Finishing twice is rejected; someone else's battle is forbidden.
    assert!(matches!(
        a.call(Request::FinishAttack {
            battle: s1.battle,
            commands: plan,
            end_tick: None,
            client_hash: 0
        })
        .await,
        Err(ApiError::Invalid(_))
    ));
    assert_eq!(
        b.call(Request::FinishAttack {
            battle: s1.battle,
            commands: vec![],
            end_tick: None,
            client_hash: 0
        })
        .await
        .unwrap_err(),
        ApiError::Forbidden
    );
    // Abandon a battle: after it expires the sweep frees the target and returns the army.
    let mut home = {
        let ar = a.view_army().await;
        housing(&a.content, &ar)
    };
    if home == 0 {
        // Every unit may have died in the previous battle: train a fresh squad.
        let _ = a
            .call(Request::Train {
                unit: "trooper".into(),
                count: 3,
            })
            .await;
        if let Some(p) = a.refresh().await {
            let ids: Vec<_> = p.queues.iter().map(|q| q.id).collect();
            for id in ids {
                let _ = a.call(Request::SpeedUp { item: id }).await;
            }
        }
        let ar = a.view_army().await;
        home = housing(&a.content, &ar);
    }
    assert!(home > 0, "attacker has an army for the abandon test");
    let Ok(Response::AttackStarted(s2)) = a
        .call(Request::StartAttack {
            base: outposts[1].base,
        })
        .await
    else {
        panic!()
    };
    assert_eq!(
        {
            let ar = a.view_army().await;
            housing(&a.content, &ar)
        },
        0
    );
    advance_clock(s2.expires_at - now() + 5);
    openspace_server::world::tick(st).await.unwrap();
    assert_eq!(
        count(
            srv,
            &format!(
                "SELECT COUNT(*) FROM battles WHERE id={} AND status=2",
                s2.battle
            )
        )
        .await,
        1
    );
    assert!(
        {
            let ar = a.view_army().await;
            housing(&a.content, &ar)
        } > 0
    );
    assert_eq!(
        count(
            srv,
            &format!(
                "SELECT COUNT(*) FROM bases WHERE id={} AND locked_until>0",
                outposts[1].base
            )
        )
        .await,
        0
    );
    for bot in [&a, &b] {
        assert!(bot.stats.internal.is_empty(), "{:?}", bot.stats.internal);
    }
}

fn print(r: &Report) {
    println!(
        "E2E: {} bots x {} rounds in {:?}: {} requests (slowest {} ms), {} attacks ({} on outposts), {} NPC raids on bots, db {} KiB",
        r.bots,
        r.rounds,
        r.elapsed,
        r.requests,
        r.slowest_ms,
        r.attacks,
        r.outpost_attacks,
        r.npc_raids_on_bots,
        r.db_bytes / 1024
    );
    println!(
        "E2E: stars histogram (0..3): {:?}; expected API errors: {:?}",
        r.stars, r.errors
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bots_play_for_many_hours() {
    let r = run_scenario(env_usize("E2E_BOTS", 5), env_usize("E2E_ROUNDS", 30), 20, 8).await;
    print(&r);
    assert!(r.elapsed.as_secs() < 60, "too slow for CI: {:?}", r.elapsed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "stress test, run manually"]
async fn stress_fifty_bots() {
    let r = run_scenario(
        env_usize("E2E_BOTS", 50),
        env_usize("E2E_ROUNDS", 60),
        40,
        8,
    )
    .await;
    print(&r);
}
