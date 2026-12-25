# Hosting your own relay

[Français](SELF-HOSTING.fr.md)

Felis uses an existing relay by default: **you only need this guide if you want your own**. It takes
about fifteen minutes. A relay cannot read what passes, yours or any other
([PROTOCOL.md](PROTOCOL.md), in French).

## What you need

- A Linux server reachable from the internet. The relay takes a few MB of memory at rest; bandwidth
  is what matters: everything your phones exchange goes through twice, once in and once out.
- [Docker](https://docs.docker.com/engine/install/) with Compose, and `git`.
- A domain name, `relay.example.com` below.
- Ports **80** and **443** free and open. If they are taken: [behind a proxy](#behind-an-existing-proxy).

## 1. The domain name

At your registrar, create an `A` record from `relay.example.com` to the server's IPv4 address, and an
`AAAA` record only if it has a working IPv6. Check before going on:

```sh
dig +short relay.example.com
```

## 2. The firewall

Open 80 and 443 over TCP, on the server and in your host's console if it has one. With ufw:

```sh
sudo ufw allow 80,443/tcp
```

Port 8790 need not be open: Compose only exposes it on the machine itself.

## 3. Start the relay

```sh
git clone https://github.com/thx-42/felis-relay
cd felis-relay
cp .env.example .env
nano .env                       # FELIS_RELAY_DOMAIN=relay.example.com
docker compose up -d
```

Nothing is compiled on your server: GitHub builds the image (`ghcr.io/thx-42/felis-relay`, for Intel/AMD
and ARM) on every change, once the tests pass. Caddy then gets the certificate by itself, and renews it. From
**another** computer:

```sh
curl https://relay.example.com/health
# {"name":"felis-relay","sees_address":true}
```

## 4. Check the relay

From **another** computer than the server, with Docker:

```sh
docker run --rm ghcr.io/thx-42/felis-relay check wss://relay.example.com
```

The check plays both a Felis and a phone, through your relay: addresses, certificate, WebSocket,
bytes both ways, eight phones at once, speed, attempts at impersonation, then a connection left
silent for 75 seconds. It touches no real Felis.

- `ok`: it works; `note`: it works, but is worth knowing;
- `FAIL`: to fix, with what to look at just below.

The relay is good when the last line says **`This relay works`** (exit code 0, otherwise 1). Run it
again after an update or a change of proxy.

Without Docker: `felis-relay check wss://relay.example.com`. From the server itself, `docker compose
run --rm --no-deps relay check wss://relay.example.com` works too, but does not prove that the
firewall lets people in.

## 5. Tell Felis

As the administrator: **Settings › Security › Phones › Relay**, enter `wss://relay.example.com` and
save. "Your phones find Felis wherever they are" shows once it is connected.

Then link each phone **again** with "Link a phone": the relay's address is in the QR code, and a phone
already linked keeps looking for the old one.

To make it an instance's default relay without the screen, start it with
`FELIS_RELAY_URL=wss://relay.example.com`. Empty, the instance uses no relay.

> If Felis already has an `https://` address, it uses no relay: phones go there directly.

## Behind an existing proxy

Start only the relay, without Caddy; it listens on `127.0.0.1:8790`:

```sh
docker compose up -d relay
```

The proxy must keep the **`Host`** header (the instance signs it: if it changes, the instance is
refused), let **WebSockets** through, give the visitor's address in **`X-Forwarded-For`** (without it,
the limits per address do not apply, and the log says so), and not cut before **60 seconds** of silence.

**Caddy**

```caddyfile
relay.example.com {
    reverse_proxy 127.0.0.1:8790
}
```

**nginx**

```nginx
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}

server {
    listen 443 ssl;
    server_name relay.example.com;
    ssl_certificate     /etc/letsencrypt/live/relay.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/relay.example.com/privkey.pem;

    location / {
        proxy_pass http://127.0.0.1:8790;
        proxy_http_version 1.1;
        proxy_set_header Host $http_host;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_read_timeout 120s;
        proxy_send_timeout 120s;
        proxy_buffering off;
    }
}
```

Each tunnel takes two connections to the proxy: with many people, raise `worker_connections`.

If the proxy itself runs in Docker, `127.0.0.1` is its own container: put it on the relay's network
and point it to `http://relay:8790`.

## Building the image yourself

To run your own changes, or not to depend on ours:

```sh
docker build -t ghcr.io/thx-42/felis-relay .
docker compose up -d
```

`docker compose pull` goes back to the published one.

## Without Docker

You need [Rust](https://rustup.rs) and a C compiler (`build-essential` on Debian).

```sh
cargo build --release --locked
sudo install target/release/felis-relay /usr/local/bin/
```

`/etc/systemd/system/felis-relay.service`:

```ini
[Unit]
Description=felis relay
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/felis-relay
Environment=FELIS_RELAY_LISTEN=127.0.0.1:8790
DynamicUser=yes
ProtectSystem=strict
ProtectHome=yes
PrivateDevices=yes
NoNewPrivileges=yes
CapabilityBoundingSet=
MemoryDenyWriteExecute=yes
RestrictAddressFamilies=AF_INET AF_INET6
SystemCallFilter=@system-service
SystemCallFilter=~@privileged
LimitNOFILE=200000
Restart=always

[Install]
WantedBy=multi-user.target
```

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now felis-relay
```

Then put a proxy in front, as above.

## Settings

In `.env` with Docker, otherwise in the service's environment.

| Variable | Default | Role |
| --- | --- | --- |
| `FELIS_RELAY_DOMAIN` | `localhost` | The certificate's domain (Compose only) |
| `FELIS_RELAY_LISTEN` | `127.0.0.1:8790` | Listening address (without Docker; the image sets its own) |
| `FELIS_RELAY_MAX_INSTANCES` | `50000` | Instances waiting at the same time |
| `FELIS_RELAY_MAX_INSTANCES_PER_ADDRESS` | `100` | The same, from one IP address (an IPv6 /64 counts as one) |
| `FELIS_RELAY_MAX_TUNNELS_PER_ADDRESS` | `512` | Tunnels opened by phones from one IP address |
| `FELIS_RELAY_MAX_TUNNELS` | `50000` | Tunnels open at the same time, in all |
| `FELIS_RELAY_MAX_TUNNELS_PER_INSTANCE` | `128` | The same, for one instance |
| `RUST_LOG` | `info` | How much is logged; `debug` shows connections |

A tunnel takes two open files; the Compose file allows 200,000.

## Day to day

```sh
docker compose logs -f relay                      # the log, without ids or IP addresses
git pull && docker compose pull && docker compose up -d   # update
docker compose down                               # stop
```

Nothing to back up: everything is in memory. After a restart, instances come back by themselves
within a minute, and phones need not be linked again.

## Good to know

- **It is open to all.** There are no accounts: whoever knows the address can connect
  their own Felis and use your bandwidth. It gives them no access to yours. Each IP address is
  limited, so nobody takes every place alone; to bound the whole, lower `FELIS_RELAY_MAX_INSTANCES`.
- **What you see as its host**: IP addresses, times and volumes. Never the content.
- **If it goes down**, phones no longer reach Felis, but Felis keeps running.

## When it does not work

| What you see | Where to look |
| --- | --- |
| You do not know where to look | Run the [check](#4-check-the-relay): it names what is wrong |
| `curl` gets no answer | DNS (`dig`), then the firewall, your host's included |
| Certificate error | `docker compose logs caddy`: port 80 must be reachable and DNS right. A wrong `AAAA` is enough to break it |
| Port 80 or 443 "already in use" | Another web server is running: [behind a proxy](#behind-an-existing-proxy) |
| `/health` answers, but Felis stays on "Connecting to the relay…" | The proxy changes `Host` or blocks WebSockets |
| Connections drop after a minute | The proxy's idle timeout is too short |
| Felis is connected, a phone does not find it | It was linked with the old relay: link it again |
