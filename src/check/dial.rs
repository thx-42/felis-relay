//! Reaching a relay the way its clients do: name, TCP, certificate, WebSocket.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use axum::http::Uri;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpStream, lookup_host};
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_tungstenite::tungstenite::Error;
use tokio_tungstenite::{WebSocketStream, client_async};

/// Longer than any healthy relay takes for one step.
pub const PATIENCE: Duration = Duration::from_secs(10);
/// `/health` says far less than this.
const MAX_HEALTH: u64 = 16 * 1024;

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}
pub type Socket = WebSocketStream<Box<dyn Stream>>;

/// Where a relay is, as felis is told.
pub struct Relay {
    name: String,
    port: u16,
    /// What clients write in `Host`, and what an instance signs.
    pub host: String,
    tls: Option<TlsConnector>,
}

/// What `/health` answered.
pub struct Health {
    /// `None`: a relay too old to say.
    pub sees_address: Option<bool>,
}

/// `ring`, which the relay already carries. It has no post-quantum exchange, hence
/// the warning; the check sends nothing worth keeping secret.
#[allow(deprecated)]
fn connector() -> Result<TlsConnector> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    if roots.is_empty() {
        bail!("this computer has no root certificates: install its ca-certificates package");
    }
    let config = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

impl Relay {
    pub fn parse(text: &str) -> Result<Self> {
        let wrong = || anyhow!("write the relay's address like wss://relay.example.com");
        let uri: Uri = text.parse().map_err(|_| wrong())?;
        let (tls, usual) = match uri.scheme_str() {
            Some("wss") => (Some(connector()?), 443),
            Some("ws") => (None, 80),
            _ => return Err(wrong()),
        };
        if !matches!(uri.path(), "" | "/") || uri.query().is_some() {
            return Err(wrong());
        }
        let host = uri.host().ok_or_else(wrong)?.to_ascii_lowercase();
        let port = uri.port_u16().unwrap_or(usual);
        Ok(Self {
            name: host.trim_matches(['[', ']']).to_owned(),
            port,
            host: if port == usual {
                host
            } else {
                format!("{host}:{port}")
            },
            tls,
        })
    }

    pub fn is_encrypted(&self) -> bool {
        self.tls.is_some()
    }

    pub async fn addresses(&self) -> Result<Vec<SocketAddr>> {
        let found = timeout(PATIENCE, lookup_host((self.name.as_str(), self.port))).await;
        let mut found: Vec<_> = found.context("the DNS does not answer")??.collect();
        found.sort();
        found.dedup();
        Ok(found)
    }

    async fn open(&self, address: SocketAddr) -> Result<Box<dyn Stream>> {
        let tcp = timeout(PATIENCE, TcpStream::connect(address))
            .await
            .map_err(|_| std::io::Error::from(ErrorKind::TimedOut))?;
        let tcp = tcp?;
        tcp.set_nodelay(true)?;
        let Some(tls) = &self.tls else {
            return Ok(Box::new(tcp));
        };
        let name = ServerName::try_from(self.name.clone())?;
        let secured = timeout(PATIENCE, tls.connect(name, tcp)).await;
        Ok(Box::new(
            secured
                .context("nothing came back while securing the connection")?
                .context("no valid certificate")?,
        ))
    }

    pub async fn health(&self, address: SocketAddr) -> Result<Health> {
        let mut stream = self.open(address).await?;
        let request = format!(
            "GET /health HTTP/1.1\r\nhost: {}\r\nuser-agent: felis-relay\r\nconnection: close\r\n\r\n",
            self.host
        );
        stream.write_all(request.as_bytes()).await?;
        let mut answer = Vec::new();
        let mut limited = stream.take(MAX_HEALTH);
        // A server may cut without the TLS goodbye: what came is judged below.
        let _ = timeout(PATIENCE, limited.read_to_end(&mut answer)).await;
        let answer = String::from_utf8_lossy(&answer);
        if !answer.contains(r#""name":"felis-relay""#) {
            bail!("something answers there, but it is not a felis relay");
        }
        let says = |value: bool| answer.contains(&format!(r#""sees_address":{value}"#));
        Ok(Health {
            sees_address: match (says(true), says(false)) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            },
        })
    }

    /// Opens a WebSocket; `Err(status)` inside when the relay refuses it.
    pub async fn dial(&self, address: SocketAddr, path: &str) -> Result<Result<Socket, u16>> {
        let stream = self.open(address).await?;
        let scheme = if self.is_encrypted() { "wss" } else { "ws" };
        let url = format!("{scheme}://{}/v1/{path}", self.host);
        match timeout(PATIENCE, client_async(url, stream)).await {
            Err(_) => bail!("the WebSocket was never opened"),
            Ok(Ok((socket, _))) => Ok(Ok(socket)),
            Ok(Err(Error::Http(refusal))) => Ok(Err(refusal.status().as_u16())),
            Ok(Err(error)) => Err(error.into()),
        }
    }
}

/// This computer has no way to IPv6: that says nothing about the relay.
pub fn has_no_route(address: SocketAddr, error: &anyhow::Error) -> bool {
    let kind = error.downcast_ref::<std::io::Error>().map(|one| one.kind());
    address.is_ipv6()
        && matches!(
            kind,
            Some(
                ErrorKind::NetworkUnreachable
                    | ErrorKind::HostUnreachable
                    | ErrorKind::AddrNotAvailable
            )
        )
}
