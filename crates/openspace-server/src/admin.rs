//! Offline admin commands that work directly on the database.

use crate::args;
use crate::db::Db;

pub async fn grant_shards(db: &Db, name: &str, n: i64) -> anyhow::Result<()> {
    let rows = db
        .exec(
            "UPDATE players SET shards = shards + $1 WHERE name_key=$2",
            args![n, name.to_lowercase()],
        )
        .await?;
    anyhow::ensure!(rows > 0, "no such player: {name}");
    println!("granted {n} shards to {name}");
    Ok(())
}

pub async fn ban(db: &Db, name: &str) -> anyhow::Result<()> {
    let rows = db
        .exec(
            "UPDATE players SET banned=1 WHERE name_key=$1",
            args![name.to_lowercase()],
        )
        .await?;
    anyhow::ensure!(rows > 0, "no such player: {name}");
    db.exec(
        "DELETE FROM sessions WHERE player_id IN (SELECT id FROM players WHERE name_key=$1)",
        args![name.to_lowercase()],
    )
    .await?;
    println!("banned {name}");
    Ok(())
}

pub async fn list_players(db: &Db) -> anyhow::Result<()> {
    let rows = db
        .all(
            "SELECT id, name, level, xp, shards, banned, is_npc FROM players ORDER BY id",
            args![],
        )
        .await?;
    println!(
        "{:>5}  {:<20} {:>5} {:>9} {:>7}  flags",
        "id", "name", "level", "xp", "shards"
    );
    for r in rows {
        let mut flags = String::new();
        if r.b("banned") {
            flags.push_str("banned ");
        }
        if r.b("is_npc") {
            flags.push_str("npc");
        }
        println!(
            "{:>5}  {:<20} {:>5} {:>9} {:>7}  {}",
            r.i("id"),
            r.s("name"),
            r.i("level"),
            r.i("xp"),
            r.i("shards"),
            flags
        );
    }
    Ok(())
}
