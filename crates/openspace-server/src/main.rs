use clap::{Parser, Subcommand};
use openspace_server::config::{DEFAULT_CONFIG_TOML, ServerConfig};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "openspace-server", version, about = "OpenSpace game server")]
struct Cli {
    /// Path to the configuration file.
    #[arg(long, short, default_value = "server.toml", global = true)]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write a commented default configuration file.
    InitConfig {
        #[arg(default_value = "server.toml")]
        path: PathBuf,
    },
    /// Administration commands that operate directly on the database.
    #[command(subcommand)]
    Admin(Admin),
}

#[derive(Subcommand)]
enum Admin {
    GrantShards { name: String, n: i64 },
    Ban { name: String },
    ListPlayers,
}

fn load_config(path: &std::path::Path) -> anyhow::Result<ServerConfig> {
    if path.exists() {
        ServerConfig::load(path)
    } else {
        tracing::warn!(
            "{} not found, using defaults (run `init-config` to create it)",
            path.display()
        );
        Ok(ServerConfig::default())
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let cli = Cli::parse();
    match cli.command {
        None => openspace_server::serve(load_config(&cli.config)?).await,
        Some(Cmd::InitConfig { path }) => {
            anyhow::ensure!(!path.exists(), "{} already exists", path.display());
            std::fs::write(&path, DEFAULT_CONFIG_TOML)?;
            println!("wrote {}", path.display());
            Ok(())
        }
        Some(Cmd::Admin(a)) => {
            let cfg = load_config(&cli.config)?;
            let db = openspace_server::db::Db::connect(&cfg.database_url).await?;
            match a {
                Admin::GrantShards { name, n } => {
                    openspace_server::admin::grant_shards(&db, &name, n).await
                }
                Admin::Ban { name } => openspace_server::admin::ban(&db, &name).await,
                Admin::ListPlayers => openspace_server::admin::list_players(&db).await,
            }
        }
    }
}
