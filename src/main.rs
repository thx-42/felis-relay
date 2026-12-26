use std::env;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use axum::serve::ListenerExt;
use felis_relay::{Limits, app, check};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

const DEFAULT_LISTEN: &str = "127.0.0.1:8790";

/// A number from the environment, or its default when unset.
fn number(name: &str, default: usize) -> Result<usize> {
    match env::var(name) {
        Ok(text) => text
            .parse()
            .with_context(|| format!("{name} must be a whole number, not {text:?}")),
        Err(_) => Ok(default),
    }
}

const USAGE: &str = "usage: felis-relay                              run the relay
       felis-relay check wss://relay.example.com   try a running relay, as felis and a phone would";

#[tokio::main]
async fn main() -> Result<ExitCode> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] => serve().await.map(|()| ExitCode::SUCCESS),
        ["check", relay] => {
            let works = check::run(relay, check::QUIET, &mut |line| println!("{line}")).await?;
            Ok(if works {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        ["-h" | "--help"] => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        _ => bail!("{USAGE}"),
    }
}

async fn serve() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let defaults = Limits::default();
    let limits = Limits {
        instances: number("FELIS_RELAY_MAX_INSTANCES", defaults.instances)?,
        instances_per_address: number(
            "FELIS_RELAY_MAX_INSTANCES_PER_ADDRESS",
            defaults.instances_per_address,
        )?,
        tunnels_per_address: number(
            "FELIS_RELAY_MAX_TUNNELS_PER_ADDRESS",
            defaults.tunnels_per_address,
        )?,
        tunnels: number("FELIS_RELAY_MAX_TUNNELS", defaults.tunnels)?,
        tunnels_per_instance: number(
            "FELIS_RELAY_MAX_TUNNELS_PER_INSTANCE",
            defaults.tunnels_per_instance,
        )?,
        ..defaults
    };
    let listen = env::var("FELIS_RELAY_LISTEN").unwrap_or_else(|_| DEFAULT_LISTEN.into());
    let listener = TcpListener::bind(&listen)
        .await
        .with_context(|| format!("cannot listen on {listen}: check FELIS_RELAY_LISTEN"))?;
    // What passes is many small messages: none waits for the one before.
    let listener = listener.tap_io(|stream| {
        if let Err(error) = stream.set_nodelay(true) {
            tracing::debug!(%error, "small messages may wait");
        }
    });
    tracing::info!(listen, "relay listening");
    let mut terminate = signal(SignalKind::terminate())?;
    // Tunnels live as long as their ends: waiting for them would never finish.
    // Both ends dial again by themselves, so stopping simply cuts them.
    tokio::select! {
        served = axum::serve(listener, app(limits)) => served?,
        _ = terminate.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    tracing::info!("relay stopped");
    Ok(())
}
