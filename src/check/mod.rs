//! `felis-relay check`: tries a running relay from outside, playing both felis
//! and its phone, and says what to fix.

mod dial;
mod ends;

use std::fmt;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use axum::body::Bytes;
use futures_util::SinkExt;
use futures_util::future::try_join_all;
use tokio_tungstenite::tungstenite::Message;

use dial::{Relay, has_no_route};
use ends::{Caller, Instance, Key, Tunnel, next, pass};

/// Longer than the usual minute after which a proxy cuts what is silent.
pub const QUIET: Duration = Duration::from_secs(75);
/// How often felis and its phones show that they are still there.
const PING: Duration = Duration::from_secs(30);
const PHONES: u8 = 8;
const CHUNK: usize = 256 * 1024;
const CHUNKS: usize = 32;

/// One thing tried. `Warning`: works, but something is worth knowing.
pub enum Line {
    Fine(String),
    Warning(String),
    Wrong { what: String, fix: &'static str },
    Note(String),
}

impl fmt::Display for Line {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fine(what) => write!(to, "  ok    {what}"),
            Self::Warning(what) => write!(to, "  note  {what}"),
            Self::Wrong { what, fix } => write!(to, "  FAIL  {what}\n        -> {fix}"),
            Self::Note(text) => write!(to, "{text}"),
        }
    }
}

struct Report<'a> {
    say: &'a mut dyn FnMut(Line),
    works: bool,
}

impl Report<'_> {
    fn say(&mut self, line: Line) {
        self.works &= !matches!(line, Line::Wrong { .. });
        (self.say)(line);
    }

    /// Says how a step went; `None` when it failed.
    fn step<T>(&mut self, what: &str, fix: &'static str, result: Result<T>) -> Option<T> {
        match result {
            Ok(value) => {
                self.say(Line::Fine(what.to_owned()));
                Some(value)
            }
            Err(error) => {
                let what = format!("{what}: {error:#}");
                self.say(Line::Wrong { what, fix });
                None
            }
        }
    }
}

const FIX_NAME: &str = "check the name's A and AAAA records: dig +short <name>";
const FIX_REACH: &str = "check the firewall (the host's too), that this DNS record is right, and the \
                         certificate: docker compose logs caddy";
const FIX_REGISTER: &str =
    "the proxy must let WebSockets through and keep the Host header as it came";
const FIX_TUNNEL: &str =
    "the proxy must let WebSockets through; see the log: docker compose logs relay";
const FIX_GUARD: &str = "this is not a faithful felis relay: do not use it";
const FIX_QUIET: &str =
    "raise the proxy's idle timeout (nginx: proxy_read_timeout and proxy_send_timeout)";

/// Tries the relay at `target`; `quiet` is how long a silent tunnel must hold.
/// `Ok(true)` when everything works.
pub async fn run(target: &str, quiet: Duration, say: &mut dyn FnMut(Line)) -> Result<bool> {
    let relay = Relay::parse(target)?;
    let mut report = Report { say, works: true };
    report.say(Line::Note(format!("Checking {target}\n")));
    if !relay.is_encrypted() {
        report.say(Line::Warning(
            "ws:// skips the certificate: felis and its phones need wss://".into(),
        ));
    }
    if let Some(caller) = reach(&relay, &mut report).await {
        use_as_clients(caller, quiet, &mut report).await;
    }
    let works = report.works;
    report.say(Line::Note(if works {
        format!("\nThis relay works. In felis, write: {target}")
    } else {
        "\nThis relay is not ready: fix the lines marked FAIL, then check again.".into()
    }));
    Ok(works)
}

/// Every address must work: a phone may pick any. Returns one that does.
async fn reach<'a>(relay: &'a Relay, report: &mut Report<'_>) -> Option<Caller<'a>> {
    let found = relay.addresses().await;
    let addresses = report.step("the name leads to a server", FIX_NAME, found)?;
    let mut working = None;
    let mut sees_address = None;
    for address in addresses {
        let what = format!("a relay answers at {}", address.ip());
        match relay.health(address).await {
            Err(error) if has_no_route(address, &error) => {
                let ip = address.ip();
                let what = format!("{ip} was not tried: this computer has no IPv6");
                report.say(Line::Warning(what));
            }
            result => {
                if let Some(health) = report.step(&what, FIX_REACH, result) {
                    sees_address = health.sees_address;
                    working.get_or_insert(address);
                }
            }
        }
    }
    let Some(address) = working else {
        if report.works {
            let what = "no address could be tried from here".to_owned();
            report.say(Line::Wrong {
                what,
                fix: "check again from a computer with IPv6, or add an A record",
            });
        }
        return None;
    };
    report.say(match sees_address {
        Some(true) => Line::Fine("the limits per IP address apply".into()),
        Some(false) => Line::Warning(
            "the relay does not see your public address, so no limit per IP address applies. \
             Normal from the server itself or its network; from elsewhere, the proxy must send \
             X-Forwarded-For"
                .into(),
        ),
        None => Line::Warning("this relay is older than this check: update it".into()),
    });
    Some(Caller { relay, address })
}

async fn use_as_clients(caller: Caller<'_>, quiet: Duration, report: &mut Report<'_>) {
    let registered = caller.register().await.and_then(|one| {
        one.context("the relay does not accept the signature, which names the address you gave")
    });
    let what = "a felis can connect and prove who it is";
    let Some(mut instance) = report.step(what, FIX_REGISTER, registered) else {
        return;
    };
    let opened = caller.tunnel(&mut instance).await;
    let what = "a phone reaches that felis";
    let Some(tunnel) = report.step(what, FIX_TUNNEL, opened) else {
        return;
    };
    let seconds = quiet.as_secs();
    report.say(Line::Note(format!(
        "        (a silent connection is held meanwhile: {seconds} seconds in all)"
    )));
    // Silence takes long: the rest is tried while it lasts.
    let (held, ()) = tokio::join!(hold(caller, quiet), async {
        let result = guard(caller, &tunnel.ticket).await;
        let what = "impostors, replayed proofs, used tickets and unknown ids are refused";
        report.step(what, FIX_GUARD, result);
        let result = crowd(caller, &mut instance).await;
        let what = format!("{PHONES} phones at once each get their own bytes, unchanged");
        report.step(&what, FIX_TUNNEL, result);
        match speed(tunnel).await {
            Ok(speed) => report.say(Line::Fine(speed)),
            Err(error) => {
                report.step::<()>("large transfers pass", FIX_TUNNEL, Err(error));
            }
        }
    });
    let what = format!("a silent connection still works after {seconds} seconds");
    report.step(&what, FIX_QUIET, held);
}

/// What a relay must refuse, or one felis could pass for another.
async fn guard(caller: Caller<'_>, used: &str) -> Result<()> {
    let (honest, thief) = (Key::new()?, Key::new()?);
    let host = &caller.relay.host;
    let forged = caller.prove(&honest, &thief, host).await?;
    ensure!(forged.is_none(), "a forged proof was accepted");
    let replayed = caller.prove(&thief, &thief, "other.example").await?;
    ensure!(
        replayed.is_none(),
        "a proof made for another relay was accepted"
    );
    for (path, what) in [
        (format!("accept/{used}"), "a ticket served twice"),
        (
            format!("connect/{}", honest.id()),
            "an unknown id was accepted",
        ),
    ] {
        match caller.dial(&path).await? {
            Err(404) => {}
            Err(status) => bail!("expected 404, got {status}"),
            Ok(_) => bail!(what),
        }
    }
    Ok(())
}

/// Several phones of one felis: nobody gets the bytes of another.
async fn crowd(caller: Caller<'_>, instance: &mut Instance) -> Result<()> {
    let mut tunnels = Vec::new();
    for _ in 0..PHONES {
        tunnels.push(caller.tunnel(instance).await?);
    }
    let talks = tunnels
        .iter_mut()
        .zip(1u8..)
        .map(|(tunnel, mark)| async move {
            let Tunnel {
                phone, instance, ..
            } = tunnel;
            pass(phone, instance, vec![mark; CHUNK].into()).await?;
            pass(instance, phone, vec![mark | 0x80; CHUNK].into()).await
        });
    try_join_all(talks).await?;
    // One side leaving ends the other.
    if let Some(mut tunnel) = tunnels.pop() {
        tunnel.phone.close(None).await?;
        let last = next(&mut tunnel.instance).await?;
        ensure!(last.is_none(), "the tunnel outlived the phone");
    }
    Ok(())
}

async fn speed(mut tunnel: Tunnel) -> Result<String> {
    let mut trips = Vec::new();
    for _ in 0..11 {
        let start = Instant::now();
        pass(&mut tunnel.phone, &mut tunnel.instance, "ping".into()).await?;
        pass(&mut tunnel.instance, &mut tunnel.phone, "pong".into()).await?;
        trips.push(start.elapsed());
    }
    trips.sort();
    let trip = trips[trips.len() / 2].as_millis();
    let chunk = Bytes::from(vec![7; CHUNK]);
    let (from, to) = (&mut tunnel.instance, &mut tunnel.phone);
    let start = Instant::now();
    let send = async {
        for _ in 0..CHUNKS {
            from.feed(Message::Binary(chunk.clone())).await?;
        }
        Ok::<_, anyhow::Error>(from.flush().await?)
    };
    let receive = async {
        for _ in 0..CHUNKS {
            let whole = matches!(next(to).await?, Some(Message::Binary(got)) if got == chunk);
            ensure!(whole, "a large transfer was cut or changed");
        }
        Ok(())
    };
    tokio::try_join!(send, receive)?;
    let megabits = (CHUNK * CHUNKS * 8) as f64 / 1e6 / start.elapsed().as_secs_f64();
    Ok(format!(
        "large transfers pass: {megabits:.0} Mbit/s, {trip} ms there and back (this computer plays both ends)"
    ))
}

/// Says nothing but the usual pings, then uses the tunnel and calls again.
async fn hold(caller: Caller<'_>, quiet: Duration) -> Result<()> {
    let mut instance = caller.register().await?.context("the proof was refused")?;
    let mut tunnel = caller.tunnel(&mut instance).await?;
    let until = tokio::time::Instant::now() + quiet;
    loop {
        let ping = tokio::time::Instant::now() + PING;
        tokio::time::sleep_until(ping.min(until)).await;
        if ping >= until {
            break;
        }
        for socket in [
            &mut instance.socket,
            &mut tunnel.phone,
            &mut tunnel.instance,
        ] {
            let sent = socket.send(Message::Ping(Bytes::new())).await;
            sent.context("the connection was cut")?;
        }
    }
    pass(&mut tunnel.phone, &mut tunnel.instance, "still here".into()).await?;
    caller.tunnel(&mut instance).await.map(|_| ())
}
