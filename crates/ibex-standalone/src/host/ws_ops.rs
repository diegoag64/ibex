//! Feature-gated `+net` WebSocket client wired to `ibex-web-core/websocket` (`LLP 0019`).
//!
//! The standalone network thread owns sockets. Only the VM thread touches JS.

use super::EVENT_LOOP;
use super::event_loop::HostEvent;
use super::net_ops::{net_runtime_spawn, tls_config};
use futures_util::{SinkExt, StreamExt};
use ibex_vm::{Vm, VmError};
use ibex_web_core::{
    WsCapError, WsHostActions, install_websocket, set_websocket_host, ws_deliver_binary,
    ws_deliver_close, ws_deliver_failure, ws_deliver_open, ws_deliver_text, ws_deliver_written,
};
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue, Request};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::{Connector, connect_async_tls_with_config};

pub enum WsEvent {
    Open {
        id: u64,
        protocol: String,
    },
    Text {
        id: u64,
        text: String,
    },
    Binary {
        id: u64,
        bytes: Vec<u8>,
    },
    Written {
        id: u64,
        bytes: usize,
    },
    Close {
        id: u64,
        code: u16,
        reason: String,
        was_clean: bool,
    },
    Error {
        id: u64,
        message: String,
    },
}

// @ref LLP 0019.003#52-http-client — each VM starts assigning IDs at
// one. Keep the sender on the owning VM's action sink. Dropping that
// VM cancels even a transport waiting for a handshake or a blocked write.
struct Socket {
    out: mpsc::UnboundedSender<Message>,
    _lifetime: oneshot::Sender<()>,
}

#[derive(Default)]
struct StandaloneWsActions {
    sockets: HashMap<u64, Socket>,
}

type Fields = Vec<(String, String)>;

fn handshake(url: &str, protocols: Vec<String>, fields: Fields) -> Result<Request<()>, String> {
    let mut request = url.into_client_request().map_err(|e| e.to_string())?;
    let headers = request.headers_mut();
    // Leave framing and the upgrade handshake to tungstenite. Supplying
    // the offered protocols here also enables its response validation.
    for (name, value) in fields {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|e| e.to_string())?;
        if name.as_str().starts_with("sec-websocket-")
            || matches!(
                name.as_str(),
                "host" | "connection" | "upgrade" | "content-length" | "transfer-encoding"
            )
        {
            continue;
        }
        let bytes = value
            .chars()
            .map(u8::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        headers.append(
            name,
            HeaderValue::from_bytes(&bytes).map_err(|e| e.to_string())?,
        );
    }
    if !protocols.is_empty() {
        let list = HeaderValue::from_str(&protocols.join(", ")).map_err(|e| e.to_string())?;
        headers.insert("sec-websocket-protocol", list);
    }
    Ok(request)
}

struct Client {
    id: u64,
    events: Sender<HostEvent>,
    commands: mpsc::UnboundedReceiver<Message>,
}

impl Client {
    fn post(&self, event: WsEvent) -> Result<(), String> {
        self.events
            .send(HostEvent::Ws(event))
            .map_err(|_| "WebSocket host stopped".into())
    }

    async fn run(
        &mut self,
        url: String,
        protocols: Vec<String>,
        fields: Fields,
    ) -> Result<(u16, String), String> {
        let id = self.id;
        let request = handshake(&url, protocols, fields)?;
        let connector = if url.starts_with("wss:") {
            Some(Connector::Rustls(tls_config()?))
        } else {
            None
        };
        let connect = connect_async_tls_with_config(request, None, false, connector);
        let (mut socket, response) = tokio::select! {
            biased;
            _ = self.commands.recv() => return Err("Connection was closed before it was established".into()),
            result = timeout(Duration::from_secs(30), connect) => result
                .map_err(|_| "WebSocket connection timed out".to_owned())?
                .map_err(|e| e.to_string())?,
        };
        let protocol = response
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        self.post(WsEvent::Open { id, protocol })?;

        // @ref LLP 0019.003#52-http-client — a local close only initiates
        // the handshake. Report the peer's frame and acknowledge its close
        // before dropping the transport, including an empty close payload.
        let mut deadline = None;
        loop {
            tokio::select! {
                _ = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() =>
                    return Err("WebSocket close timed out".into()),
                cmd = self.commands.recv(), if deadline.is_none() => {
                    let Some(frame) = cmd else { return Err("WebSocket host stopped".into()) };
                    let bytes = frame.len();
                    let closing = frame.is_close();
                    socket.send(frame).await.map_err(|e| e.to_string())?;
                    if closing {
                        deadline = Some(Instant::now() + Duration::from_secs(30));
                    } else {
                        self.post(WsEvent::Written { id, bytes })?;
                    }
                }
                frame = socket.next() => {
                    let Some(frame) = frame else { return Err("WebSocket connection was lost".into()) };
                    match frame.map_err(|e| e.to_string())? {
                        Message::Text(text) => self.post(WsEvent::Text { id, text:text.to_string() })?,
                        Message::Binary(bytes) => self.post(WsEvent::Binary { id, bytes:bytes.to_vec() })?,
                        // Reading queues the protocol reply. Flush it once.
                        Message::Ping(_) => socket.flush().await.map_err(|e| e.to_string())?,
                        Message::Close(frame) => {
                            socket.flush().await.map_err(|e| e.to_string())?;
                            return Ok(frame.map_or((1005, String::new()), |f| (f.code.into(), f.reason.to_string())));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

impl StandaloneWsActions {
    fn start(&mut self, id: u64, url: String, protocols: Vec<String>, fields: Fields) {
        let (out, commands) = mpsc::unbounded_channel();
        let (lifetime, cancelled) = oneshot::channel();
        self.sockets.insert(
            id,
            Socket {
                out,
                _lifetime: lifetime,
            },
        );
        let events = EVENT_LOOP.with_borrow_mut(|el| {
            el.inc_net();
            el.sender()
        });
        net_runtime_spawn(async move {
            let mut client = Client {
                id,
                events,
                commands,
            };
            let outcome = tokio::select! {
                _ = cancelled => return,
                result = client.run(url, protocols, fields) => result,
            };
            let (code, reason, was_clean) = match outcome {
                Ok((code, reason)) => (code, reason, true),
                Err(message) => {
                    let _ = client.post(WsEvent::Error { id, message });
                    (1006, String::new(), false)
                }
            };
            let _ = client.post(WsEvent::Close {
                id,
                code,
                reason,
                was_clean,
            });
        });
    }

    fn send(&self, id: u64, message: Message) {
        if let Some(socket) = self.sockets.get(&id) {
            let _ = socket.out.send(message);
        }
    }
}

impl WsHostActions for StandaloneWsActions {
    fn client_options(&self) -> bool {
        true
    }

    fn on_open(&mut self, id: u64, url: String, protocols: Vec<String>) {
        let _ = self.on_open_with_headers(0, id, url, protocols, Vec::new());
    }

    fn on_open_with_headers(
        &mut self,
        _: u64,
        id: u64,
        url: String,
        protocols: Vec<String>,
        fields: Fields,
    ) -> Result<(), WsCapError> {
        if let Some(policy) = crate::capabilities::current() {
            policy.record("net.websocket", "");
            return Err(WsCapError::new(
                "outside_grant",
                "ERR_ACCESS_DENIED: net.websocket",
            ));
        }
        self.start(id, url, protocols, fields);
        Ok(())
    }

    fn on_send_text(&mut self, id: u64, text: String) {
        self.send(id, Message::Text(text.into()));
    }

    fn on_send_binary(&mut self, id: u64, bytes: Vec<u8>) {
        self.send(id, Message::Binary(bytes.into()));
    }

    fn on_close(&mut self, id: u64, code: u16, reason: String) {
        let frame = (code != 1005).then(|| CloseFrame {
            code: code.into(),
            reason: reason.into(),
        });
        self.send(id, Message::Close(frame));
    }

    fn on_socket_terminated(&mut self, _: u64, id: u64) {
        self.sockets.remove(&id);
    }
}

pub fn install_net_websocket(vm: &mut Vm) -> Result<(), VmError> {
    install_websocket(vm, Some(Box::<StandaloneWsActions>::default()))
}

pub fn attach_net_websocket(vm: &Vm) {
    set_websocket_host(vm, Some(Box::<StandaloneWsActions>::default()));
}

pub fn handle_ws_event(vm: &mut Vm, ev: WsEvent) -> Result<(), VmError> {
    match ev {
        WsEvent::Open { id, protocol } => ws_deliver_open(vm, id, &protocol, ""),
        WsEvent::Text { id, text } => ws_deliver_text(vm, id, &text),
        WsEvent::Binary { id, bytes } => ws_deliver_binary(vm, id, &bytes),
        WsEvent::Written { id, bytes } => ws_deliver_written(vm, id, bytes),
        WsEvent::Close {
            id,
            code,
            reason,
            was_clean,
        } => {
            EVENT_LOOP.with_borrow_mut(|el| el.dec_net());
            ws_deliver_close(vm, id, code, &reason, was_clean)
        }
        WsEvent::Error { id, message } => ws_deliver_failure(vm, id, &message),
    }
}
