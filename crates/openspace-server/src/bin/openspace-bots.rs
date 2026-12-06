//! Load-test client: simulates many bot players against a running server.
//!
//!     openspace-bots --server ws://127.0.0.1:7878/ws --bots 20 --rounds 30
//!
//! Build with `--features bots`.

#[path = "../../tests/common/bot.rs"]
mod bot;

use bot::Bot;
use clap::Parser;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "openspace-bots", about = "Scripted bot players for load tests")]
struct Cli {
    #[arg(long, default_value = "ws://127.0.0.1:7878/ws")]
    server: String,
    #[arg(long, default_value_t = 10)]
    bots: usize,
    #[arg(long, default_value_t = 20)]
    rounds: usize,
    /// Pause between rounds in milliseconds (the real server's clock is not warped).
    #[arg(long, default_value_t = 1000)]
    pause_ms: u64,
    /// Prefix for bot account names.
    #[arg(long, default_value = "Bot")]
    prefix: String,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let t0 = Instant::now();
    let tag = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs()
        % 100_000;
    let mut bots = Vec::new();
    for i in 0..cli.bots {
        let name = format!("{}{}x{}", cli.prefix, tag, i);
        let mut b = Bot::connect(&cli.server, &name, i)
            .await
            .map_err(anyhow::Error::msg)?;
        b.register("botpass1").await.map_err(anyhow::Error::msg)?;
        bots.push(b);
    }
    println!("registered {} bots in {:?}", bots.len(), t0.elapsed());
    for r in 0..cli.rounds {
        futures_util::future::join_all(bots.iter_mut().map(|b| b.round(r))).await;
        let attacks: usize = bots.iter().map(|b| b.stats.attacks.len()).sum();
        let internal: usize = bots.iter().map(|b| b.stats.internal.len()).sum();
        println!(
            "round {r}: {attacks} attacks, {internal} internal errors, {:?}",
            t0.elapsed()
        );
        tokio::time::sleep(Duration::from_millis(cli.pause_ms)).await;
    }
    let mut desyncs = 0;
    for b in &mut bots {
        for m in b.verify_replays().await {
            println!("REPLAY MISMATCH {m}");
        }
        desyncs += b.stats.attacks.iter().filter(|a| !a.hash_matched).count();
        for m in &b.stats.invariant_violations {
            println!("INVARIANT {m}");
        }
        for m in &b.stats.internal {
            println!("INTERNAL {}: {m}", b.name);
        }
    }
    let reqs: u64 = bots.iter().map(|b| b.stats.requests).sum();
    let slowest = bots
        .iter()
        .map(|b| b.stats.max_request_ms)
        .max()
        .unwrap_or(0);
    println!(
        "done in {:?}: {reqs} requests, slowest {slowest} ms, {desyncs} desyncs",
        t0.elapsed()
    );
    Ok(())
}
