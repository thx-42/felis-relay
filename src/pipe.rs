use std::future::ready;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use futures_util::stream::{SplitSink, SplitStream, unfold};
use futures_util::{Stream, StreamExt};

/// The bytes one side sends, until it closes, fails or falls silent. Pings
/// count as life; the WebSocket layer answers them.
fn bytes(
    from: SplitStream<WebSocket>,
    silence: Duration,
) -> impl Stream<Item = Result<Message, axum::Error>> {
    unfold(from, move |mut from| async move {
        match tokio::time::timeout(silence, from.next()).await {
            Ok(Some(Ok(message))) => Some((message, from)),
            _ => None,
        }
    })
    .take_while(|message| ready(!matches!(message, Message::Close(_))))
    .filter(|message| ready(matches!(message, Message::Binary(_))))
    .map(Ok)
}

/// `forward` flushes only when nothing more is ready, and reads no further
/// than the other side can take: a slow phone slows its sender, not the relay.
async fn copy(from: SplitStream<WebSocket>, to: SplitSink<WebSocket, Message>, silence: Duration) {
    // An error is one side leaving: the end of the tunnel either way.
    let _ = bytes(from, silence).forward(to).await;
}

/// Joins the two until either leaves; dropping them closes the other.
pub async fn join(phone: WebSocket, instance: WebSocket, silence: Duration) {
    let (to_phone, from_phone) = phone.split();
    let (to_instance, from_instance) = instance.split();
    tokio::select! {
        () = copy(from_phone, to_instance, silence) => {}
        () = copy(from_instance, to_phone, silence) => {}
    }
}
