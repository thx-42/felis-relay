# Protocole du relais, version 1

Trois acteurs : l'**instance** de felis, le **téléphone**, et le **relais** entre les deux. Chacun
ouvre des WebSocket *vers* le relais ; personne n'a de port à ouvrir. « base64url » s'entend sans
`=`.

## Identité

L'instance a une clé Ed25519. Son **id** est `base64url(SHA-256(clé publique au format SPKI DER))`.
Chaque téléphone a aussi sa **clé d'accès**, 32 octets aléatoires que le relais ne connaît jamais. Le
téléphone reçoit l'adresse du relais, l'id et sa clé par le QR code affiché par l'instance. Celle
du QR code ne sert qu'à relier : en se connectant, le téléphone en reçoit une nouvelle dans le tunnel
(`relay_key`, à côté du jeton de session), qui vaut aussi longtemps que sa session.

## 1. L'instance attend : `GET /v1/instance`

1. Le relais envoie un message binaire : 32 octets aléatoires, le défi.
2. L'instance répond en texte `{"key": …, "signature": …}` : sa clé publique brute (32 octets) et la
   signature de `felis-relay/1\n<hôte>\n<défi>`, en base64url. L'hôte est celui de l'en-tête `Host` :
   un relais malveillant ne peut pas rejouer la preuve auprès d'un autre.
3. Le relais envoie le texte `ready`, puis un texte par appel : le **ticket**.

Une nouvelle connexion de la même instance remplace l'ancienne.

## 2. Le téléphone appelle : `GET /v1/connect/<id>`

`404` : personne n'attend sous cet id. `503` : trop de tunnels. Sinon le relais prévient l'instance.

## 3. L'instance répond : `GET /v1/accept/<ticket>`

Un ticket sert une fois et expire en 10 secondes. Le relais recopie ensuite les messages binaires
de l'un à l'autre, sans les lire. Un message fait au plus 1 Mio. Quand un côté part, l'autre est fermé.

Chaque client envoie un ping toutes les 30 secondes ; 90 secondes de silence ferment la connexion.

`429` à l'étape 1 ou 2 : trop de connexions depuis cette adresse IP.

## Dans le tunnel, hors de portée du relais

1. **TLS 1.3**, où l'instance est le serveur. Son certificat est auto-signé avec sa clé Ed25519. Le
   téléphone vérifie seulement que le hachage de cette clé est l'id, et la signature de la poignée
   de main : ni autorité, ni nom, ni date.
2. Le téléphone envoie les 32 octets de la clé d'accès. Si elle ne vaut rien ou plus,
   l'instance répond un `401` HTTP fixe et coupe, sans lire la suite : le relais, qui connaît l'id, ne
   peut donc pas parler à l'instance, et un téléphone délié l'apprend.
3. Puis du HTTP/1.1 ordinaire. Chaque connexion de l'app a son tunnel.

## Ce que le relais sait quand même

Les adresses IP des deux côtés, l'id de l'instance, les heures, le nombre et la taille des échanges.
Il peut couper ou ralentir. Il ne peut ni lire, ni modifier, ni se faire passer pour l'instance.
