# felis-relay

Permet à l'app téléphone de joindre un [felis](https://github.com/thx-42/felis) qui tourne derrière
une box ou sur un Mac, sans rien ouvrir ni régler. Le trafic est chiffré de bout en bout : le relais
recopie des octets qu'il ne peut pas lire ([PROTOCOL.md](PROTOCOL.md)).

Ce dépôt est un sous-module de felis (`apps/relay`). Aucune base de données, aucun fichier : tout
est en mémoire, un redémarrage se répare tout seul.

## L'héberger

Un serveur avec Docker, et un nom de domaine qui pointe dessus (`A`, et `AAAA` s'il a de l'IPv6).

```sh
git clone https://github.com/thx-42/felis-relay && cd felis-relay
FELIS_RELAY_DOMAIN=relay.example.com docker compose up -d --build
curl https://relay.example.com/health   # {"name":"felis-relay"}
```

Caddy obtient le certificat (ports 80 et 443). Derrière un autre proxy inverse, lancer seulement
`docker compose up -d --build relay` et envoyer le domaine vers `127.0.0.1:8790`, en gardant
l'en-tête `Host`, en laissant passer les WebSocket et avec un délai d'inactivité d'au moins 60 s.

Puis, dans felis : Réglages › Sécurité › Téléphones › Relais. Les téléphones déjà reliés doivent
l'être à nouveau.

| Variable | Défaut | Rôle |
| --- | --- | --- |
| `FELIS_RELAY_LISTEN` | `127.0.0.1:8790` | Adresse d'écoute |
| `FELIS_RELAY_MAX_INSTANCES` | `50000` | Instances en attente |
| `FELIS_RELAY_MAX_TUNNELS` | `50000` | Tunnels ouverts en même temps |
| `FELIS_RELAY_MAX_TUNNELS_PER_INSTANCE` | `128` | Les mêmes, par instance |
| `RUST_LOG` | `info` | Journal ; ni id ni adresse IP n'y sont écrits |

Un tunnel prend deux connexions : la limite de fichiers ouverts (`nofile`) doit suivre. N'importe
quelle instance peut s'inscrire : il n'y a ni compte ni quota de débit.

## Développer

`cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`
