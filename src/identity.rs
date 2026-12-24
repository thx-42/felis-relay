use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;

/// What comes before the 32 bytes of an Ed25519 key in its DER form (RFC 8410).
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];
const CONTEXT: &str = "felis-relay/1";

/// An instance's answer to the challenge.
#[derive(Deserialize)]
pub struct Proof {
    key: String,
    signature: String,
}

pub fn random<const N: usize>() -> Result<[u8; N], ring::error::Unspecified> {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes)?;
    Ok(bytes)
}

pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// The instance's id, once it proved that it holds the key the id names. The
/// host is signed too: another relay cannot replay the proof here.
pub fn verify(proof: &Proof, host: &str, challenge: &[u8]) -> Option<String> {
    let key = URL_SAFE_NO_PAD.decode(&proof.key).ok()?;
    let signature = URL_SAFE_NO_PAD.decode(&proof.signature).ok()?;
    let message = [CONTEXT.as_bytes(), b"\n", host.as_bytes(), b"\n", challenge].concat();
    UnparsedPublicKey::new(&ED25519, &key)
        .verify(&message, &signature)
        .ok()?;
    let spki = [SPKI_PREFIX.as_slice(), &key].concat();
    Some(encode(digest(&SHA256, &spki).as_ref()))
}
