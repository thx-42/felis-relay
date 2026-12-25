use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::connect_info::IntoMakeServiceWithConnectInfo;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::Limits;
use crate::address::{client, seen};
use crate::hub::{Hub, Refusal, Slot};
use crate::identity::{Proof, encode, random, verify};
use crate::pipe::join;

/// A TLS record is at most 16 KiB; an end may send several at once.
const MAX_MESSAGE: usize = 1024 * 1024;
/// Nothing but a proof and pings comes on this connection.
const MAX_CONTROL_MESSAGE: usize = 1024;
/// Calls waiting to be told to the instance.
const PENDING_CALLS: usize = 32;

pub fn app(limits: Limits) -> IntoMakeServiceWithConnectInfo<Router, SocketAddr> {
    Router::new()
        .route("/health", get(health))
        .route("/v1/instance", get(instance))
        .route("/v1/connect/{id}", get(connect))
        .route("/v1/accept/{ticket}", get(accept))
        .with_state(Arc::new(Hub::new(limits)))
        .into_make_service_with_connect_info()
}

/// `sees_address`: whether the limits per address can apply to who asks.
async fn health(ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> String {
    let sees = seen(peer, &headers).is_some();
    format!(r#"{{"name":"felis-relay","sees_address":{sees}}}"#)
}

/// An instance comes to wait for its phones.
async fn instance(
    State(hub): State<Arc<Hub>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Some(host) = headers.get(header::HOST).and_then(|one| one.to_str().ok()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(place) = hub.waiting.enter(client(peer, &headers)) else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let host = host.to_ascii_lowercase();
    upgrade
        .max_message_size(MAX_CONTROL_MESSAGE)
        .on_upgrade(move |socket| async move {
            wait(hub, host, socket).await;
            drop(place);
        })
}

/// Challenges the instance: its id is the hash of a key only it holds.
async fn identify(host: &str, socket: &mut WebSocket) -> Option<String> {
    let challenge: [u8; 32] = random().ok()?;
    socket
        .send(Message::Binary(challenge.to_vec().into()))
        .await
        .ok()?;
    let Message::Text(text) = socket.recv().await?.ok()? else {
        return None;
    };
    let proof: Proof = serde_json::from_str(&text).ok()?;
    verify(&proof, host, &challenge)
}

async fn wait(hub: Arc<Hub>, host: String, mut socket: WebSocket) {
    let Ok(Some(id)) = timeout(hub.limits.handshake, identify(&host, &mut socket)).await else {
        tracing::debug!("instance refused: no valid proof");
        return;
    };
    let (calls, called) = mpsc::channel(PENDING_CALLS);
    let Some(connection) = hub.register(&id, calls) else {
        tracing::warn!("instance refused: raise FELIS_RELAY_MAX_INSTANCES");
        return;
    };
    tracing::debug!(connection, "instance waiting");
    serve_calls(&hub, socket, called).await;
    hub.unregister(&id, connection);
    tracing::debug!(connection, "instance gone");
}

/// Tells the instance who calls, until it leaves or comes back elsewhere.
async fn serve_calls(hub: &Hub, mut socket: WebSocket, mut called: mpsc::Receiver<String>) {
    if socket.send(Message::Text("ready".into())).await.is_err() {
        return;
    }
    let silence = tokio::time::sleep(hub.limits.silence);
    tokio::pin!(silence);
    loop {
        tokio::select! {
            call = called.recv() => {
                // No sender left: a newer connection took this one's place.
                let Some(ticket) = call else { return };
                if socket.send(Message::Text(ticket.into())).await.is_err() { return }
            }
            heard = socket.recv() => {
                if !matches!(heard, Some(Ok(_))) { return }
                silence.as_mut().reset(tokio::time::Instant::now() + hub.limits.silence);
            }
            () = &mut silence => return,
        }
    }
}

/// A phone calls an instance by its id.
async fn connect(
    State(hub): State<Arc<Hub>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Some(place) = hub.calling.enter(client(peer, &headers)) else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let slot = match hub.reserve(&id) {
        Ok(slot) => slot,
        Err(Refusal::Unknown) => return StatusCode::NOT_FOUND.into_response(),
        Err(Refusal::Full) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    upgrade
        .max_message_size(MAX_MESSAGE)
        .on_upgrade(move |phone| async move {
            call(hub, slot, phone).await;
            drop(place);
        })
}

async fn call(hub: Arc<Hub>, slot: Slot, phone: WebSocket) {
    let Ok(ticket) = random::<16>().map(|bytes| encode(&bytes)) else {
        return;
    };
    let answered = hub.wait_for(&ticket);
    let told = slot.calls.try_send(ticket.clone()).is_ok();
    // Kept, it would hold a replaced instance connection open.
    let Slot {
        calls,
        permits: _permits,
    } = slot;
    drop(calls);
    if !told {
        hub.take(&ticket);
        return;
    }
    let answer = timeout(hub.limits.handshake, answered).await;
    hub.take(&ticket);
    if let Ok(Ok(instance)) = answer {
        join(phone, instance, hub.limits.silence).await;
    }
}

/// The instance answers a call, on a connection of its own.
async fn accept(
    State(hub): State<Arc<Hub>>,
    Path(ticket): Path<String>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Some(answer) = hub.take(&ticket) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    upgrade
        .max_message_size(MAX_MESSAGE)
        .on_upgrade(move |instance| async move {
            // The phone may have left meanwhile: the socket then closes.
            let _ = answer.send(instance);
        })
}
