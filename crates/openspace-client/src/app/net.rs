//! Networking: a dedicated thread running a tokio runtime and a WebSocket
//! client, bridged to the game through channels.

use crossbeam_channel::{Receiver, Sender};
use futures_util::{SinkExt, StreamExt};
use openspace_proto::{ClientMsg, PROTOCOL_VERSION, Request, ServerMsg, WS_PATH, decode, encode};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;

enum NetCmd {
    Connect { url: String, epoch: u64 },
    Send(Vec<u8>),
    Close,
}

/// Something that happened on the connection. `epoch` identifies the connection
/// attempt so stale events from an old socket can be ignored.
#[derive(Debug)]
pub enum NetEvent {
    Connected { epoch: u64 },
    Failed { epoch: u64, err: String },
    Closed { epoch: u64, reason: String },
    Msg { epoch: u64, msg: Box<ServerMsg> },
}

pub struct NetClient {
    cmd_tx: UnboundedSender<NetCmd>,
    ev_rx: Receiver<NetEvent>,
    pub epoch: u64,
    next_id: u32,
}

/// Normalise "host", "host:port" or a full ws:// URL into a WebSocket URL.
pub fn ws_url(addr: &str) -> String {
    let a = addr.trim();
    if a.starts_with("ws://") || a.starts_with("wss://") {
        return a.to_string();
    }
    let hostport = if a.contains(':') && !a.ends_with(']') || a.starts_with('[') && a.contains("]:")
    {
        a.to_string()
    } else {
        format!("{a}:{}", openspace_proto::DEFAULT_PORT)
    };
    format!("ws://{hostport}{WS_PATH}")
}

impl NetClient {
    pub fn spawn() -> Self {
        let (cmd_tx, cmd_rx) = unbounded_channel();
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
        std::thread::Builder::new()
            .name("openspace-net".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt.block_on(manager(cmd_rx, ev_tx)),
                    Err(e) => eprintln!("failed to start network runtime: {e}"),
                }
            })
            .expect("spawn net thread");
        NetClient {
            cmd_tx,
            ev_rx,
            epoch: 0,
            next_id: 1,
        }
    }

    pub fn connect(&mut self, addr: &str) {
        self.epoch += 1;
        let _ = self.cmd_tx.send(NetCmd::Connect {
            url: ws_url(addr),
            epoch: self.epoch,
        });
    }

    pub fn close(&mut self) {
        self.epoch += 1;
        let _ = self.cmd_tx.send(NetCmd::Close);
    }

    /// Queue a request; returns its id.
    pub fn send(&mut self, req: Request) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let _ = self
            .cmd_tx
            .send(NetCmd::Send(encode(&ClientMsg { id, req })));
        id
    }

    pub fn hello(&mut self) -> u32 {
        self.send(Request::Hello {
            protocol: PROTOCOL_VERSION,
            client: format!("openspace-client/{}", env!("CARGO_PKG_VERSION")),
        })
    }

    /// Drain events for the current connection generation.
    pub fn poll(&self) -> Vec<NetEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.ev_rx.try_recv() {
            let g = match &ev {
                NetEvent::Connected { epoch }
                | NetEvent::Failed { epoch, .. }
                | NetEvent::Closed { epoch, .. }
                | NetEvent::Msg { epoch, .. } => *epoch,
            };
            if g == self.epoch {
                out.push(ev);
            }
        }
        out
    }
}

async fn manager(mut rx: UnboundedReceiver<NetCmd>, ev_tx: Sender<NetEvent>) {
    let mut out_tx: Option<UnboundedSender<Vec<u8>>> = None;
    let mut task: Option<tokio::task::JoinHandle<()>> = None;
    while let Some(cmd) = rx.recv().await {
        match cmd {
            NetCmd::Connect { url, epoch } => {
                if let Some(t) = task.take() {
                    t.abort();
                }
                let (otx, orx) = unbounded_channel();
                out_tx = Some(otx);
                task = Some(tokio::spawn(connection(url, epoch, orx, ev_tx.clone())));
            }
            NetCmd::Send(bytes) => {
                if let Some(o) = &out_tx {
                    let _ = o.send(bytes);
                }
            }
            NetCmd::Close => {
                out_tx = None;
                if let Some(t) = task.take() {
                    t.abort();
                }
            }
        }
    }
}

async fn connection(
    url: String,
    epoch: u64,
    mut orx: UnboundedReceiver<Vec<u8>>,
    ev_tx: Sender<NetEvent>,
) {
    let connect = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        tokio_tungstenite::connect_async(url.as_str()),
    )
    .await;
    let ws = match connect {
        Err(_) => {
            let _ = ev_tx.send(NetEvent::Failed {
                epoch,
                err: format!("timed out connecting to {url}"),
            });
            return;
        }
        Ok(Err(e)) => {
            let _ = ev_tx.send(NetEvent::Failed {
                epoch,
                err: format!("{e}"),
            });
            return;
        }
        Ok(Ok((ws, _))) => ws,
    };
    let _ = ev_tx.send(NetEvent::Connected { epoch });
    let (mut sink, mut stream) = ws.split();
    let reason = loop {
        tokio::select! {
            m = stream.next() => match m {
                Some(Ok(Message::Binary(b))) => match decode::<ServerMsg>(&b) {
                    Ok(msg) => {
                        let _ = ev_tx.send(NetEvent::Msg { epoch, msg: Box::new(msg) });
                    }
                    Err(e) => break format!("bad frame from server: {e}"),
                },
                Some(Ok(Message::Close(_))) | None => break "connection closed by server".to_string(),
                Some(Ok(_)) => {}
                Some(Err(e)) => break format!("{e}"),
            },
            o = orx.recv() => match o {
                Some(bytes) => {
                    if let Err(e) = sink.send(Message::Binary(bytes.into())).await {
                        break format!("send failed: {e}");
                    }
                }
                None => return,
            },
        }
    };
    let _ = ev_tx.send(NetEvent::Closed { epoch, reason });
}

#[cfg(test)]
mod tests {
    use super::*;
    use openspace_proto::{Event, Response};

    #[test]
    fn codec_roundtrip() {
        let m = ClientMsg {
            id: 9,
            req: Request::Place {
                def: "railgun".into(),
                x: 3,
                y: 4,
            },
        };
        assert_eq!(decode::<ClientMsg>(&encode(&m)).unwrap(), m);
        let s = ServerMsg::Event(Event::Notice("hello".into()));
        let back: ServerMsg = decode(&encode(&s)).unwrap();
        assert!(matches!(back, ServerMsg::Event(Event::Notice(t)) if t == "hello"));
        let r = ServerMsg::Response {
            id: 3,
            result: Ok(Response::Ok),
        };
        assert!(matches!(
            decode::<ServerMsg>(&encode(&r)).unwrap(),
            ServerMsg::Response {
                id: 3,
                result: Ok(Response::Ok)
            }
        ));
        assert!(decode::<ServerMsg>(&[0xFF, 0xFF, 0xFF]).is_err());
    }

    #[test]
    fn url_normalisation() {
        assert_eq!(ws_url("127.0.0.1:7878"), "ws://127.0.0.1:7878/ws");
        assert_eq!(ws_url("example.org"), "ws://example.org:7878/ws");
        assert_eq!(ws_url("ws://a:1/ws"), "ws://a:1/ws");
    }

    #[test]
    fn connect_failure_is_reported() {
        let mut c = NetClient::spawn();
        c.connect("127.0.0.1:1");
        for _ in 0..100 {
            for ev in c.poll() {
                if let NetEvent::Failed { .. } = ev {
                    return;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("no failure event");
    }
}
