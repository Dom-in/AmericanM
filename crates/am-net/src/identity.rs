//! A player's identity: an Ed25519 key made on first start and kept in the
//! AmericanM folder. Servers know a player by its public key (bans, admin
//! rights), and the challenge-response in the handshake proves the client
//! holds the private half. No central account service is involved.

use std::path::Path;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::{Error, Result};

pub struct Identity {
    key: SigningKey,
}

impl Identity {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let seed: [u8; 32] = bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| Error::Identity(format!("{} is damaged", path.display())))?;
                Ok(Self {
                    key: SigningKey::from_bytes(&seed),
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let key = SigningKey::generate(&mut rand::rngs::OsRng);
                am_shared::fsx::write_atomic(path, &key.to_bytes())
                    .map_err(|e| Error::Identity(e.to_string()))?;
                Ok(Self { key })
            }
            Err(source) => Err(Error::Io {
                path: path.to_owned(),
                source,
            }),
        }
    }

    pub fn generate() -> Self {
        Self {
            key: SigningKey::generate(&mut rand::rngs::OsRng),
        }
    }

    pub fn public_key(&self) -> [u8; 32] {
        self.key.verifying_key().to_bytes()
    }

    pub fn sign_challenge(&self, nonce: &[u8; 32]) -> Vec<u8> {
        self.key.sign(&challenge_message(nonce)).to_bytes().to_vec()
    }
}

fn challenge_message(nonce: &[u8; 32]) -> Vec<u8> {
    let mut m = am_protocol::AUTH_CONTEXT.to_vec();
    m.extend_from_slice(nonce);
    m
}

pub fn verify_challenge(public_key: &[u8; 32], nonce: &[u8; 32], signature: &[u8]) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(public_key) else {
        return false;
    };
    let Ok(sig) = <[u8; 64]>::try_from(signature) else {
        return false;
    };
    vk.verify_strict(&challenge_message(nonce), &Signature::from_bytes(&sig))
        .is_ok()
}

/// Short printable form of a public key, used as the player's identifier
/// in permissions and ban lists: `key:<first 16 hex digits>`.
pub fn principal(public_key: &[u8; 32]) -> String {
    format!("key:{}", &hex::encode(public_key)[..16])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persisted_key_signs_and_verifies() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("identity.key");
        let a = Identity::load_or_create(&p).unwrap();
        let b = Identity::load_or_create(&p).unwrap();
        assert_eq!(a.public_key(), b.public_key());
        let nonce = [3u8; 32];
        let sig = a.sign_challenge(&nonce);
        assert!(verify_challenge(&a.public_key(), &nonce, &sig));
        assert!(!verify_challenge(&a.public_key(), &[4u8; 32], &sig));
        assert!(!verify_challenge(
            &Identity::generate().public_key(),
            &nonce,
            &sig
        ));
        assert!(!verify_challenge(&a.public_key(), &nonce, &sig[..10]));
    }
}
