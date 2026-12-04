use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use hmac::{Hmac, Mac};
use rand::{RngCore, rngs::OsRng};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::ZeroizeOnDrop;

#[derive(Debug, Error)]
#[error("Stored checkout data could not be processed.")]
pub struct CryptoError;

#[derive(Clone, ZeroizeOnDrop)]
pub struct Keys {
    capabilities: [u8; 32],
    envelope: [u8; 32],
    addresses: [u8; 32],
}

fn keyed(key: &[u8; 32], domain: &[u8], value: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("valid HMAC key");
    mac.update(domain);
    mac.update(&[0]);
    mac.update(value);
    mac.finalize().into_bytes().into()
}

pub fn hash(value: impl AsRef<[u8]>) -> [u8; 32] {
    Sha256::digest(value.as_ref()).into()
}

impl Keys {
    pub fn new(root: &[u8; 32]) -> Self {
        Self {
            capabilities: keyed(root, b"lotus-topup/v1/tokens", b""),
            envelope: keyed(root, b"lotus-topup/v1/aead", b""),
            addresses: keyed(root, b"lotus-topup/v1/mock-addresses", b""),
        }
    }

    pub fn token(&self, kind: &[u8], idempotency: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(keyed(&self.capabilities, kind, idempotency))
    }

    pub fn address_key(&self, seed: &[u8]) -> [u8; 32] {
        keyed(&self.addresses, b"address", seed)
    }

    pub fn encrypt(&self, aad: &[u8], data: &impl Serialize) -> Result<Vec<u8>, CryptoError> {
        let mut nonce = [0_u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let data = serde_json::to_vec(data).map_err(|_| CryptoError)?;
        let cipher = XChaCha20Poly1305::new_from_slice(&self.envelope).map_err(|_| CryptoError)?;
        let encrypted = cipher
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: &data, aad })
            .map_err(|_| CryptoError)?;
        let mut record = vec![1];
        record.extend_from_slice(&nonce);
        record.extend(encrypted);
        Ok(record)
    }

    pub fn decrypt<T: DeserializeOwned>(
        &self,
        aad: &[u8],
        record: &[u8],
    ) -> Result<T, CryptoError> {
        if record.first() != Some(&1) || record.len() < 41 {
            return Err(CryptoError);
        }
        let cipher = XChaCha20Poly1305::new_from_slice(&self.envelope).map_err(|_| CryptoError)?;
        let data = cipher
            .decrypt(
                XNonce::from_slice(&record[1..25]),
                Payload {
                    msg: &record[25..],
                    aad,
                },
            )
            .map_err(|_| CryptoError)?;
        serde_json::from_slice(&data).map_err(|_| CryptoError)
    }
}

pub fn valid_token(raw: &str) -> bool {
    raw.len() == 43
        && URL_SAFE_NO_PAD
            .decode(raw)
            .is_ok_and(|bytes| bytes.len() == 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_roles_and_encrypted_records_have_separate_domains() {
        let keys = Keys::new(&[3; 32]);
        let secret = keys.token(b"receipt", b"example");
        let status = keys.token(b"status", b"example");
        assert!(valid_token(&secret));
        assert_ne!(secret, status);
        let blob = keys.encrypt(b"order-a:gift", &"redeem-1234").unwrap();
        assert_ne!(blob, keys.encrypt(b"order-a:gift", &"redeem-1234").unwrap());
        assert!(!blob.windows(11).any(|window| window == b"redeem-1234"));
        assert_eq!(
            keys.decrypt::<String>(b"order-a:gift", &blob).unwrap(),
            "redeem-1234"
        );
        assert!(keys.decrypt::<String>(b"order-b:gift", &blob).is_err());
    }
}
