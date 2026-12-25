# Héberger son propre relais

[English](SELF-HOSTING.md)

Felis utilise par défaut un relais déjà en place : **ce guide n'est utile que si tu veux le tien**.
Compte un quart d'heure. Le relais ne peut pas lire ce qui passe, le tien pas plus qu'un autre
([PROTOCOL.md](PROTOCOL.md)).

## Ce qu'il faut

- Un serveur Linux joignable depuis Internet. Le relais prend quelques Mo de mémoire au repos ;
  c'est la bande passante qui compte : tout ce que tes téléphones échangent y passe deux fois, une
  fois en entrée, une fois en sortie.
- [Docker](https://docs.docker.com/engine/install/) avec Compose, et `git`.
- Un nom de domaine, `relay.example.com` dans la suite.
- Les ports **80** et **443** libres et ouverts. S'ils servent déjà : [derrière un proxy](#derrière-un-proxy-déjà-en-place).

## 1. Le nom de domaine

Chez ton registraire, crée un enregistrement `A` de `relay.example.com` vers l'adresse IPv4 du
serveur, et `AAAA` seulement s'il a une IPv6 qui fonctionne. Vérifie avant de continuer :

```sh
dig +short relay.example.com
```

## 2. Le pare-feu

Ouvre 80 et 443 en TCP, sur le serveur et dans la console de ton hébergeur s'il en a une. Avec ufw :

```sh
sudo ufw allow 80,443/tcp
```

Le port 8790 n'a pas à être ouvert : Compose ne l'expose que sur la machine elle-même.

## 3. Lancer le relais

```sh
git clone https://github.com/thx-42/felis-relay
cd felis-relay
cp .env.example .env
nano .env                       # FELIS_RELAY_DOMAIN=relay.example.com
docker compose up -d
```

Rien ne se compile sur ton serveur : GitHub construit l'image (`ghcr.io/thx-42/felis-relay`, pour Intel/AMD
et ARM) à chaque changement, une fois les tests passés. Caddy obtient ensuite le certificat tout seul et le
renouvelle. Depuis un **autre** ordinateur :

```sh
curl https://relay.example.com/health
# {"name":"felis-relay","sees_address":true}
```

## 4. Vérifier le relais

Depuis un **autre** ordinateur que le serveur, avec Docker :

```sh
docker run --rm ghcr.io/thx-42/felis-relay check wss://relay.example.com
```

Le testeur joue à la fois un Felis et un téléphone, à travers ton relais : adresses, certificat,
WebSocket, échanges dans les deux sens, huit téléphones en même temps, débit, tentatives
d'usurpation, puis une connexion silencieuse pendant 75 secondes. Il ne touche à aucun vrai Felis.

- `ok` : ça marche ; `note` : ça marche, mais c'est bon à savoir ;
- `FAIL` : à corriger, avec la piste juste en dessous.

Le relais est validé quand la dernière ligne dit **`This relay works`** (code de sortie 0, sinon 1).
Relance-le après une mise à jour ou un changement de proxy.

Sans Docker : `felis-relay check wss://relay.example.com`. Depuis le serveur lui-même, `docker compose
run --rm --no-deps relay check wss://relay.example.com` marche aussi, mais ne prouve pas que le pare-feu
laisse entrer.

## 5. Le dire à Felis

Avec le compte administrateur : **Réglages › Sécurité › Téléphones › Relais**, écris
`wss://relay.example.com` et enregistre. « Tes téléphones trouvent Felis où qu'ils soient »
s'affiche une fois la connexion faite.

Puis relie **à nouveau** chaque téléphone avec « Relier un téléphone » : l'adresse du relais est
dans le QR code, un téléphone déjà relié continue de chercher l'ancien.

Pour en faire le relais par défaut d'une instance, sans passer par l'écran, démarre-la avec
`FELIS_RELAY_URL=wss://relay.example.com`. Vide, l'instance n'utilise aucun relais.

> Si Felis a déjà une adresse en `https://`, il n'utilise pas de relais : les téléphones y vont
> directement.

## Derrière un proxy déjà en place

Lance seulement le relais, sans Caddy ; il écoute sur `127.0.0.1:8790` :

```sh
docker compose up -d relay
```

Le proxy doit garder l'en-tête **`Host`** (l'instance le signe : s'il change, elle est refusée),
laisser passer les **WebSocket**, donner l'adresse du visiteur dans **`X-Forwarded-For`** (sans elle,
les limites par adresse ne s'appliquent pas, et le journal le dit), et ne pas couper avant **60 secondes** de silence.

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

Chaque tunnel prend deux connexions au proxy : avec beaucoup de monde, augmente
`worker_connections`.

Si le proxy tourne lui-même dans Docker, `127.0.0.1` désigne son propre conteneur : mets-le sur le
réseau du relais et vise `http://relay:8790`.

## Construire l'image soi-même

Pour faire tourner tes propres changements, ou ne pas dépendre de la nôtre :

```sh
docker build -t ghcr.io/thx-42/felis-relay .
docker compose up -d
```

`docker compose pull` revient à celle qui est publiée.

## Sans Docker

Il faut [Rust](https://rustup.rs) et un compilateur C (`build-essential` sur Debian).

```sh
cargo build --release --locked
sudo install target/release/felis-relay /usr/local/bin/
```

`/etc/systemd/system/felis-relay.service` :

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

Mets ensuite un proxy devant, comme ci-dessus.

## Réglages

Dans `.env` avec Docker, sinon dans l'environnement du service.

| Variable | Défaut | Rôle |
| --- | --- | --- |
| `FELIS_RELAY_DOMAIN` | `localhost` | Domaine du certificat (Compose seulement) |
| `FELIS_RELAY_LISTEN` | `127.0.0.1:8790` | Adresse d'écoute (sans Docker ; l'image fixe la sienne) |
| `FELIS_RELAY_MAX_INSTANCES` | `50000` | Instances en attente en même temps |
| `FELIS_RELAY_MAX_INSTANCES_PER_ADDRESS` | `100` | Les mêmes, depuis une adresse IP (un /64 IPv6 compte pour une) |
| `FELIS_RELAY_MAX_TUNNELS_PER_ADDRESS` | `512` | Tunnels ouverts par des téléphones depuis une adresse IP |
| `FELIS_RELAY_MAX_TUNNELS` | `50000` | Tunnels ouverts en même temps, en tout |
| `FELIS_RELAY_MAX_TUNNELS_PER_INSTANCE` | `128` | Les mêmes, pour une instance |
| `RUST_LOG` | `info` | Détail du journal ; `debug` montre les connexions |

Un tunnel prend deux fichiers ouverts ; le fichier Compose en permet 200 000.

## Au quotidien

```sh
docker compose logs -f relay                      # le journal, sans id ni adresse IP
git pull && docker compose pull && docker compose up -d   # mettre à jour
docker compose down                               # arrêter
```

Rien à sauvegarder : tout est en mémoire. Après un redémarrage, les instances reviennent seules, en
une minute au plus, et les téléphones n'ont pas à être reliés de nouveau.

## Bon à savoir

- **Il est ouvert à tous.** Il n'y a pas de compte : qui connaît l'adresse peut y connecter son
  propre Felis et utiliser ta bande passante. Ça ne lui donne aucun accès au tien. Chaque adresse
  IP est limitée, donc personne ne prend toutes les places à lui seul ; pour borner l'ensemble, baisse
  `FELIS_RELAY_MAX_INSTANCES`.
- **Ce que tu vois en l'hébergeant** : les adresses IP, les heures et les volumes. Jamais le contenu.
- **S'il tombe**, les téléphones ne joignent plus Felis, mais Felis continue de tourner.

## Si ça ne marche pas

| Ce que tu vois | À regarder |
| --- | --- |
| Tu ne sais pas où chercher | Lance le [testeur](#4-vérifier-le-relais) : il nomme ce qui bloque |
| `curl` ne répond pas | Le DNS (`dig`), puis le pare-feu, celui de l'hébergeur compris |
| Erreur de certificat | `docker compose logs caddy` : le port 80 doit être joignable et le DNS juste. Une `AAAA` fausse suffit à le faire échouer |
| Port 80 ou 443 « already in use » | Un autre serveur web tourne : [derrière un proxy](#derrière-un-proxy-déjà-en-place) |
| `/health` répond, mais Felis reste sur « Connexion au relais… » | Le proxy change `Host` ou bloque les WebSocket |
| Les connexions tombent au bout d'une minute | Le délai d'inactivité du proxy est trop court |
| Felis est connecté, un téléphone ne le trouve pas | Il a été relié avec l'ancien relais : relie-le à nouveau |
