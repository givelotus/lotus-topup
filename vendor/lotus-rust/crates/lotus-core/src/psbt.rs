//! Lotus Partially Signed Transaction Profile 1 (`0x4c560001`).
//!
//! Specification: `docs/lotus-v2/psbt.md`.
//! Fixtures: `docs/lotus-v2/examples/psbt-profile-vectors.json`.

use std::collections::BTreeMap;

use thiserror::Error;

use crate::hash::{Hash32, encode_compact_size, encode_length_prefixed};
use crate::tx::{
    CoinOutput, Cursor, INPUT_FLAG_SPEND, InputAuth, MAX_ARG_BYTES, MAX_WITNESS_ARGS, OutPoint,
    SigMode, Transaction, TxError,
};

/// BIP-174 container magic bytes (`"psbt\xff"`).
pub const PSBT_MAGIC: [u8; 5] = *b"psbt\xff";

/// Lotus PSBT Profile 1 version (`0x4c560001`, wire bytes `0100564c`).
pub const PSBT_VERSION_PROFILE_1: u32 = 0x4c56_0001;

/// Wire-frozen proprietary identifier for Lotus native PSBT records.
pub const LOTUS_V2_PROPRIETARY_ID: &[u8] = b"lotus-v2";

/// Profile resource limits (`docs/lotus-v2/psbt.md`).
pub const MAX_PSBT_BYTES: usize = 16_777_216;
pub const MAX_KEY_BYTES: usize = 1_024;
pub const MAX_VALUE_BYTES: usize = 8_388_608;
pub const MAX_MAP_RECORDS: usize = 4_096;
pub const MAX_COIN_BYTES: usize = 10_085;
pub const COIN_ENCODING_VERSION_V2: u8 = 2;

/// Standard PSBT global key types permitted in Profile 1.
const GLOBAL_INPUT_COUNT: u64 = 0x04;
const GLOBAL_OUTPUT_COUNT: u64 = 0x05;
const GLOBAL_VERSION: u64 = 0xfb;
const KEY_PROPRIETARY: u64 = 0xfc;

/// Lotus proprietary subtypes (global map).
pub const GLOBAL_SUBTYPE_CHAIN_ID: u64 = 0x01;
pub const GLOBAL_SUBTYPE_TX_TEMPLATE: u64 = 0x02;
pub const GLOBAL_SUBTYPE_UTXO_ROOT: u64 = 0x03;

/// Lotus proprietary subtypes (input map).
pub const INPUT_SUBTYPE_COIN: u64 = 0x01;
pub const INPUT_SUBTYPE_ARGUMENTS: u64 = 0x02;
pub const INPUT_SUBTYPE_SIGN_REQUEST: u64 = 0x03;
pub const INPUT_SUBTYPE_PARTIAL_SIG: u64 = 0x04;
pub const INPUT_SUBTYPE_FINAL_ARGUMENTS: u64 = 0x05;
pub const INPUT_SUBTYPE_COIN_PROOF: u64 = 0x06;
pub const INPUT_SUBTYPE_KEY_ORIGIN: u64 = 0x07;

/// Lotus proprietary subtypes (output map).
pub const OUTPUT_SUBTYPE_KEY_ORIGIN: u64 = 0x01;

/// Errors returned while decoding, validating, or combining a Lotus PSBT Profile 1 document.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PsbtError {
    #[error("invalid PSBT magic bytes")]
    InvalidMagic,
    #[error("PSBT exceeds maximum size ({0} > {MAX_PSBT_BYTES})")]
    ExceedsMaxSize(usize),
    #[error("wire error: {0}")]
    Wire(#[from] TxError),
    #[error("duplicate key in PSBT map")]
    DuplicateKey,
    #[error("map exceeds maximum record count ({MAX_MAP_RECORDS})")]
    TooManyRecords,
    #[error("forbidden standard key type 0x{0:02x}")]
    ForbiddenStandardKey(u64),
    #[error("unexpected keydata on fixed key")]
    UnexpectedKeyData,
    #[error("unknown critical lotus-v2 proprietary subtype 0x{0:02x}")]
    UnknownCriticalSubtype(u64),
    #[error("invalid field width for subtype 0x{0:02x}")]
    InvalidFieldWidth(u64),
    #[error("missing required global field: {0}")]
    MissingRequiredGlobal(&'static str),
    #[error("unsupported PSBT version (expected 0x4c560001)")]
    UnsupportedVersion,
    #[error("declared {kind} count {declared} does not match template count {expected}")]
    CountMismatch {
        kind: &'static str,
        declared: usize,
        expected: usize,
    },
    #[error("unsupported input flags 0x{0:02x} (profile 1 allows spend 0x01 only)")]
    UnsupportedInputFlags(u8),
    #[error("TX_TEMPLATE contains non-empty witness arguments")]
    NonEmptyTemplateArguments,
    #[error("invalid Coin-v2 record: {0}")]
    InvalidCoin(&'static str),
    #[error("COIN outpoint does not match template input {0}")]
    CoinOutpointMismatch(usize),
    #[error("witness index {witness} out of range (count {count})")]
    WitnessOutOfRange { witness: u16, count: usize },
    #[error("invalid SIGN_REQUEST: {0}")]
    InvalidSignRequest(&'static str),
    #[error("invalid PARTIAL_SIG: {0}")]
    InvalidPartialSig(&'static str),
    #[error("COIN_PROOF requires global UTXO_ROOT and input COIN")]
    MissingProofContext,
    #[error("invalid COIN_PROOF: {0}")]
    InvalidCoinProof(&'static str),
    #[error("invalid KEY_ORIGIN: {0}")]
    InvalidKeyOrigin(&'static str),
    #[error("combiner mismatch: {0}")]
    MergeMismatch(&'static str),
    #[error("key conflict while combining PSBTs")]
    KeyConflict,
}

/// Build a canonical `lotus-v2` proprietary key:
/// `fc || 08 || "lotus-v2" || CS(subtype) || keydata`.
pub fn proprietary_key(subtype: u64, keydata: &[u8]) -> Vec<u8> {
    let mut k = Vec::with_capacity(1 + 1 + LOTUS_V2_PROPRIETARY_ID.len() + 9 + keydata.len());
    encode_compact_size(KEY_PROPRIETARY, &mut k);
    encode_length_prefixed(LOTUS_V2_PROPRIETARY_ID, &mut k);
    encode_compact_size(subtype, &mut k);
    k.extend_from_slice(keydata);
    k
}

/// Decoded Coin-v2 record (`docs/lotus-v2/psbt.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoinV2 {
    pub outpoint: OutPoint,
    pub output: CoinOutput,
    pub creation_height: u64,
    pub creation_parent_mtp: u64,
    pub coinbase: bool,
    pub encoding_version: u8,
    pub fee_per_output: u64,
    pub expiration_height: u64,
}

impl CoinV2 {
    pub fn decode(bytes: &[u8]) -> Result<Self, PsbtError> {
        if bytes.len() > MAX_COIN_BYTES {
            return Err(PsbtError::InvalidCoin("exceeds MAX_COIN_BYTES"));
        }
        let mut cur = Cursor::new(bytes);
        let outpoint = OutPoint::decode(&mut cur)?;
        let output_bytes = cur.read_bytes(MAX_COIN_BYTES)?;
        let mut out_cur = Cursor::new(&output_bytes);
        let output = CoinOutput::decode(&mut out_cur)?;
        out_cur.finish()?;
        if let CoinOutput::Native(ref o) = output {
            if (o.flags & crate::tx::OUTPUT_FLAG_IS_BURN) != 0 {
                return Err(PsbtError::InvalidCoin("burn output cannot be a coin"));
            }
        }
        let creation_height = cur.read_u64_le()?;
        let creation_parent_mtp = cur.read_u64_le()?;
        let coinbase_byte = cur.read_u8()?;
        if coinbase_byte > 1 {
            return Err(PsbtError::InvalidCoin("coinbase flag must be 0 or 1"));
        }
        let encoding_version = cur.read_u8()?;
        if encoding_version != COIN_ENCODING_VERSION_V2 {
            return Err(PsbtError::InvalidCoin("encoding_version must be 2"));
        }
        let fee_per_output = cur.read_u64_le()?;
        let expiration_height = cur.read_u64_le()?;
        if expiration_height == 0 {
            return Err(PsbtError::InvalidCoin("expiration_height must be nonzero"));
        }
        cur.finish()?;
        Ok(Self {
            outpoint,
            output,
            creation_height,
            creation_parent_mtp,
            coinbase: coinbase_byte == 1,
            encoding_version,
            fee_per_output,
            expiration_height,
        })
    }
}

/// Decoded `SIGN_REQUEST` value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignRequest {
    pub scheme: u8,
    pub mode: SigMode,
    pub public_key: Vec<u8>,
}

/// Lotus PSBT Profile 1 (`0x4c560001`) container preserving canonical raw maps and
/// exposing validated typed fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Psbt {
    pub chain_id: Hash32,
    pub tx_template: Transaction,
    pub tx_template_bytes: Vec<u8>,
    pub utxo_root: Option<Hash32>,
    pub global_map: BTreeMap<Vec<u8>, Vec<u8>>,
    pub input_maps: Vec<BTreeMap<Vec<u8>, Vec<u8>>>,
    pub output_maps: Vec<BTreeMap<Vec<u8>, Vec<u8>>>,
}

impl Psbt {
    /// Create a minimal valid incomplete PSBT Profile 1 from `chain_id` and `tx_template`.
    pub fn from_template(chain_id: Hash32, tx_template: Transaction) -> Result<Self, PsbtError> {
        validate_template(&tx_template)?;
        let tx_template_bytes = tx_template.encode()?;

        let mut global_map = BTreeMap::new();
        let mut ic = Vec::new();
        encode_compact_size(tx_template.inputs.len() as u64, &mut ic);
        global_map.insert(vec![GLOBAL_INPUT_COUNT as u8], ic);

        let mut oc = Vec::new();
        encode_compact_size(tx_template.outputs.len() as u64, &mut oc);
        global_map.insert(vec![GLOBAL_OUTPUT_COUNT as u8], oc);

        global_map.insert(
            vec![GLOBAL_VERSION as u8],
            PSBT_VERSION_PROFILE_1.to_le_bytes().to_vec(),
        );
        global_map.insert(
            proprietary_key(GLOBAL_SUBTYPE_CHAIN_ID, &[]),
            chain_id.to_vec(),
        );
        global_map.insert(
            proprietary_key(GLOBAL_SUBTYPE_TX_TEMPLATE, &[]),
            tx_template_bytes.clone(),
        );

        let input_maps = vec![BTreeMap::new(); tx_template.inputs.len()];
        let output_maps = vec![BTreeMap::new(); tx_template.outputs.len()];

        Ok(Self {
            chain_id,
            tx_template,
            tx_template_bytes,
            utxo_root: None,
            global_map,
            input_maps,
            output_maps,
        })
    }

    /// Decode and strictly validate a binary Lotus PSBT Profile 1 document.
    pub fn decode(bytes: &[u8]) -> Result<Self, PsbtError> {
        if bytes.len() > MAX_PSBT_BYTES {
            return Err(PsbtError::ExceedsMaxSize(bytes.len()));
        }
        let mut cur = Cursor::new(bytes);
        if cur.take(5)? != PSBT_MAGIC {
            return Err(PsbtError::InvalidMagic);
        }

        let global_map = read_map(&mut cur)?;

        let mut version: Option<u32> = None;
        let mut input_count: Option<usize> = None;
        let mut output_count: Option<usize> = None;
        let mut chain_id: Option<Hash32> = None;
        let mut tx_template_bytes: Option<Vec<u8>> = None;
        let mut utxo_root: Option<Hash32> = None;

        for (k, v) in &global_map {
            match parse_key(k)? {
                ParsedKey::Standard { key_type, keydata } => match key_type {
                    GLOBAL_VERSION => {
                        if !keydata.is_empty() {
                            return Err(PsbtError::UnexpectedKeyData);
                        }
                        if v.len() != 4 {
                            return Err(PsbtError::UnsupportedVersion);
                        }
                        let ver = u32::from_le_bytes(v.as_slice().try_into().unwrap());
                        if ver != PSBT_VERSION_PROFILE_1 {
                            return Err(PsbtError::UnsupportedVersion);
                        }
                        version = Some(ver);
                    }
                    GLOBAL_INPUT_COUNT => {
                        if !keydata.is_empty() {
                            return Err(PsbtError::UnexpectedKeyData);
                        }
                        input_count = Some(read_exact_compact_size(v, 256)? as usize);
                    }
                    GLOBAL_OUTPUT_COUNT => {
                        if !keydata.is_empty() {
                            return Err(PsbtError::UnexpectedKeyData);
                        }
                        output_count = Some(read_exact_compact_size(v, 256)? as usize);
                    }
                    other => return Err(PsbtError::ForbiddenStandardKey(other)),
                },
                ParsedKey::LotusProprietary { subtype, keydata } => match subtype {
                    GLOBAL_SUBTYPE_CHAIN_ID => {
                        if !keydata.is_empty() {
                            return Err(PsbtError::UnexpectedKeyData);
                        }
                        let cid: Hash32 = v
                            .as_slice()
                            .try_into()
                            .map_err(|_| PsbtError::InvalidFieldWidth(subtype))?;
                        chain_id = Some(cid);
                    }
                    GLOBAL_SUBTYPE_TX_TEMPLATE => {
                        if !keydata.is_empty() {
                            return Err(PsbtError::UnexpectedKeyData);
                        }
                        tx_template_bytes = Some(v.clone());
                    }
                    GLOBAL_SUBTYPE_UTXO_ROOT => {
                        if !keydata.is_empty() {
                            return Err(PsbtError::UnexpectedKeyData);
                        }
                        let root: Hash32 = v
                            .as_slice()
                            .try_into()
                            .map_err(|_| PsbtError::InvalidFieldWidth(subtype))?;
                        utxo_root = Some(root);
                    }
                    s if s < 0x80 => return Err(PsbtError::UnknownCriticalSubtype(s)),
                    _ => {} // noncritical >= 0x80 preserved
                },
                ParsedKey::OtherProprietary => {} // unknown vendor preserved
            }
        }

        let _ = version.ok_or(PsbtError::MissingRequiredGlobal("VERSION"))?;
        let declared_inputs = input_count.ok_or(PsbtError::MissingRequiredGlobal("INPUT_COUNT"))?;
        let declared_outputs =
            output_count.ok_or(PsbtError::MissingRequiredGlobal("OUTPUT_COUNT"))?;
        let chain_id = chain_id.ok_or(PsbtError::MissingRequiredGlobal("CHAIN_ID"))?;
        let tx_template_bytes =
            tx_template_bytes.ok_or(PsbtError::MissingRequiredGlobal("TX_TEMPLATE"))?;

        let tx_template = Transaction::decode(&tx_template_bytes)?;
        validate_template(&tx_template)?;

        if declared_inputs != tx_template.inputs.len() {
            return Err(PsbtError::CountMismatch {
                kind: "input",
                declared: declared_inputs,
                expected: tx_template.inputs.len(),
            });
        }
        if declared_outputs != tx_template.outputs.len() {
            return Err(PsbtError::CountMismatch {
                kind: "output",
                declared: declared_outputs,
                expected: tx_template.outputs.len(),
            });
        }

        let mut input_maps = Vec::with_capacity(declared_inputs);
        for i in 0..declared_inputs {
            let map = read_map(&mut cur)?;
            validate_input_map(i, &tx_template.inputs[i], utxo_root.is_some(), &map)?;
            input_maps.push(map);
        }

        let mut output_maps = Vec::with_capacity(declared_outputs);
        for _ in 0..declared_outputs {
            let map = read_map(&mut cur)?;
            validate_output_map(&map)?;
            output_maps.push(map);
        }

        cur.finish()?;

        Ok(Self {
            chain_id,
            tx_template,
            tx_template_bytes,
            utxo_root,
            global_map,
            input_maps,
            output_maps,
        })
    }

    /// Serialize this PSBT in canonical unsigned lexicographic key order.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&PSBT_MAGIC);
        write_map(&self.global_map, &mut out);
        for m in &self.input_maps {
            write_map(m, &mut out);
        }
        for m in &self.output_maps {
            write_map(m, &mut out);
        }
        out
    }

    /// Combine two PSBT documents (BIP-174 / Lotus Profile 1 Combiner role).
    ///
    /// Requires equal `chain_id` and byte-identical `tx_template_bytes`.
    /// Equal repeated keys coalesce; differing values for the same key return [`PsbtError::KeyConflict`].
    pub fn merge(&self, other: &Self) -> Result<Self, PsbtError> {
        if self.chain_id != other.chain_id {
            return Err(PsbtError::MergeMismatch("chain_id differs"));
        }
        if self.tx_template_bytes != other.tx_template_bytes {
            return Err(PsbtError::MergeMismatch("tx_template differs"));
        }
        if self.input_maps.len() != other.input_maps.len()
            || self.output_maps.len() != other.output_maps.len()
        {
            return Err(PsbtError::MergeMismatch("map count differs"));
        }

        let global_map = merge_map(&self.global_map, &other.global_map)?;
        let mut input_maps = Vec::with_capacity(self.input_maps.len());
        for (a, b) in self.input_maps.iter().zip(&other.input_maps) {
            input_maps.push(merge_map(a, b)?);
        }
        let mut output_maps = Vec::with_capacity(self.output_maps.len());
        for (a, b) in self.output_maps.iter().zip(&other.output_maps) {
            output_maps.push(merge_map(a, b)?);
        }

        let combined = Self {
            chain_id: self.chain_id,
            tx_template: self.tx_template.clone(),
            tx_template_bytes: self.tx_template_bytes.clone(),
            utxo_root: self.utxo_root.or(other.utxo_root),
            global_map,
            input_maps,
            output_maps,
        };
        // Re-validate combined document
        Self::decode(&combined.encode())
    }
}

enum ParsedKey<'a> {
    Standard { key_type: u64, keydata: &'a [u8] },
    LotusProprietary { subtype: u64, keydata: &'a [u8] },
    OtherProprietary,
}

fn parse_key(key: &[u8]) -> Result<ParsedKey<'_>, PsbtError> {
    let mut cur = Cursor::new(key);
    let key_type = cur.read_compact_size(MAX_PSBT_BYTES as u64)?;
    if key_type != KEY_PROPRIETARY {
        return Ok(ParsedKey::Standard {
            key_type,
            keydata: &key[cur.position()..],
        });
    }
    let id = cur.read_bytes(MAX_KEY_BYTES)?;
    let subtype = cur.read_compact_size(MAX_PSBT_BYTES as u64)?;
    if id.as_slice() == LOTUS_V2_PROPRIETARY_ID {
        Ok(ParsedKey::LotusProprietary {
            subtype,
            keydata: &key[cur.position()..],
        })
    } else {
        Ok(ParsedKey::OtherProprietary)
    }
}

fn read_map(cur: &mut Cursor<'_>) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, PsbtError> {
    let mut map = BTreeMap::new();
    loop {
        let key = cur.read_bytes(MAX_KEY_BYTES)?;
        if key.is_empty() {
            return Ok(map);
        }
        if map.len() >= MAX_MAP_RECORDS {
            return Err(PsbtError::TooManyRecords);
        }
        // Validate key CompactSize framing immediately
        let _ = parse_key(&key)?;
        let val = cur.read_bytes(MAX_VALUE_BYTES)?;
        if map.insert(key, val).is_some() {
            return Err(PsbtError::DuplicateKey);
        }
    }
}

fn write_map(map: &BTreeMap<Vec<u8>, Vec<u8>>, out: &mut Vec<u8>) {
    for (k, v) in map {
        encode_length_prefixed(k, out);
        encode_length_prefixed(v, out);
    }
    out.push(0x00);
}

fn merge_map(
    a: &BTreeMap<Vec<u8>, Vec<u8>>,
    b: &BTreeMap<Vec<u8>, Vec<u8>>,
) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, PsbtError> {
    let mut out = a.clone();
    for (k, v) in b {
        match out.get(k) {
            Some(existing) if existing != v => return Err(PsbtError::KeyConflict),
            Some(_) => {}
            None => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Ok(out)
}

fn read_exact_compact_size(bytes: &[u8], cap: u64) -> Result<u64, PsbtError> {
    let mut cur = Cursor::new(bytes);
    let val = cur.read_compact_size(cap)?;
    cur.finish()?;
    Ok(val)
}

fn validate_template(tx: &Transaction) -> Result<(), PsbtError> {
    for inp in &tx.inputs {
        match &inp.auth {
            InputAuth::Spend { witnesses, .. } => {
                for w in witnesses {
                    if !w.args.is_empty() {
                        return Err(PsbtError::NonEmptyTemplateArguments);
                    }
                }
            }
            _ => return Err(PsbtError::UnsupportedInputFlags(inp.flags())),
        }
        debug_assert_eq!(inp.flags(), INPUT_FLAG_SPEND);
    }
    Ok(())
}

fn decode_arg_vector(bytes: &[u8]) -> Result<Vec<Vec<u8>>, PsbtError> {
    let mut cur = Cursor::new(bytes);
    let count = cur.read_compact_size(MAX_WITNESS_ARGS as u64)? as usize;
    let mut args = Vec::with_capacity(count);
    for _ in 0..count {
        args.push(cur.read_bytes(MAX_ARG_BYTES)?);
    }
    cur.finish()?;
    Ok(args)
}

fn validate_key_origin(keydata: &[u8], value: &[u8]) -> Result<(), PsbtError> {
    if keydata.len() != 33 || (keydata[0] != 0x02 && keydata[0] != 0x03) {
        return Err(PsbtError::InvalidKeyOrigin("keydata must be 33-byte SEC pubkey"));
    }
    if value.len() < 4 || !(value.len() - 4).is_multiple_of(4) || (value.len() - 4) / 4 > 255 {
        return Err(PsbtError::InvalidKeyOrigin("invalid fingerprint/path width"));
    }
    Ok(())
}

fn validate_input_map(
    input_index: usize,
    tx_input: &crate::tx::Input,
    has_utxo_root: bool,
    map: &BTreeMap<Vec<u8>, Vec<u8>>,
) -> Result<(), PsbtError> {
    let witness_count = tx_input.witness_count();
    let mut has_coin = false;
    let mut has_coin_proof = false;
    let mut arguments: BTreeMap<u16, Vec<Vec<u8>>> = BTreeMap::new();
    let mut sign_requests: BTreeMap<(u16, u16), SignRequest> = BTreeMap::new();
    let mut partial_sigs: BTreeMap<(u16, u16), Vec<u8>> = BTreeMap::new();

    for (k, v) in map {
        match parse_key(k)? {
            ParsedKey::Standard { key_type, .. } => {
                return Err(PsbtError::ForbiddenStandardKey(key_type));
            }
            ParsedKey::OtherProprietary => {}
            ParsedKey::LotusProprietary { subtype, keydata } => match subtype {
                INPUT_SUBTYPE_COIN => {
                    if !keydata.is_empty() {
                        return Err(PsbtError::UnexpectedKeyData);
                    }
                    let coin = CoinV2::decode(v)?;
                    if coin.outpoint != tx_input.prev_out {
                        return Err(PsbtError::CoinOutpointMismatch(input_index));
                    }
                    has_coin = true;
                }
                INPUT_SUBTYPE_ARGUMENTS => {
                    if keydata.len() != 2 {
                        return Err(PsbtError::InvalidFieldWidth(subtype));
                    }
                    let w = u16::from_le_bytes(keydata.try_into().unwrap());
                    if (w as usize) >= witness_count {
                        return Err(PsbtError::WitnessOutOfRange {
                            witness: w,
                            count: witness_count,
                        });
                    }
                    let args = decode_arg_vector(v)?;
                    arguments.insert(w, args);
                }
                INPUT_SUBTYPE_SIGN_REQUEST => {
                    if keydata.len() != 4 {
                        return Err(PsbtError::InvalidFieldWidth(subtype));
                    }
                    let w = u16::from_le_bytes(keydata[0..2].try_into().unwrap());
                    let a = u16::from_le_bytes(keydata[2..4].try_into().unwrap());
                    if (w as usize) >= witness_count {
                        return Err(PsbtError::WitnessOutOfRange {
                            witness: w,
                            count: witness_count,
                        });
                    }
                    if v.len() < 2 {
                        return Err(PsbtError::InvalidSignRequest("truncated"));
                    }
                    let scheme = v[0];
                    let mode = SigMode::from_u8(v[1])
                        .ok_or(PsbtError::InvalidSignRequest("invalid mode"))?;
                    let pubkey = &v[2..];
                    match scheme {
                        0 => {
                            if pubkey.len() != 32 {
                                return Err(PsbtError::InvalidSignRequest(
                                    "scheme 0 requires 32-byte x-only key",
                                ));
                            }
                        }
                        1 | 2 => {
                            if pubkey.len() != 33 && pubkey.len() != 65 {
                                return Err(PsbtError::InvalidSignRequest(
                                    "schemes 1/2 require 33- or 65-byte SEC key",
                                ));
                            }
                        }
                        _ => return Err(PsbtError::InvalidSignRequest("unsupported scheme")),
                    }
                    sign_requests.insert(
                        (w, a),
                        SignRequest {
                            scheme,
                            mode,
                            public_key: pubkey.to_vec(),
                        },
                    );
                }
                INPUT_SUBTYPE_PARTIAL_SIG => {
                    if keydata.len() != 4 {
                        return Err(PsbtError::InvalidFieldWidth(subtype));
                    }
                    let w = u16::from_le_bytes(keydata[0..2].try_into().unwrap());
                    let a = u16::from_le_bytes(keydata[2..4].try_into().unwrap());
                    partial_sigs.insert((w, a), v.clone());
                }
                INPUT_SUBTYPE_FINAL_ARGUMENTS => {
                    if keydata.len() != 2 {
                        return Err(PsbtError::InvalidFieldWidth(subtype));
                    }
                    let w = u16::from_le_bytes(keydata.try_into().unwrap());
                    if (w as usize) >= witness_count {
                        return Err(PsbtError::WitnessOutOfRange {
                            witness: w,
                            count: witness_count,
                        });
                    }
                    let _ = decode_arg_vector(v)?;
                }
                INPUT_SUBTYPE_COIN_PROOF => {
                    if !keydata.is_empty() {
                        return Err(PsbtError::UnexpectedKeyData);
                    }
                    validate_coin_proof_framing(v)?;
                    has_coin_proof = true;
                }
                INPUT_SUBTYPE_KEY_ORIGIN => {
                    validate_key_origin(keydata, v)?;
                }
                s if s < 0x80 => return Err(PsbtError::UnknownCriticalSubtype(s)),
                _ => {}
            },
        }
    }

    if has_coin_proof && (!has_utxo_root || !has_coin) {
        return Err(PsbtError::MissingProofContext);
    }

    for &(w, a) in sign_requests.keys() {
        let args = arguments
            .get(&w)
            .ok_or(PsbtError::InvalidSignRequest("missing ARGUMENTS for witness"))?;
        let slot = args
            .get(a as usize)
            .ok_or(PsbtError::InvalidSignRequest("argument slot out of range"))?;
        if !slot.is_empty() {
            return Err(PsbtError::InvalidSignRequest("signature slot must be empty"));
        }
    }

    for (&slot, sig) in &partial_sigs {
        let req = sign_requests
            .get(&slot)
            .ok_or(PsbtError::InvalidPartialSig("orphan PARTIAL_SIG without SIGN_REQUEST"))?;
        match req.scheme {
            0 => match req.mode {
                SigMode::Full => {
                    if sig.len() != 64 {
                        return Err(PsbtError::InvalidPartialSig(
                            "scheme 0 mode 0 signature must be exactly 64 bytes",
                        ));
                    }
                }
                SigMode::OwnInputAllOutputs | SigMode::OwnInputOneOutput => {
                    if sig.len() != 65 || sig[64] != req.mode as u8 {
                        return Err(PsbtError::InvalidPartialSig(
                            "scheme 0 mode 1/2 signature must be 65 bytes ending in mode byte",
                        ));
                    }
                }
            },
            1 | 2 => {
                let expected_ht = match req.mode {
                    SigMode::Full => 0x41,
                    SigMode::OwnInputAllOutputs => 0xc1,
                    SigMode::OwnInputOneOutput => 0xc3,
                };
                if sig.is_empty() || *sig.last().unwrap() != expected_ht {
                    return Err(PsbtError::InvalidPartialSig(
                        "legacy bridge signature has wrong hash type byte",
                    ));
                }
            }
            _ => unreachable!(),
        }
    }

    Ok(())
}

fn validate_coin_proof_framing(bytes: &[u8]) -> Result<(), PsbtError> {
    let mut cur = Cursor::new(bytes);
    let bitmap = cur.read_h32()?;
    let popcount: u64 = bitmap.iter().map(|b| b.count_ones() as u64).sum();
    let sibling_count = cur.read_compact_size(256)?;
    if sibling_count != popcount {
        return Err(PsbtError::InvalidCoinProof("sibling_count != popcount(bitmap)"));
    }
    let needed = (sibling_count as usize) * 32;
    let _ = cur.take(needed)?;
    cur.finish()?;
    Ok(())
}

fn validate_output_map(map: &BTreeMap<Vec<u8>, Vec<u8>>) -> Result<(), PsbtError> {
    for (k, v) in map {
        match parse_key(k)? {
            ParsedKey::Standard { key_type, .. } => {
                return Err(PsbtError::ForbiddenStandardKey(key_type));
            }
            ParsedKey::OtherProprietary => {}
            ParsedKey::LotusProprietary { subtype, keydata } => match subtype {
                OUTPUT_SUBTYPE_KEY_ORIGIN => validate_key_origin(keydata, v)?,
                s if s < 0x80 => return Err(PsbtError::UnknownCriticalSubtype(s)),
                _ => {}
            },
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn psbt_profile_vectors_exact_conformance() {
        let vectors_json = include_str!("../../../../../docs/lotus-v2/examples/psbt-profile-vectors.json");
        let root: Value = serde_json::from_str(vectors_json).expect("valid vectors json");

        let positive = root["positive"].as_array().expect("positive array");
        assert!(!positive.is_empty());
        for entry in positive {
            let name = entry["name"].as_str().unwrap();
            let raw = hex::decode(entry["hex"].as_str().unwrap()).unwrap();
            let psbt = Psbt::decode(&raw)
                .unwrap_or_else(|e| panic!("positive vector `{name}` failed: {e}"));
            let expected_hex = entry
                .get("canonical_hex")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| entry["hex"].as_str().unwrap());
            assert_eq!(
                hex::encode(psbt.encode()),
                expected_hex,
                "canonical round-trip mismatch for `{name}`"
            );
        }

        let negative = root["negative"].as_array().expect("negative array");
        assert!(!negative.is_empty());
        for entry in negative {
            let name = entry["name"].as_str().unwrap();
            let raw = hex::decode(entry["hex"].as_str().unwrap()).unwrap();
            assert!(
                Psbt::decode(&raw).is_err(),
                "negative vector `{name}` unexpectedly succeeded"
            );
        }

        let left = Psbt::decode(&hex::decode(root["merge"]["left_hex"].as_str().unwrap()).unwrap())
            .unwrap();
        let right =
            Psbt::decode(&hex::decode(root["merge"]["right_hex"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(left.merge(&right), Err(PsbtError::KeyConflict));
    }
}
