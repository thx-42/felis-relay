//! The check must pass on a good relay, and find what is wrong with a bad one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use felis_relay::check::{Line, run};
use felis_relay::{Limits, app};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn start() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, app(Limits::default())).await });
    host
}

/// What failed, and whether the relay was declared good.
async fn check(host: &str) -> (Vec<String>, bool) {
    let mut wrong = Vec::new();
    let mut note = |line| {
        if let Line::Wrong { what, .. } = line {
            wrong.push(what);
        }
    };
    let target = format!("ws://{host}");
    let works = run(&target, Duration::from_millis(600), &mut note).await;
    let works = works.unwrap();
    (wrong, works)
}

/// A proxy in front of `relay`: may rename the host, and cuts after `idle`.
async fn proxy(relay: String, rename: bool, idle: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let seen = host.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let (relay, seen) = (relay.clone(), seen.clone());
            tokio::spawn(async move {
                let mut server = TcpStream::connect(&relay).await.unwrap();
                let mut head = vec![0; 4096];
                let length = client.read(&mut head).await.unwrap();
                let mut head = String::from_utf8_lossy(&head[..length]).into_owned();
                if rename {
                    head = head.replace(&seen, &relay);
                }
                server.write_all(head.as_bytes()).await.unwrap();
                let (mut up, mut down) = (vec![0; 65536], vec![0; 65536]);
                loop {
                    tokio::select! {
                        read = client.read(&mut up) => match read {
                            Ok(length @ 1..) => server.write_all(&up[..length]).await.unwrap(),
                            _ => return,
                        },
                        read = server.read(&mut down) => match read {
                            Ok(length @ 1..) => { let _ = client.write_all(&down[..length]).await; }
                            _ => return,
                        },
                        () = tokio::time::sleep(idle) => return,
                    }
                }
            });
        }
    });
    host
}

#[tokio::test]
async fn passes_a_good_relay_directly_and_behind_a_proxy() {
    let relay = start().await;
    assert_eq!(check(&relay).await, (vec![], true));
    let behind = proxy(relay, false, Duration::from_secs(60)).await;
    assert_eq!(check(&behind).await, (vec![], true));
}

#[tokio::test]
async fn finds_a_proxy_that_changes_the_host() {
    let behind = proxy(start().await, true, Duration::from_secs(60)).await;
    let (wrong, works) = check(&behind).await;
    assert!(!works);
    assert!(
        wrong[0].contains("does not accept the signature"),
        "{wrong:?}"
    );
}

#[tokio::test]
async fn finds_a_proxy_that_cuts_silence() {
    let behind = proxy(start().await, false, Duration::from_millis(300)).await;
    let (wrong, works) = check(&behind).await;
    assert!(!works);
    assert!(
        wrong.iter().any(|one| one.contains("silent connection")),
        "{wrong:?}"
    );
}

#[tokio::test]
async fn finds_what_is_not_a_relay() {
    let nobody = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = nobody.local_addr().unwrap().to_string();
    drop(nobody);
    assert!(!check(&host).await.1);
    let site = axum::Router::new().route("/health", axum::routing::get(|| async { "ok" }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, site).await });
    let (wrong, works) = check(&host).await;
    assert!(!works);
    assert!(wrong[0].contains("not a felis relay"), "{wrong:?}");
    let mut nothing = |_: Line| {};
    for address in [
        "relay.example.com",
        "https://a.example",
        "wss://a.example/x",
    ] {
        assert!(run(address, Duration::ZERO, &mut nothing).await.is_err());
    }
}
