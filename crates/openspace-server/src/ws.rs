//! HTTP/WebSocket front end.

use crate::game::{self, Ctx};
use crate::state::AppState;
use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use openspace_proto::*;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::mpsc;

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(WS_PATH, get(ws_handler))
        .route("/", get(|| async { "OpenSpace server" }))
        .with_state(state)
}

async fn ws_handler(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    let ip = addr.ip();
    let limit = state.cfg.max_connections_per_ip;
    {
        let mut counts = state.ip_counts.lock().unwrap();
        let n = counts.entry(ip).or_insert(0);
        // Loopback is exempt so local solo play and tests are never throttled.
        if limit > 0 && *n >= limit && !ip.is_loopback() {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        *n += 1;
    }
    ws.max_message_size(8 * 1024 * 1024)
        .on_upgrade(move |socket| async move {
            connection(state.clone(), socket).await;
            let mut counts = state.ip_counts.lock().unwrap();
            if let Some(n) = counts.get_mut(&ip) {
                *n = n.saturating_sub(1);
            }
        })
}

async fn connection(state: Arc<AppState>, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<ServerMsg>();
    let conn_id = state.new_conn_id();
    let writer = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if sink
                .send(Message::Binary(encode(&msg).into()))
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let mut ctx = Ctx {
        conn_id,
        hello: false,
        player: None,
        tx: tx.clone(),
    };
    while let Some(Ok(msg)) = stream.next().await {
        let bytes = match msg {
            Message::Binary(b) => b,
            Message::Close(_) => break,
            _ => continue,
        };
        let Ok(cm) = decode::<ClientMsg>(&bytes) else {
            tracing::debug!("undecodable message");
            continue;
        };
        let result = game::handle(&state, &mut ctx, cm.req).await;
        if tx.send(ServerMsg::Response { id: cm.id, result }).is_err() {
            break;
        }
    }
    state.conns.lock().unwrap().remove(&conn_id);
    drop(tx);
    drop(ctx);
    writer.abort();
}
