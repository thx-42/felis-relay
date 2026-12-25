#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use felis_relay::{Limits, app};
use futures_util::{SinkExt, StreamExt};
use ring::digest::{SHA256, digest};
use ring::signature::{Ed25519KeyPair, KeyPair};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn start(limits: Limits) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, app(limits)).await });
    host
}

async fn dial(host: &str, path: &str) -> Result<Socket, Error> {
    connect_async(format!("ws://{host}/v1/{path}"))
        .await
        .map(|(socket, _)| socket)
}

/// Dials as the relay's own proxy, on behalf of `address`.
async fn dial_from(address: &str, host: &str, path: &str) -> Result<Socket, Error> {
    let mut request = format!("ws://{host}/v1/{path}").into_client_request()?;
    let headers = request.headers_mut();
    headers.insert("x-forwarded-for", address.parse().unwrap());
    connect_async(request).await.map(|(socket, _)| socket)
}

async fn next(socket: &mut Socket) -> Option<Message> {
    let heard = tokio::time::timeout(Duration::from_secs(5), socket.next());
    heard.await.expect("nothing came").and_then(Result::ok)
}

fn status(result: Result<Socket, Error>) -> u16 {
    match result {
        Err(Error::Http(response)) => response.status().as_u16(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn key(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}

fn id_of(key: &Ed25519KeyPair) -> String {
    let mut spki = b"\x30\x2a\x30\x05\x06\x03\x2b\x65\x70\x03\x21\x00".to_vec();
    spki.extend_from_slice(key.public_key().as_ref());
    URL_SAFE_NO_PAD.encode(digest(&SHA256, &spki))
}

/// Registers, signing for `signed_host`; `None` when the relay refuses.
async fn register(host: &str, signed_host: &str, key: &Ed25519KeyPair) -> Option<Socket> {
    let mut socket = dial(host, "instance").await.unwrap();
    let challenge = next(&mut socket).await?.into_data();
    let mut message = format!("felis-relay/1\n{signed_host}\n").into_bytes();
    message.extend_from_slice(&challenge);
    let proof = format!(
        r#"{{"key":"{}","signature":"{}"}}"#,
        URL_SAFE_NO_PAD.encode(key.public_key()),
        URL_SAFE_NO_PAD.encode(key.sign(&message)),
    );
    socket.send(Message::text(proof)).await.unwrap();
    match next(&mut socket).await {
        Some(Message::Text(text)) if text == "ready" => Some(socket),
        _ => None,
    }
}

async fn tunnel(host: &str, instance: &mut Socket, id: &str) -> (Socket, Socket) {
    let phone = dial(host, &format!("connect/{id}")).await.unwrap();
    let ticket = next(instance).await.unwrap().into_text().unwrap();
    let answer = dial(host, &format!("accept/{ticket}")).await.unwrap();
    // A ticket serves once.
    assert_eq!(status(dial(host, &format!("accept/{ticket}")).await), 404);
    (phone, answer)
}

#[tokio::test]
async fn joins_a_phone_and_an_instance_both_ways() {
    let host = start(Limits::default()).await;
    let key = key(1);
    let mut instance = register(&host, &host, &key).await.unwrap();
    let (mut phone, mut answer) = tunnel(&host, &mut instance, &id_of(&key)).await;
    let big = vec![7u8; 200_000];
    phone.send(Message::binary(big.clone())).await.unwrap();
    assert_eq!(next(&mut answer).await.unwrap().into_data(), big);
    answer.send(Message::binary("back")).await.unwrap();
    assert_eq!(next(&mut phone).await.unwrap().into_data(), "back");
    // One side leaving ends the other.
    phone.close(None).await.unwrap();
    assert!(!matches!(next(&mut answer).await, Some(Message::Binary(_))));
}

#[tokio::test]
async fn refuses_who_cannot_prove_the_id_here() {
    let host = start(Limits::default()).await;
    let key = key(2);
    // A proof made for another relay, replayed by it.
    assert!(register(&host, "other.example", &key).await.is_none());
    assert_eq!(
        status(dial(&host, &format!("connect/{}", id_of(&key))).await),
        404
    );
    assert_eq!(status(dial(&host, "accept/unknown").await), 404);
}

#[tokio::test]
async fn the_latest_connection_of_an_instance_wins() {
    let host = start(Limits::default()).await;
    let key = key(3);
    let mut old = register(&host, &host, &key).await.unwrap();
    let mut new = register(&host, &host, &key).await.unwrap();
    assert!(!matches!(next(&mut old).await, Some(Message::Text(_))));
    // The old one leaving must not forget the new one.
    tokio::time::sleep(Duration::from_millis(50)).await;
    tunnel(&host, &mut new, &id_of(&key)).await;
}

#[tokio::test]
async fn bounds_tunnels_and_forgets_the_silent() {
    let limits = Limits {
        tunnels_per_instance: 1,
        silence: Duration::from_millis(400),
        ..Limits::default()
    };
    let host = start(limits).await;
    let key = key(4);
    let path = format!("connect/{}", id_of(&key));
    let mut instance = register(&host, &host, &key).await.unwrap();
    let (mut phone, _answer) = tunnel(&host, &mut instance, &id_of(&key)).await;
    assert_eq!(status(dial(&host, &path).await), 503);
    // Nobody pings: the tunnel, then the instance, are gone.
    assert!(!matches!(next(&mut phone).await, Some(Message::Binary(_))));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(status(dial(&host, &path).await), 404);
}

#[tokio::test]
async fn one_address_cannot_take_every_place() {
    let limits = Limits {
        instances_per_address: 1,
        tunnels_per_address: 1,
        ..Limits::default()
    };
    let host = start(limits).await;
    let (greedy, other) = ("203.0.113.1", "203.0.113.2");
    // Held from the start: no proof was given yet.
    let held = dial_from(greedy, &host, "instance").await.unwrap();
    assert_eq!(status(dial_from(greedy, &host, "instance").await), 429);
    assert!(dial_from(other, &host, "instance").await.is_ok());
    drop(held);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(dial_from(greedy, &host, "instance").await.is_ok());

    let key = key(5);
    let path = format!("connect/{}", id_of(&key));
    let _instance = register(&host, &host, &key).await.unwrap();
    let _phone = dial_from(greedy, &host, &path).await.unwrap();
    assert_eq!(status(dial_from(greedy, &host, &path).await), 429);
    assert!(dial_from(other, &host, &path).await.is_ok());
}

/// A small generator with a fixed seed: a failure happens again the same way.
fn noise(state: &mut u64, length: usize) -> Vec<u8> {
    let mut next = || {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        state.to_le_bytes()[0]
    };
    (0..length).map(|_| next()).collect()
}

#[tokio::test]
async fn hostile_bytes_change_nothing_for_the_others() {
    let host = start(Limits::default()).await;
    let key = key(6);
    let mut instance = register(&host, &host, &key).await.unwrap();
    let mut state = 0x5eed;
    for round in 0..300 {
        // Not even HTTP.
        let mut raw = TcpStream::connect(&host).await.unwrap();
        let _ = raw.write_all(&noise(&mut state, round * 7)).await;
        // A valid WebSocket whose frames are noise.
        let hello = format!(
            "GET /v1/instance HTTP/1.1\r\nhost: {host}\r\nconnection: upgrade\r\n\
             upgrade: websocket\r\nsec-websocket-version: 13\r\n\
             sec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );
        let mut raw = TcpStream::connect(&host).await.unwrap();
        raw.write_all(hello.as_bytes()).await.unwrap();
        let _ = raw.write_all(&noise(&mut state, 200)).await;
        // Valid frames, but no proof in them.
        let mut socket = dial(&host, "instance").await.unwrap();
        let text = String::from_utf8_lossy(&noise(&mut state, 300)).into_owned();
        let _ = socket.send(Message::text(text)).await;
    }
    // Longer than anything a relay may be asked to hold.
    let (mut phone, mut answer) = tunnel(&host, &mut instance, &id_of(&key)).await;
    let _ = phone.send(Message::binary(vec![0; 2_000_000])).await;
    assert!(!matches!(next(&mut answer).await, Some(Message::Binary(_))));
    // The instance waited all along, and still answers.
    let (mut phone, mut answer) = tunnel(&host, &mut instance, &id_of(&key)).await;
    phone.send(Message::binary("still here")).await.unwrap();
    assert_eq!(next(&mut answer).await.unwrap().into_data(), "still here");
}

#[tokio::test]
async fn nobody_receives_what_is_meant_for_another_instance() {
    let host = start(Limits::default()).await;
    let (victim, thief) = (key(7), key(8));
    let mut waiting = register(&host, &host, &victim).await.unwrap();
    let mut spying = register(&host, &host, &thief).await.unwrap();
    // The victim's public key, signed for by somebody else.
    let mut forged = dial(&host, "instance").await.unwrap();
    let challenge = next(&mut forged).await.unwrap().into_data();
    let mut message = format!("felis-relay/1\n{host}\n").into_bytes();
    message.extend_from_slice(&challenge);
    let proof = format!(
        r#"{{"key":"{}","signature":"{}"}}"#,
        URL_SAFE_NO_PAD.encode(victim.public_key()),
        URL_SAFE_NO_PAD.encode(thief.sign(&message)),
    );
    forged.send(Message::text(proof)).await.unwrap();
    assert!(!matches!(next(&mut forged).await, Some(Message::Text(_))));
    // The call reaches the victim, who still waits, and nobody else.
    let (mut phone, mut answer) = tunnel(&host, &mut waiting, &id_of(&victim)).await;
    phone.send(Message::binary("for you")).await.unwrap();
    assert_eq!(next(&mut answer).await.unwrap().into_data(), "for you");
    let heard = tokio::time::timeout(Duration::from_millis(300), spying.next()).await;
    assert!(heard.is_err());
}
