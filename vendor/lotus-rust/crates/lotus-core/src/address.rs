//! Canonical Lotus typed address encoder and decoder (`xpi1...`, `txpi1...`, `rxpi1...`).
//!
//! Specification: `docs/lotus-v2/addresses.md`.
//!
//! Layout: `<hrp> "1" <type: 1 sym> <payload: 52 syms> <checksum: 8 syms>`
//! - Type 0 (`q`): explicit 32-byte MAST branch root.
//! - Type 1 (`p`): 32-byte BLAKE3 keyhash of a BIP-340 x-only public key.
//! - Types 2..=31: rejected.

use std::fmt;

use thiserror::Error;

use crate::hash::{Hash32, branch_leaf, keyhash, keyhash_program};

/// CashAddr / Lotus 32-symbol alphabet.
pub const CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";

/// 40-bit BCH PolyMod constants (exact literals from `docs/lotus-v2/addresses.md`).
pub const K_XPI: u64 = 0xb70061479e;
pub const K_TXPI: u64 = 0xadda0f1635;
pub const K_RXPI: u64 = 0x8172b45d63;

const GEN: [u64; 5] = [
    0x98f2bc8e61,
    0x79b76d99e2,
    0xf33e5fb3c4,
    0xae2eabe2a8,
    0x1e4f43e470,
];

const BODY_SYMBOLS: usize = 61;
const PAYLOAD_SYMBOLS: usize = 52;

/// Lotus network prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Network {
    Mainnet,
    Testnet,
    Regtest,
}

impl Network {
    /// Human-readable prefix (`xpi`, `txpi`, or `rxpi`).
    pub const fn hrp(self) -> &'static str {
        match self {
            Network::Mainnet => "xpi",
            Network::Testnet => "txpi",
            Network::Regtest => "rxpi",
        }
    }

    /// 40-bit BCH checksum constant `K[hrp]`.
    pub const fn checksum_constant(self) -> u64 {
        match self {
            Network::Mainnet => K_XPI,
            Network::Testnet => K_TXPI,
            Network::Regtest => K_RXPI,
        }
    }

    /// Parse a lowercase HRP into a [`Network`].
    pub fn from_hrp(hrp: &str) -> Option<Self> {
        match hrp {
            "xpi" => Some(Network::Mainnet),
            "txpi" => Some(Network::Testnet),
            "rxpi" => Some(Network::Regtest),
            _ => None,
        }
    }
}

/// Supported Lotus address payload types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AddressType {
    /// Type 0 (`q`): explicit 32-byte MAST branch root.
    BranchRoot = 0,
    /// Type 1 (`p`): 32-byte BLAKE3 keyhash of an x-only public key.
    KeyHash = 1,
}

/// Strict ordered decode errors matching `docs/lotus-v2/addresses.md`.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AddressError {
    #[error("mixed case")]
    MixedCase,
    #[error("unknown prefix")]
    UnknownPrefix,
    #[error("bad length")]
    BadLength,
    #[error("bad character")]
    BadCharacter,
    #[error("bad checksum")]
    BadChecksum,
    #[error("unknown version")]
    UnknownVersion,
    #[error("nonzero padding")]
    NonzeroPadding,
    #[error("wrong network: expected {expected:?}, got {actual:?}")]
    WrongNetwork { expected: Network, actual: Network },
}

/// Decoded Lotus address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Address {
    pub network: Network,
    pub address_type: AddressType,
    pub payload: Hash32,
}

impl Address {
    /// Construct a type-0 address from an explicit 32-byte branch root.
    pub const fn from_branch_root(network: Network, root: Hash32) -> Self {
        Self {
            network,
            address_type: AddressType::BranchRoot,
            payload: root,
        }
    }

    /// Construct a type-1 address from a 32-byte BLAKE3 keyhash.
    pub const fn from_keyhash(network: Network, kh: Hash32) -> Self {
        Self {
            network,
            address_type: AddressType::KeyHash,
            payload: kh,
        }
    }

    /// Construct a type-1 address from a 32-byte BIP-340 x-only public key.
    pub fn from_xonly_pubkey(network: Network, xonly_pubkey: &[u8; 32]) -> Self {
        Self::from_keyhash(network, keyhash(xonly_pubkey))
    }

    /// Resolve the canonical 32-byte MAST branch root for this address.
    ///
    /// - Type 0: returns `payload` directly.
    /// - Type 1: expands `keyhash_program(payload)` and returns `branch_leaf(program)`.
    pub fn branch_root(&self) -> Hash32 {
        match self.address_type {
            AddressType::BranchRoot => self.payload,
            AddressType::KeyHash => branch_leaf(&keyhash_program(&self.payload)),
        }
    }

    /// Encode this address into its canonical lowercase string.
    pub fn encode(&self) -> String {
        let mut syms = [0u8; BODY_SYMBOLS];
        syms[0] = self.address_type as u8;

        // Pack 256-bit payload << 4 into 52 five-bit symbols (MSB first).
        let payload_syms = bytes_to_5bit_padded(&self.payload);
        syms[1..1 + PAYLOAD_SYMBOLS].copy_from_slice(&payload_syms);

        let checksum = polymod(&syms) ^ self.network.checksum_constant();
        for i in 0..8 {
            syms[1 + PAYLOAD_SYMBOLS + i] = ((checksum >> (5 * (7 - i))) & 0x1f) as u8;
        }

        let hrp = self.network.hrp();
        let mut out = String::with_capacity(hrp.len() + 1 + BODY_SYMBOLS);
        out.push_str(hrp);
        out.push('1');
        for s in syms {
            out.push(CHARSET[s as usize] as char);
        }
        out
    }

    /// Strictly decode an address string (accepts all-lowercase or all-uppercase, rejects mixed case).
    pub fn decode(input: &str) -> Result<Self, AddressError> {
        // 1. mixed case
        let has_lower = input.bytes().any(|b| b.is_ascii_lowercase());
        let has_upper = input.bytes().any(|b| b.is_ascii_uppercase());
        if has_lower && has_upper {
            return Err(AddressError::MixedCase);
        }
        let lower = input.to_ascii_lowercase();

        // 2. unknown prefix (split at the LAST '1')
        let sep = lower.rfind('1').ok_or(AddressError::UnknownPrefix)?;
        let hrp = &lower[..sep];
        let body = &lower[sep + 1..];
        let network = Network::from_hrp(hrp).ok_or(AddressError::UnknownPrefix)?;

        // 3. bad length
        if body.len() != BODY_SYMBOLS {
            return Err(AddressError::BadLength);
        }

        // 4. bad character
        let mut syms = [0u8; BODY_SYMBOLS];
        for (i, b) in body.bytes().enumerate() {
            syms[i] = decode_char(b).ok_or(AddressError::BadCharacter)?;
        }

        // 5. bad checksum
        if polymod(&syms) != network.checksum_constant() {
            return Err(AddressError::BadChecksum);
        }

        // 6. unknown version
        let address_type = match syms[0] {
            0 => AddressType::BranchRoot,
            1 => AddressType::KeyHash,
            _ => return Err(AddressError::UnknownVersion),
        };

        // 7. nonzero padding & payload extraction
        let payload = five_bit_to_bytes_checked(&syms[1..1 + PAYLOAD_SYMBOLS])?;

        Ok(Self {
            network,
            address_type,
            payload,
        })
    }

    /// Decode an address and verify it matches `expected` network (step 8: `WrongNetwork`).
    pub fn decode_for_network(input: &str, expected: Network) -> Result<Self, AddressError> {
        let addr = Self::decode(input)?;
        if addr.network != expected {
            return Err(AddressError::WrongNetwork {
                expected,
                actual: addr.network,
            });
        }
        Ok(addr)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.encode())
    }
}

/// 40-bit BCH PolyMod (cashaddr generator, no prefix expansion, no final `^ 1`).
pub fn polymod(symbols: &[u8]) -> u64 {
    let mut c: u64 = 1;
    for &d in symbols {
        let c0 = c >> 35;
        c = ((c & 0x07_ffff_ffff) << 5) ^ (d as u64);
        for (i, &g) in GEN.iter().enumerate() {
            if ((c0 >> i) & 1) != 0 {
                c ^= g;
            }
        }
    }
    c
}

fn decode_char(b: u8) -> Option<u8> {
    CHARSET.iter().position(|&c| c == b).map(|i| i as u8)
}

/// Convert 32 bytes (256 bits) + 4 trailing zero bits -> 52 five-bit symbols (MSB first).
fn bytes_to_5bit_padded(bytes: &[u8; 32]) -> [u8; PAYLOAD_SYMBOLS] {
    let mut out = [0u8; PAYLOAD_SYMBOLS];
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut idx = 0usize;
    for &b in bytes {
        acc = (acc << 8) | (b as u32);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out[idx] = ((acc >> bits) & 0x1f) as u8;
            idx += 1;
        }
    }
    // Remaining 1 bit (256 % 5 == 1) padded with 4 zero bits.
    debug_assert_eq!(bits, 1);
    out[idx] = ((acc << 4) & 0x1f) as u8;
    debug_assert_eq!(idx + 1, PAYLOAD_SYMBOLS);
    out
}

/// Convert 52 five-bit symbols (260 bits) -> 32 bytes, requiring the low 4 padding bits to be zero.
fn five_bit_to_bytes_checked(syms: &[u8]) -> Result<[u8; 32], AddressError> {
    debug_assert_eq!(syms.len(), PAYLOAD_SYMBOLS);
    let mut out = [0u8; 32];
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut idx = 0usize;
    for &s in syms {
        acc = (acc << 5) | (s as u32);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out[idx] = ((acc >> bits) & 0xff) as u8;
            idx += 1;
        }
    }
    debug_assert_eq!(idx, 32);
    debug_assert_eq!(bits, 4);
    if (acc & 0x0f) != 0 {
        return Err(AddressError::NonzeroPadding);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_reward_wallet_mainnet_and_testnet_vectors() {
        let xonly: [u8; 32] =
            hex::decode("672aff8dc5ba75cd7d6babb2240eed954a50f2863a249e2e654ed9fd0fa1fdab")
                .unwrap()
                .try_into()
                .unwrap();

        let mainnet = Address::from_xonly_pubkey(Network::Mainnet, &xonly);
        assert_eq!(
            mainnet.encode(),
            "xpi1pmuv6d58e3n6hn3yursftdpsm0x4aml9nakzy5vntrvqu82f849vqacwkmxke"
        );
        let decoded_main = Address::decode_for_network(&mainnet.encode(), Network::Mainnet).unwrap();
        assert_eq!(decoded_main, mainnet);

        let testnet = Address::from_xonly_pubkey(Network::Testnet, &xonly);
        assert_eq!(
            testnet.encode(),
            "txpi1pmuv6d58e3n6hn3yursftdpsm0x4aml9nakzy5vntrvqu82f849vq7nrs8jmj"
        );
        let decoded_test = Address::decode_for_network(&testnet.encode(), Network::Testnet).unwrap();
        assert_eq!(decoded_test, testnet);

        // Uppercase QR form accepted
        let upper = mainnet.encode().to_ascii_uppercase();
        assert_eq!(Address::decode(&upper).unwrap(), mainnet);
    }

    #[test]
    fn scalar_1_regtest_type1_vector() {
        // docs/lotus-v2/addresses.md lines 77-80
        let xonly: [u8; 32] =
            hex::decode("79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798")
                .unwrap()
                .try_into()
                .unwrap();
        let addr = Address::from_xonly_pubkey(Network::Regtest, &xonly);
        assert_eq!(
            addr.encode(),
            "rxpi1pl8e2pv6n7jp0g9fgrk36qzff6z98mxnynqz57hhkvga4tq8xqlmsq2859j5u"
        );
        assert_eq!(
            hex::encode(addr.branch_root()),
            "84f3ac422780d391bc9210fa6e19dc8d0fd2bb1acd390e065c6a0acda9f667bb"
        );
    }

    #[test]
    fn type0_example_branch_root_vector() {
        // docs/lotus-v2/addresses.md line 169
        let addr_str = "xpi1q80z6tf5zlwd794z4dpe28fehp3qdt2lg8q3jz3mzacmrqw20vseq37xlywnx";
        let decoded = Address::decode(addr_str).unwrap();
        assert_eq!(decoded.network, Network::Mainnet);
        assert_eq!(decoded.address_type, AddressType::BranchRoot);
        assert_eq!(decoded.encode(), addr_str);
        assert_eq!(decoded.branch_root(), decoded.payload);
    }

    #[test]
    fn strict_rejection_reasons() {
        let valid = "xpi1pmuv6d58e3n6hn3yursftdpsm0x4aml9nakzy5vntrvqu82f849vqacwkmxke";

        // 1. Mixed case
        let mixed = format!("X{}", &valid[1..]);
        assert_eq!(Address::decode(&mixed), Err(AddressError::MixedCase));

        // 2. Unknown prefix
        assert_eq!(
            Address::decode("btc1pmuv6d58e3n6hn3yursftdpsm0x4aml9nakzy5vntrvqu82f849vqacwkmxke"),
            Err(AddressError::UnknownPrefix)
        );
        assert_eq!(
            Address::decode("no_separator_here"),
            Err(AddressError::UnknownPrefix)
        );

        // 3. Bad length
        assert_eq!(
            Address::decode(&valid[..valid.len() - 1]),
            Err(AddressError::BadLength)
        );

        // 4. Bad character ('b' is not in CHARSET)
        let bad_char = format!("{}b{}", &valid[..5], &valid[6..]);
        assert_eq!(Address::decode(&bad_char), Err(AddressError::BadCharacter));

        // 5. Bad checksum
        let mut flipped = valid.as_bytes().to_vec();
        flipped[10] = if flipped[10] == b'q' { b'p' } else { b'q' };
        let flipped_str = String::from_utf8(flipped).unwrap();
        assert_eq!(Address::decode(&flipped_str), Err(AddressError::BadChecksum));

        // 6. Unknown version (craft valid checksum with version=2)
        let mut syms = [0u8; BODY_SYMBOLS];
        syms[0] = 2;
        let chk = polymod(&syms) ^ K_XPI;
        for i in 0..8 {
            syms[1 + PAYLOAD_SYMBOLS + i] = ((chk >> (5 * (7 - i))) & 0x1f) as u8;
        }
        let body: String = syms.iter().map(|&s| CHARSET[s as usize] as char).collect();
        let bad_ver = format!("xpi1{body}");
        assert_eq!(Address::decode(&bad_ver), Err(AddressError::UnknownVersion));

        // 7. Nonzero padding (craft valid checksum with version=0 and last payload sym = 1)
        let mut syms = [0u8; BODY_SYMBOLS];
        syms[0] = 0;
        syms[PAYLOAD_SYMBOLS] = 1; // sets low 4 padding bits to 1
        let chk = polymod(&syms) ^ K_XPI;
        for i in 0..8 {
            syms[1 + PAYLOAD_SYMBOLS + i] = ((chk >> (5 * (7 - i))) & 0x1f) as u8;
        }
        let body: String = syms.iter().map(|&s| CHARSET[s as usize] as char).collect();
        let bad_pad = format!("xpi1{body}");
        assert_eq!(Address::decode(&bad_pad), Err(AddressError::NonzeroPadding));

        // 8. Wrong network
        assert_eq!(
            Address::decode_for_network(valid, Network::Testnet),
            Err(AddressError::WrongNetwork {
                expected: Network::Testnet,
                actual: Network::Mainnet
            })
        );
    }
}
