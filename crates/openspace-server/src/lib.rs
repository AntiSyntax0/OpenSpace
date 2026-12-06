//! OpenSpace game server.
//!
//! Embed it with [`spawn_embedded`] for solo play, or run it standalone with
//! [`serve`] (see the `openspace-server` binary).

pub mod admin;
pub mod config;
pub mod db;
pub mod game;
pub mod model;
pub mod npc;
pub mod state;
pub mod world;
pub mod ws;

pub use config::{EventsConfig, NpcConfig, ServerConfig, ShardsConfig};

use openspace_data::Content;
use state::AppState;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::oneshot;

/// A running server inside the current tokio runtime.
pub struct RunningServer {
    pub addr: SocketAddr,
    pub state: Arc<AppState>,
    shutdown: Option<oneshot::Sender<()>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl RunningServer {
    /// Stop accepting connections and end background work.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        // Open WebSockets would keep a graceful shutdown waiting, so give it
        // a moment and then cut everything off.
        for t in self.tasks.drain(..) {
            t.abort();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), t).await;
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// Connect to the database, set up the world and start listening.
pub async fn start(config: ServerConfig) -> anyhow::Result<RunningServer> {
    let content = match &config.content_dir {
        Some(dir) => Content::load_dir(dir)?,
        None => Content::builtin(),
    };
    let db = db::Db::connect(&config.database_url).await?;
    let listener = tokio::net::TcpListener::bind(&config.bind).await?;
    let addr = listener.local_addr()?;
    let state = AppState::new(config, content, db);
    world::ensure_sectors(&state)
        .await
        .map_err(|e| anyhow::anyhow!("world setup: {:?}", e.0))?;
    world::ensure_outposts(&state)
        .await
        .map_err(|e| anyhow::anyhow!("outpost setup: {:?}", e.0))?;
    game::sweep_expired_battles(&state, state::now())
        .await
        .map_err(|e| anyhow::anyhow!("battle sweep: {:?}", e.0))?;

    let (tx, rx) = oneshot::channel::<()>();
    let app = ws::router(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let server = tokio::spawn(async move {
        let r = axum::serve(listener, app).with_graceful_shutdown(async {
            let _ = rx.await;
        });
        if let Err(e) = r.await {
            tracing::error!("server error: {e}");
        }
    });
    let st = state.clone();
    let ticker = tokio::spawn(async move {
        let mut iv = tokio::time::interval(std::time::Duration::from_secs(5));
        loop {
            iv.tick().await;
            if let Err(e) = world::tick(&st).await {
                tracing::warn!("background tick failed: {:?}", e.0);
            }
        }
    });
    tracing::info!("OpenSpace server listening on {addr}");
    Ok(RunningServer {
        addr,
        state,
        shutdown: Some(tx),
        tasks: vec![server, ticker],
    })
}

/// Run the server until ctrl-c.
pub async fn serve(config: ServerConfig) -> anyhow::Result<()> {
    let server = start(config).await?;
    tokio::signal::ctrl_c().await?;
    tracing::info!("shutting down");
    server.shutdown().await;
    Ok(())
}

/// A server running on its own thread and tokio runtime (for solo play).
pub struct EmbeddedServer {
    pub addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl EmbeddedServer {
    /// Stop the server and wait for its thread (also done on drop).
    pub fn shutdown(self) {}
}

impl Drop for EmbeddedServer {
    fn drop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Start a server for local solo play on its own thread + tokio runtime.
/// Binds 127.0.0.1:0, uses a SQLite file inside `data_dir`, enables NPCs and
/// open registration.
pub fn spawn_embedded(data_dir: PathBuf) -> anyhow::Result<EmbeddedServer> {
    std::fs::create_dir_all(&data_dir)?;
    let db_path = data_dir.join("openspace.db");
    let config = ServerConfig {
        name: "Solo".into(),
        bind: "127.0.0.1:0".into(),
        database_url: format!(
            "sqlite://{}?mode=rwc",
            db_path.to_string_lossy().replace('\\', "/")
        ),
        open_registration: true,
        max_connections_per_ip: 0,
        // Solo play: fill the sector quickly.
        npc: NpcConfig {
            director_interval_secs: 10,
            ..NpcConfig::default()
        },
        ..ServerConfig::default()
    };
    let (addr_tx, addr_rx) = std::sync::mpsc::channel::<anyhow::Result<SocketAddr>>();
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let thread = std::thread::Builder::new()
        .name("openspace-embedded".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = addr_tx.send(Err(e.into()));
                    return;
                }
            };
            rt.block_on(async move {
                match start(config).await {
                    Ok(server) => {
                        let _ = addr_tx.send(Ok(server.addr));
                        let _ = stop_rx.await;
                        server.shutdown().await;
                    }
                    Err(e) => {
                        let _ = addr_tx.send(Err(e));
                    }
                }
            });
        })?;
    let addr = addr_rx
        .recv()
        .map_err(|_| anyhow::anyhow!("embedded server thread died"))??;
    Ok(EmbeddedServer {
        addr,
        stop: Some(stop_tx),
        thread: Some(thread),
    })
}
