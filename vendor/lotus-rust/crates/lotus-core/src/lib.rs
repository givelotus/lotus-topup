//! Pure-Rust core primitives for the Lotus (`XPI`) protocol.
//!
//! Includes:
//! - [`hash`]: BLAKE3 domain-tagged hashing, branch MAST commitments, and indexed Merkle trees.
//! - [`address`]: Canonical `xpi1...` / `txpi1...` / `rxpi1...` typed address codec (type 0 & type 1).
//! - [`schnorr`]: BIP-340 Schnorr signing and verification via `k256` with zeroized secret keys.
//! - [`tx`]: Lotus v7 transaction wire codec, `TxId`, `TxHash`, and `SigMessage`.
//! - [`psbt`]: Lotus PSBT Profile 1 (`0x4c560001`) codec, validator, and combiner.

pub mod address;
pub mod hash;
pub mod psbt;
pub mod schnorr;
pub mod tx;
