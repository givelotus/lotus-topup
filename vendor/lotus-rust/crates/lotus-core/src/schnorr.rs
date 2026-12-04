//! Pure-Rust BIP-340 Schnorr signing and verification via `k256` with zeroized secret keys.

use k256::schnorr::{Signature as K256Signature, SigningKey, VerifyingKey};
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Errors from BIP-340 key parsing, signing, or verification.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SchnorrError {
    #[error("invalid secret key scalar")]
    InvalidSecretKey,
    #[error("invalid x-only public key")]
    InvalidPublicKey,
    #[error("invalid BIP-340 signature encoding")]
    InvalidSignatureEncoding,
    #[error("signature verification failed")]
    VerificationFailed,
    #[error("signing failed")]
    SigningFailed,
}

/// 32-byte secp256k1 secret key, automatically zeroized on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SecretKey(Zeroizing<[u8; 32]>);

impl SecretKey {
    /// Parse and validate a 32-byte big-endian secret key scalar (`1 <= sk < n`).
    pub fn from_bytes(bytes: [u8; 32]) -> Result<Self, SchnorrError> {
        let _ = SigningKey::from_bytes(&bytes).map_err(|_| SchnorrError::InvalidSecretKey)?;
        Ok(Self(Zeroizing::new(bytes)))
    }

    /// Borrow the raw 32-byte secret key material.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Derive the corresponding BIP-340 32-byte x-only public key.
    pub fn xonly_public_key(&self) -> XOnlyPublicKey {
        let sk = SigningKey::from_bytes(self.0.as_slice()).expect("validated secret key");
        let vk = sk.verifying_key();
        let bytes: [u8; 32] = vk.to_bytes().into();
        XOnlyPublicKey(bytes)
    }

    /// Deterministically sign a 32-byte message (such as a Lotus `SigMessage`) using BIP-340
    /// with zero auxiliary randomness (`aux_rand = [0u8; 32]`).
    pub fn sign(&self, msg: &[u8; 32]) -> Result<[u8; 64], SchnorrError> {
        self.sign_with_aux_rand(msg, &[0u8; 32])
    }

    /// Sign a 32-byte message using BIP-340 with explicit 32-byte auxiliary randomness.
    pub fn sign_with_aux_rand(
        &self,
        msg: &[u8; 32],
        aux_rand: &[u8; 32],
    ) -> Result<[u8; 64], SchnorrError> {
        let sk = SigningKey::from_bytes(self.0.as_slice()).map_err(|_| SchnorrError::InvalidSecretKey)?;
        let sig = sk
            .sign_raw(msg, aux_rand)
            .map_err(|_| SchnorrError::SigningFailed)?;
        Ok(sig.to_bytes())
    }
}

/// 32-byte BIP-340 x-only secp256k1 public key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct XOnlyPublicKey(pub [u8; 32]);

impl XOnlyPublicKey {
    /// Validate and wrap a 32-byte x-only public key.
    pub fn from_bytes(bytes: [u8; 32]) -> Result<Self, SchnorrError> {
        let _ = VerifyingKey::from_bytes(&bytes).map_err(|_| SchnorrError::InvalidPublicKey)?;
        Ok(Self(bytes))
    }

    /// Return the raw 32-byte x-only public key.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Verify a 64-byte BIP-340 Schnorr signature over a 32-byte message.
    pub fn verify(&self, msg: &[u8; 32], sig_bytes: &[u8; 64]) -> Result<(), SchnorrError> {
        let vk = VerifyingKey::from_bytes(&self.0).map_err(|_| SchnorrError::InvalidPublicKey)?;
        let sig = K256Signature::try_from(sig_bytes.as_slice())
            .map_err(|_| SchnorrError::InvalidSignatureEncoding)?;
        vk.verify_raw(msg, &sig)
            .map_err(|_| SchnorrError::VerificationFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bip340_vector_0_exact() {
        // BIP-340 test vector 0
        let sk_bytes: [u8; 32] =
            hex::decode("0000000000000000000000000000000000000000000000000000000000000003")
                .unwrap()
                .try_into()
                .unwrap();
        let aux: [u8; 32] =
            hex::decode("0000000000000000000000000000000000000000000000000000000000000000")
                .unwrap()
                .try_into()
                .unwrap();
        let msg: [u8; 32] =
            hex::decode("0000000000000000000000000000000000000000000000000000000000000000")
                .unwrap()
                .try_into()
                .unwrap();

        let sk = SecretKey::from_bytes(sk_bytes).unwrap();
        let pk = sk.xonly_public_key();
        assert_eq!(
            hex::encode(pk.as_bytes()),
            "f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9"
        );
        let sig = sk.sign_with_aux_rand(&msg, &aux).unwrap();
        assert_eq!(
            hex::encode(sig),
            "e907831f80848d1069a5371b402410364bdf1c5f8307b0084c55f1ce2dca821525f66a4a85ea8b71e482a74f382d2ce5ebeee8fdb2172f477df4900d310536c0"
        );
        pk.verify(&msg, &sig).unwrap();

        // Tampered message fails
        let mut bad_msg = msg;
        bad_msg[0] ^= 0x01;
        assert_eq!(pk.verify(&bad_msg, &sig), Err(SchnorrError::VerificationFailed));
    }

    #[test]
    fn rejects_zero_secret_key() {
        assert_eq!(SecretKey::from_bytes([0u8; 32]).err(), Some(SchnorrError::InvalidSecretKey));
    }
}
