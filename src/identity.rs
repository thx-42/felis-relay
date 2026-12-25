use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

/// What comes before the 32 bytes of an Ed25519 key in its DER form (RFC 8410).
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];
const CONTEXT: &str = "felis-relay/1";

/// An instance's answer to the challenge.
#[derive(Deserialize, Serialize)]
pub struct Proof {
    pub key: String,
    pub signature: String,
}

pub fn random<const N: usize>() -> Result<[u8; N], ring::error::Unspecified> {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes)?;
    Ok(bytes)
}

pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// What an instance signs to prove itself to the relay called `host`.
pub fn statement(host: &str, challenge: &[u8]) -> Vec<u8> {
    [CONTEXT.as_bytes(), b"\n", host.as_bytes(), b"\n", challenge].concat()
}

/// The id of who holds this public key.
pub fn id_of(key: &[u8]) -> String {
    let spki = [SPKI_PREFIX.as_slice(), key].concat();
    encode(digest(&SHA256, &spki).as_ref())
}

/// The instance's id, once it proved that it holds the key the id names. The
/// host is signed too: another relay cannot replay the proof here.
pub fn verify(proof: &Proof, host: &str, challenge: &[u8]) -> Option<String> {
    let key = URL_SAFE_NO_PAD.decode(&proof.key).ok()?;
    let signature = URL_SAFE_NO_PAD.decode(&proof.signature).ok()?;
    UnparsedPublicKey::new(&ED25519, &key)
        .verify(&statement(host, challenge), &signature)
        .ok()?;
    Some(id_of(&key))
}
