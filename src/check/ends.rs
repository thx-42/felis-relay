//! The two ends of a tunnel, played by the check: a felis and a phone.

use std::net::SocketAddr;

use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::body::Bytes;
use futures_util::{SinkExt, StreamExt};
use ring::signature::{Ed25519KeyPair, KeyPair};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

use super::dial::{PATIENCE, Relay, Socket};
use crate::identity::{Proof, encode, id_of, random, statement};

pub struct Key(Ed25519KeyPair);

impl Key {
    pub fn new() -> Result<Self> {
        let seed: [u8; 32] = random().map_err(|_| anyhow!("no random bytes"))?;
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed);
        Ok(Self(pair.map_err(|_| anyhow!("no key pair"))?))
    }

    pub fn id(&self) -> String {
        id_of(self.0.public_key().as_ref())
    }
}

/// The next message that is not a ping or its answer; `None` once closed.
pub async fn next(socket: &mut Socket) -> Result<Option<Message>> {
    let heard = async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
                Some(Ok(message)) => return Some(message),
            }
        }
    };
    timeout(PATIENCE, heard)
        .await
        .context("nothing came for 10 seconds")
}

/// `bytes` go in one end and must come out of the other, unchanged.
pub async fn pass(from: &mut Socket, to: &mut Socket, bytes: Bytes) -> Result<()> {
    let sent = from.send(Message::Binary(bytes.clone()));
    let (sent, heard) = tokio::join!(sent, next(to));
    sent?;
    match heard? {
        Some(Message::Binary(got)) if got == bytes => Ok(()),
        Some(_) => bail!("what came out is not what went in"),
        None => bail!("the tunnel closed"),
    }
}

/// Who reaches one address of a relay.
#[derive(Clone, Copy)]
pub struct Caller<'a> {
    pub relay: &'a Relay,
    pub address: SocketAddr,
}

/// An instance waiting for its phones.
pub struct Instance {
    pub socket: Socket,
    pub id: String,
}

pub struct Tunnel {
    pub phone: Socket,
    pub instance: Socket,
    pub ticket: String,
}

fn refused(status: u16) -> anyhow::Error {
    match status {
        429 => anyhow!("refused (429): too many connections from this address already"),
        503 => anyhow!("refused (503): the relay is full"),
        _ => anyhow!("refused ({status}) instead of opening a WebSocket"),
    }
}

impl Caller<'_> {
    pub async fn dial(&self, path: &str) -> Result<Result<Socket, u16>> {
        self.relay.dial(self.address, path).await
    }

    /// Shows `claimed`'s public key and `signer`'s signature for `host`.
    /// `None` when the relay does not believe it.
    pub async fn prove(&self, claimed: &Key, signer: &Key, host: &str) -> Result<Option<Socket>> {
        let mut socket = self.dial("instance").await?.map_err(refused)?;
        let Some(Message::Binary(challenge)) = next(&mut socket).await? else {
            bail!("no challenge came");
        };
        let proof = Proof {
            key: encode(claimed.0.public_key().as_ref()),
            signature: encode(signer.0.sign(&statement(host, &challenge)).as_ref()),
        };
        let proof = serde_json::to_string(&proof)?;
        socket.send(Message::text(proof)).await?;
        match next(&mut socket).await? {
            Some(Message::Text(text)) if text.as_str() == "ready" => Ok(Some(socket)),
            Some(_) => bail!("an unknown answer came"),
            None => Ok(None),
        }
    }

    pub async fn register(&self) -> Result<Option<Instance>> {
        let key = Key::new()?;
        let socket = self.prove(&key, &key, &self.relay.host).await?;
        Ok(socket.map(|socket| Instance {
            socket,
            id: key.id(),
        }))
    }

    pub async fn tunnel(&self, instance: &mut Instance) -> Result<Tunnel> {
        let path = format!("connect/{}", instance.id);
        let phone = self.dial(&path).await?.map_err(refused);
        let phone = phone.context("the phone")?;
        let Some(Message::Text(ticket)) = next(&mut instance.socket).await? else {
            bail!("the instance was not told of the call");
        };
        let ticket = ticket.to_string();
        ensure!(ticket.len() < 100, "the ticket is not one");
        let answer = self.dial(&format!("accept/{ticket}")).await?;
        Ok(Tunnel {
            phone,
            instance: answer.map_err(refused).context("the instance's answer")?,
            ticket,
        })
    }
}
