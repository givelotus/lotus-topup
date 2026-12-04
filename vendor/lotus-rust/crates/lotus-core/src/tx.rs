//! Lotus v7 transaction wire codec, `TxId`, `TxHash`, and `SigMessage`.
//!
//! Specification: `docs/lotus-v2/decisions/encoding-and-signatures.md` (P01).

use std::collections::HashSet;

use thiserror::Error;

use crate::hash::{
    Hash32, TAG_INPUTCORE, TAG_INPUTFULL, TAG_SIGHASH, TAG_TXHASH, TAG_TXID, coins_root,
    encode_compact_size, encode_length_prefixed, indexed_tree_root, output_leaf, own_input_hash,
    tagged_hash,
};

/// Lotus transaction wire version (always 7).
pub const TX_VERSION_V7: u32 = 7;

/// Input authorization flags.
pub const INPUT_FLAG_SPEND: u8 = 0x01;
pub const INPUT_FLAG_COINBASE: u8 = 0x02;
pub const INPUT_FLAG_MINT: u8 = 0x03;

/// Output flags.
pub const OUTPUT_FLAG_HAS_TOKEN: u8 = 0x01;
pub const OUTPUT_FLAG_IS_BURN: u8 = 0x02;
pub const OUTPUT_FLAG_HAS_STATE: u8 = 0x04;

/// Leading tag byte of a legacy-bridge coin output (`80 || value:u64 || Bytes(scriptPubKey)`).
pub const LEGACY_COIN_OUTPUT_TAG: u8 = 0x80;

/// Consensus bounds (C06 / P01 / P05).
pub const MAX_INPUTS: usize = 256;
pub const MAX_OUTPUTS: usize = 256;
pub const MAX_OUTPUT_BRANCHES: usize = 16;
pub const MAX_OUTPUT_PATHS: usize = 16;
pub const MAX_WITNESSES_PER_INPUT: usize = 16;
pub const MAX_SCRIPT_BYTES: usize = 8_192;
pub const MAX_LEGACY_SCRIPT_BYTES: usize = 10_000;
pub const MAX_SIBLINGS: usize = 64;
pub const MAX_WITNESS_ARGS: usize = 64;
pub const MAX_ARG_BYTES: usize = 8_192;

/// Errors returned by the Lotus v7 transaction codec or sighash calculation.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TxError {
    #[error("unexpected end of input: needed {needed} bytes, {remaining} remaining")]
    Truncated { needed: usize, remaining: usize },
    #[error("trailing bytes: {0}")]
    TrailingBytes(usize),
    #[error("non-minimal CompactSize encoding")]
    NonMinimalCompactSize,
    #[error("limit exceeded: {value} > {max}")]
    LimitExceeded { value: u64, max: u64 },
    #[error("unsupported transaction version {0} (expected 7)")]
    UnsupportedVersion(u32),
    #[error("invalid lock field: kind={kind}, value={value}")]
    InvalidLock { kind: u8, value: u64 },
    #[error("invalid input count: {0}")]
    InvalidInputCount(usize),
    #[error("invalid output count: {0}")]
    InvalidOutputCount(usize),
    #[error("invalid input flags: 0x{0:02x}")]
    InvalidInputFlags(u8),
    #[error("invalid coinbase data: {0}")]
    InvalidCoinbaseData(&'static str),
    #[error("invalid output flags: 0x{0:02x}")]
    InvalidOutputFlags(u8),
    #[error("output commitment ({0}) must be nonzero")]
    ZeroOutputCommitment(&'static str),
    #[error("invalid output branches: {0}")]
    InvalidBranches(&'static str),
    #[error("invalid output paths: {0}")]
    InvalidPaths(&'static str),
    #[error("invalid input index {index} for {count} inputs")]
    InputIndexOutOfRange { index: usize, count: usize },
    #[error("invalid output index {index} for {count} outputs")]
    OutputIndexOutOfRange { index: usize, count: usize },
    #[error("resolved coin count {provided} does not match input count {expected}")]
    CoinCountMismatch { provided: usize, expected: usize },
    #[error("missing resolved coin for spend input {0}")]
    MissingResolvedCoin(usize),
    #[error("sighash mode {mode:?} is not valid for input kind")]
    InvalidSigModeForInput { mode: SigMode },
}

/// Safe bounded byte cursor for wire decoding.
pub struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8], TxError> {
        let rem = self.remaining();
        if n > rem {
            return Err(TxError::Truncated {
                needed: n,
                remaining: rem,
            });
        }
        let slice = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    pub fn read_u8(&mut self) -> Result<u8, TxError> {
        Ok(self.take(1)?[0])
    }

    pub fn read_u16_le(&mut self) -> Result<u16, TxError> {
        let b: [u8; 2] = self.take(2)?.try_into().unwrap();
        Ok(u16::from_le_bytes(b))
    }

    pub fn read_u32_le(&mut self) -> Result<u32, TxError> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(b))
    }

    pub fn read_u64_le(&mut self) -> Result<u64, TxError> {
        let b: [u8; 8] = self.take(8)?.try_into().unwrap();
        Ok(u64::from_le_bytes(b))
    }

    pub fn read_h32(&mut self) -> Result<Hash32, TxError> {
        let b: [u8; 32] = self.take(32)?.try_into().unwrap();
        Ok(b)
    }

    pub fn read_compact_size(&mut self, cap: u64) -> Result<u64, TxError> {
        let tag = self.read_u8()?;
        let val = match tag {
            0..=252 => tag as u64,
            253 => {
                let n = self.read_u16_le()? as u64;
                if n < 253 {
                    return Err(TxError::NonMinimalCompactSize);
                }
                n
            }
            254 => {
                let n = self.read_u32_le()? as u64;
                if n <= u16::MAX as u64 {
                    return Err(TxError::NonMinimalCompactSize);
                }
                n
            }
            255 => {
                let n = self.read_u64_le()?;
                if n <= u32::MAX as u64 {
                    return Err(TxError::NonMinimalCompactSize);
                }
                n
            }
        };
        if val > cap {
            return Err(TxError::LimitExceeded {
                value: val,
                max: cap,
            });
        }
        Ok(val)
    }

    pub fn read_bytes(&mut self, cap: usize) -> Result<Vec<u8>, TxError> {
        let len = self.read_compact_size(cap as u64)? as usize;
        Ok(self.take(len)?.to_vec())
    }

    pub fn finish(&self) -> Result<(), TxError> {
        let rem = self.remaining();
        if rem != 0 {
            return Err(TxError::TrailingBytes(rem));
        }
        Ok(())
    }
}

/// Outpoint referencing a previous transaction output (`prev_txid:h32 || prev_index:u32`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutPoint {
    pub txid: Hash32,
    pub index: u32,
}

impl OutPoint {
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.txid);
        out.extend_from_slice(&self.index.to_le_bytes());
    }

    pub fn decode(cur: &mut Cursor<'_>) -> Result<Self, TxError> {
        let txid = cur.read_h32()?;
        let index = cur.read_u32_le()?;
        Ok(Self { txid, index })
    }
}

/// Single MAST branch witness (`Bytes(script) || Vec(h32 sibling) || Vec(Bytes(arg))`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchWitness {
    pub script: Vec<u8>,
    pub siblings: Vec<Hash32>,
    pub args: Vec<Vec<u8>>,
}

impl BranchWitness {
    /// Serialize `CoreWitness = Bytes(script) || Vec(h32 sibling)` (omitting arguments).
    pub fn encode_core(&self, out: &mut Vec<u8>) {
        encode_length_prefixed(&self.script, out);
        encode_compact_size(self.siblings.len() as u64, out);
        for sib in &self.siblings {
            out.extend_from_slice(sib);
        }
    }

    /// Serialize full `BranchWitness = CoreWitness || Vec(Bytes(arg))`.
    pub fn encode_full(&self, out: &mut Vec<u8>) {
        self.encode_core(out);
        encode_compact_size(self.args.len() as u64, out);
        for arg in &self.args {
            encode_length_prefixed(arg, out);
        }
    }

    pub fn decode(cur: &mut Cursor<'_>) -> Result<Self, TxError> {
        let script = cur.read_bytes(MAX_SCRIPT_BYTES)?;
        let sib_count = cur.read_compact_size(MAX_SIBLINGS as u64)? as usize;
        if cur.remaining() < sib_count.saturating_mul(32) {
            return Err(TxError::Truncated {
                needed: sib_count * 32,
                remaining: cur.remaining(),
            });
        }
        let mut siblings = Vec::with_capacity(sib_count);
        for _ in 0..sib_count {
            siblings.push(cur.read_h32()?);
        }
        let arg_count = cur.read_compact_size(MAX_WITNESS_ARGS as u64)? as usize;
        let mut args = Vec::with_capacity(arg_count);
        for _ in 0..arg_count {
            args.push(cur.read_bytes(MAX_ARG_BYTES)?);
        }
        Ok(Self {
            script,
            siblings,
            args,
        })
    }
}

/// Input authorization payload discriminated by `Input.flags`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputAuth {
    /// `0x01`: Spend input (`CS(path_index) || Vec(BranchWitness)`).
    Spend {
        path_index: u64,
        witnesses: Vec<BranchWitness>,
    },
    /// `0x02`: Coinbase input (`Vec(Bytes(data))`, count 0 or 1; data 1..=8192).
    Coinbase { data: Option<Vec<u8>> },
    /// `0x03`: Mint input (single `BranchWitness`).
    Mint { witness: BranchWitness },
}

/// Lotus v7 transaction input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub prev_out: OutPoint,
    pub sequence: u32,
    pub auth: InputAuth,
}

impl Input {
    pub const fn flags(&self) -> u8 {
        match self.auth {
            InputAuth::Spend { .. } => INPUT_FLAG_SPEND,
            InputAuth::Coinbase { .. } => INPUT_FLAG_COINBASE,
            InputAuth::Mint { .. } => INPUT_FLAG_MINT,
        }
    }

    /// Number of branch witnesses carried by this input (0 for coinbase, 1 for mint).
    pub fn witness_count(&self) -> usize {
        match &self.auth {
            InputAuth::Spend { witnesses, .. } => witnesses.len(),
            InputAuth::Coinbase { .. } => 0,
            InputAuth::Mint { .. } => 1,
        }
    }

    /// Encode `InputCore(i)` (omitting witness argument vectors).
    pub fn encode_core(&self, out: &mut Vec<u8>) {
        self.prev_out.encode(out);
        out.extend_from_slice(&self.sequence.to_le_bytes());
        out.push(self.flags());
        match &self.auth {
            InputAuth::Spend {
                path_index,
                witnesses,
            } => {
                encode_compact_size(*path_index, out);
                encode_compact_size(witnesses.len() as u64, out);
                for w in witnesses {
                    w.encode_core(out);
                }
            }
            InputAuth::Coinbase { data } => match data {
                None => out.push(0x00),
                Some(d) => {
                    out.push(0x01);
                    encode_length_prefixed(d, out);
                }
            },
            InputAuth::Mint { witness } => {
                witness.encode_core(out);
            }
        }
    }

    /// Encode full wire `Input(i)`.
    pub fn encode_full(&self, out: &mut Vec<u8>) {
        self.prev_out.encode(out);
        out.extend_from_slice(&self.sequence.to_le_bytes());
        out.push(self.flags());
        match &self.auth {
            InputAuth::Spend {
                path_index,
                witnesses,
            } => {
                encode_compact_size(*path_index, out);
                encode_compact_size(witnesses.len() as u64, out);
                for w in witnesses {
                    w.encode_full(out);
                }
            }
            InputAuth::Coinbase { data } => match data {
                None => out.push(0x00),
                Some(d) => {
                    out.push(0x01);
                    encode_length_prefixed(d, out);
                }
            },
            InputAuth::Mint { witness } => {
                witness.encode_full(out);
            }
        }
    }

    pub fn decode(cur: &mut Cursor<'_>) -> Result<Self, TxError> {
        let prev_out = OutPoint::decode(cur)?;
        let sequence = cur.read_u32_le()?;
        let flags = cur.read_u8()?;
        let auth = match flags {
            INPUT_FLAG_SPEND => {
                let path_index = cur.read_compact_size((MAX_OUTPUT_PATHS - 1) as u64)?;
                let w_count = cur.read_compact_size(MAX_WITNESSES_PER_INPUT as u64)? as usize;
                let mut witnesses = Vec::with_capacity(w_count);
                for _ in 0..w_count {
                    witnesses.push(BranchWitness::decode(cur)?);
                }
                InputAuth::Spend {
                    path_index,
                    witnesses,
                }
            }
            INPUT_FLAG_COINBASE => {
                let count = cur.read_compact_size(1)?;
                let data = if count == 0 {
                    None
                } else {
                    let bytes = cur.read_bytes(MAX_ARG_BYTES)?;
                    if bytes.is_empty() {
                        return Err(TxError::InvalidCoinbaseData("empty present element"));
                    }
                    Some(bytes)
                };
                InputAuth::Coinbase { data }
            }
            INPUT_FLAG_MINT => {
                let witness = BranchWitness::decode(cur)?;
                InputAuth::Mint { witness }
            }
            other => return Err(TxError::InvalidInputFlags(other)),
        };
        Ok(Self {
            prev_out,
            sequence,
            auth,
        })
    }
}

/// Lotus v7 native output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub flags: u8,
    pub value: u64,
    pub token_id: Option<Hash32>,
    pub state_root: Option<Hash32>,
    pub branches: Vec<Hash32>,
    pub paths: Vec<Vec<u8>>,
}

impl Output {
    /// Construct a standard native spendable payment output (`flags=0`, single branch, `paths=[[0]]`).
    pub fn native_payment(value: u64, branch_root: Hash32) -> Self {
        Self {
            flags: 0,
            value,
            token_id: None,
            state_root: None,
            branches: vec![branch_root],
            paths: vec![vec![0]],
        }
    }

    /// Validate structural consensus rules for this output.
    pub fn validate(&self) -> Result<(), TxError> {
        if (self.flags & !0x07) != 0
            || ((self.flags & OUTPUT_FLAG_IS_BURN) != 0 && (self.flags & OUTPUT_FLAG_HAS_STATE) != 0)
        {
            return Err(TxError::InvalidOutputFlags(self.flags));
        }
        let has_token = (self.flags & OUTPUT_FLAG_HAS_TOKEN) != 0;
        let has_state = (self.flags & OUTPUT_FLAG_HAS_STATE) != 0;
        let is_burn = (self.flags & OUTPUT_FLAG_IS_BURN) != 0;

        match (has_token, self.token_id) {
            (true, Some(tid)) if tid != [0u8; 32] => {}
            (true, _) => return Err(TxError::ZeroOutputCommitment("token_id")),
            (false, None) => {}
            (false, Some(_)) => return Err(TxError::InvalidOutputFlags(self.flags)),
        }
        match (has_state, self.state_root) {
            (true, Some(sr)) if sr != [0u8; 32] => {}
            (true, _) => return Err(TxError::ZeroOutputCommitment("state_root")),
            (false, None) => {}
            (false, Some(_)) => return Err(TxError::InvalidOutputFlags(self.flags)),
        }

        if self.branches.is_empty() || self.branches.len() > MAX_OUTPUT_BRANCHES {
            return Err(TxError::InvalidBranches("branch count must be 1..=16"));
        }
        let mut seen = HashSet::with_capacity(self.branches.len());
        for b in &self.branches {
            if !seen.insert(*b) {
                return Err(TxError::InvalidBranches("duplicate branch root"));
            }
        }

        if is_burn {
            if !self.paths.is_empty() {
                return Err(TxError::InvalidPaths("burn output must have empty paths"));
            }
        } else {
            if self.paths.is_empty() || self.paths.len() > MAX_OUTPUT_PATHS {
                return Err(TxError::InvalidPaths("spendable path count must be 1..=16"));
            }
            let mut prev_path: Option<&[u8]> = None;
            for path in &self.paths {
                if path.is_empty() || path.len() > MAX_OUTPUT_BRANCHES {
                    return Err(TxError::InvalidPaths("path must be nonempty"));
                }
                let mut prev_idx: Option<u8> = None;
                for &idx in path {
                    if (idx as usize) >= self.branches.len() {
                        return Err(TxError::InvalidPaths("branch index out of range"));
                    }
                    if let Some(p) = prev_idx {
                        if idx <= p {
                            return Err(TxError::InvalidPaths(
                                "branch indices within path must be strictly increasing",
                            ));
                        }
                    }
                    prev_idx = Some(idx);
                }
                if let Some(pp) = prev_path {
                    if path.as_slice() <= pp {
                        return Err(TxError::InvalidPaths(
                            "paths must be strictly lexicographically ordered",
                        ));
                    }
                }
                prev_path = Some(path.as_slice());
            }
        }
        Ok(())
    }

    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), TxError> {
        self.validate()?;
        out.push(self.flags);
        out.extend_from_slice(&self.value.to_le_bytes());
        if let Some(tid) = self.token_id {
            out.extend_from_slice(&tid);
        }
        if let Some(sr) = self.state_root {
            out.extend_from_slice(&sr);
        }
        encode_compact_size(self.branches.len() as u64, out);
        for b in &self.branches {
            out.extend_from_slice(b);
        }
        encode_compact_size(self.paths.len() as u64, out);
        for path in &self.paths {
            encode_compact_size(path.len() as u64, out);
            for &idx in path {
                encode_compact_size(idx as u64, out);
            }
        }
        Ok(())
    }

    pub fn encode_to_vec(&self) -> Result<Vec<u8>, TxError> {
        let mut out = Vec::new();
        self.encode(&mut out)?;
        Ok(out)
    }

    pub fn decode(cur: &mut Cursor<'_>) -> Result<Self, TxError> {
        let flags = cur.read_u8()?;
        let value = cur.read_u64_le()?;
        if (flags & !0x07) != 0
            || ((flags & OUTPUT_FLAG_IS_BURN) != 0 && (flags & OUTPUT_FLAG_HAS_STATE) != 0)
        {
            return Err(TxError::InvalidOutputFlags(flags));
        }
        let token_id = if (flags & OUTPUT_FLAG_HAS_TOKEN) != 0 {
            let tid = cur.read_h32()?;
            if tid == [0u8; 32] {
                return Err(TxError::ZeroOutputCommitment("token_id"));
            }
            Some(tid)
        } else {
            None
        };
        let state_root = if (flags & OUTPUT_FLAG_HAS_STATE) != 0 {
            let sr = cur.read_h32()?;
            if sr == [0u8; 32] {
                return Err(TxError::ZeroOutputCommitment("state_root"));
            }
            Some(sr)
        } else {
            None
        };
        let branch_count = cur.read_compact_size(MAX_OUTPUT_BRANCHES as u64)? as usize;
        if branch_count == 0 {
            return Err(TxError::InvalidBranches("branch count must be 1..=16"));
        }
        if cur.remaining() < branch_count * 32 {
            return Err(TxError::Truncated {
                needed: branch_count * 32,
                remaining: cur.remaining(),
            });
        }
        let mut branches = Vec::with_capacity(branch_count);
        for _ in 0..branch_count {
            branches.push(cur.read_h32()?);
        }
        let path_count = cur.read_compact_size(MAX_OUTPUT_PATHS as u64)? as usize;
        let mut paths = Vec::with_capacity(path_count);
        for _ in 0..path_count {
            let plen = cur.read_compact_size(MAX_OUTPUT_BRANCHES as u64)? as usize;
            let mut path = Vec::with_capacity(plen);
            for _ in 0..plen {
                let idx = cur.read_compact_size((MAX_OUTPUT_BRANCHES - 1) as u64)? as u8;
                path.push(idx);
            }
            paths.push(path);
        }
        let output = Self {
            flags,
            value,
            token_id,
            state_root,
            branches,
            paths,
        };
        output.validate()?;
        Ok(output)
    }
}

/// Legacy-bridge coin output (`80 || value:u64 || Bytes(scriptPubKey)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCoinOutput {
    pub value: u64,
    pub script_pub_key: Vec<u8>,
}

impl LegacyCoinOutput {
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), TxError> {
        if self.script_pub_key.len() > MAX_LEGACY_SCRIPT_BYTES {
            return Err(TxError::LimitExceeded {
                value: self.script_pub_key.len() as u64,
                max: MAX_LEGACY_SCRIPT_BYTES as u64,
            });
        }
        out.push(LEGACY_COIN_OUTPUT_TAG);
        out.extend_from_slice(&self.value.to_le_bytes());
        encode_length_prefixed(&self.script_pub_key, out);
        Ok(())
    }

    pub fn decode(cur: &mut Cursor<'_>) -> Result<Self, TxError> {
        let tag = cur.read_u8()?;
        if tag != LEGACY_COIN_OUTPUT_TAG {
            return Err(TxError::InvalidOutputFlags(tag));
        }
        let value = cur.read_u64_le()?;
        let script_pub_key = cur.read_bytes(MAX_LEGACY_SCRIPT_BYTES)?;
        Ok(Self {
            value,
            script_pub_key,
        })
    }
}

/// Either a native v7 [`Output`] or a [`LegacyCoinOutput`], as carried inside a `Coin` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoinOutput {
    Native(Output),
    Legacy(LegacyCoinOutput),
}

impl CoinOutput {
    pub fn encode_to_vec(&self) -> Result<Vec<u8>, TxError> {
        let mut out = Vec::new();
        match self {
            CoinOutput::Native(o) => o.encode(&mut out)?,
            CoinOutput::Legacy(l) => l.encode(&mut out)?,
        }
        Ok(out)
    }

    pub fn decode(cur: &mut Cursor<'_>) -> Result<Self, TxError> {
        if cur.remaining() == 0 {
            return Err(TxError::Truncated {
                needed: 1,
                remaining: 0,
            });
        }
        let peek = cur.bytes[cur.pos];
        if peek == LEGACY_COIN_OUTPUT_TAG {
            Ok(CoinOutput::Legacy(LegacyCoinOutput::decode(cur)?))
        } else {
            Ok(CoinOutput::Native(Output::decode(cur)?))
        }
    }
}

/// Lotus sighash signing mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SigMode {
    /// Mode `0x00`: full transaction (`TxID` + `CoinsRoot` + `Selector`).
    Full = 0x00,
    /// Mode `0x01`: own input/coin + all outputs (`OwnInputHash` + `OutputsRoot` + `Selector`).
    OwnInputAllOutputs = 0x01,
    /// Mode `0x02`: own input/coin + paired output at same index (`OwnInputHash` + `OutputLeaf(i)` + `Selector`).
    OwnInputOneOutput = 0x02,
}

impl SigMode {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0x00 => Some(SigMode::Full),
            0x01 => Some(SigMode::OwnInputAllOutputs),
            0x02 => Some(SigMode::OwnInputOneOutput),
            _ => None,
        }
    }
}

/// Lotus v7 transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    pub version: u32,
    pub lock: u64,
    pub inputs: Vec<Input>,
    pub outputs: Vec<Output>,
}

impl Transaction {
    /// 16-byte fixed transaction prefix (`version:u32 || lock:u64 || input_count:u16 || output_count:u16`).
    pub fn header_core(&self) -> [u8; 16] {
        let mut hdr = [0u8; 16];
        hdr[0..4].copy_from_slice(&self.version.to_le_bytes());
        hdr[4..12].copy_from_slice(&self.lock.to_le_bytes());
        hdr[12..14].copy_from_slice(&(self.inputs.len() as u16).to_le_bytes());
        hdr[14..16].copy_from_slice(&(self.outputs.len() as u16).to_le_bytes());
        hdr
    }

    /// Validate outer structural constraints (version, lock, counts).
    pub fn validate_structure(&self) -> Result<(), TxError> {
        if self.version != TX_VERSION_V7 {
            return Err(TxError::UnsupportedVersion(self.version));
        }
        let lock_kind = (self.lock & 0xff) as u8;
        let lock_value = self.lock >> 8;
        if lock_kind > 2 || (lock_kind == 0 && lock_value != 0) {
            return Err(TxError::InvalidLock {
                kind: lock_kind,
                value: lock_value,
            });
        }
        if self.inputs.is_empty() || self.inputs.len() > MAX_INPUTS {
            return Err(TxError::InvalidInputCount(self.inputs.len()));
        }
        if self.outputs.len() > MAX_OUTPUTS {
            return Err(TxError::InvalidOutputCount(self.outputs.len()));
        }
        for output in &self.outputs {
            output.validate()?;
        }
        Ok(())
    }

    /// Encode this transaction into canonical Lotus v7 wire bytes.
    pub fn encode(&self) -> Result<Vec<u8>, TxError> {
        self.validate_structure()?;
        let mut out = Vec::new();
        out.extend_from_slice(&self.header_core());
        for inp in &self.inputs {
            inp.encode_full(&mut out);
        }
        for o in &self.outputs {
            o.encode(&mut out)?;
        }
        Ok(out)
    }

    /// Decode a canonical Lotus v7 transaction from wire bytes (rejecting trailing bytes).
    pub fn decode(bytes: &[u8]) -> Result<Self, TxError> {
        let mut cur = Cursor::new(bytes);
        let version = cur.read_u32_le()?;
        if version != TX_VERSION_V7 {
            return Err(TxError::UnsupportedVersion(version));
        }
        let lock = cur.read_u64_le()?;
        let lock_kind = (lock & 0xff) as u8;
        let lock_value = lock >> 8;
        if lock_kind > 2 || (lock_kind == 0 && lock_value != 0) {
            return Err(TxError::InvalidLock {
                kind: lock_kind,
                value: lock_value,
            });
        }
        let input_count = cur.read_u16_le()? as usize;
        let output_count = cur.read_u16_le()? as usize;
        if input_count == 0 || input_count > MAX_INPUTS {
            return Err(TxError::InvalidInputCount(input_count));
        }
        if output_count > MAX_OUTPUTS {
            return Err(TxError::InvalidOutputCount(output_count));
        }
        let mut inputs = Vec::with_capacity(input_count);
        for _ in 0..input_count {
            inputs.push(Input::decode(&mut cur)?);
        }
        let mut outputs = Vec::with_capacity(output_count);
        for _ in 0..output_count {
            outputs.push(Output::decode(&mut cur)?);
        }
        cur.finish()?;
        Ok(Self {
            version,
            lock,
            inputs,
            outputs,
        })
    }

    /// Indexed Merkle root over `InputCoreLeaf(i) = H_inputcore(InputCore(i))`.
    pub fn inputs_root(&self) -> Hash32 {
        let mut buf = Vec::new();
        let leaves: Vec<Hash32> = self
            .inputs
            .iter()
            .map(|inp| {
                buf.clear();
                inp.encode_core(&mut buf);
                tagged_hash(TAG_INPUTCORE, &buf)
            })
            .collect();
        indexed_tree_root(&leaves)
    }

    /// Indexed Merkle root over `InputFullLeaf(i) = H_inputfull(Input(i))`.
    pub fn full_inputs_root(&self) -> Hash32 {
        let mut buf = Vec::new();
        let leaves: Vec<Hash32> = self
            .inputs
            .iter()
            .map(|inp| {
                buf.clear();
                inp.encode_full(&mut buf);
                tagged_hash(TAG_INPUTFULL, &buf)
            })
            .collect();
        indexed_tree_root(&leaves)
    }

    /// Indexed Merkle root over `OutputLeaf(j) = H_output(Bytes(Output[j]))`.
    pub fn outputs_root(&self) -> Result<Hash32, TxError> {
        let mut buf = Vec::new();
        let mut leaves = Vec::with_capacity(self.outputs.len());
        for o in &self.outputs {
            buf.clear();
            o.encode(&mut buf)?;
            leaves.push(output_leaf(&buf));
        }
        Ok(indexed_tree_root(&leaves))
    }

    /// Core transaction identity (`TxID`, independent of witness arguments):
    /// `H_txid(ChainID || TxHeaderCore || InputsRoot || OutputsRoot)`.
    pub fn txid(&self, chain_id: &Hash32) -> Result<Hash32, TxError> {
        let mut preimage = [0u8; 112];
        preimage[0..32].copy_from_slice(chain_id);
        preimage[32..48].copy_from_slice(&self.header_core());
        preimage[48..80].copy_from_slice(&self.inputs_root());
        preimage[80..112].copy_from_slice(&self.outputs_root()?);
        Ok(tagged_hash(TAG_TXID, &preimage))
    }

    /// Full transaction identity (`TxHash`, committing witness arguments):
    /// `H_txhash(ChainID || TxHeaderCore || FullInputsRoot || OutputsRoot)`.
    pub fn txhash(&self, chain_id: &Hash32) -> Result<Hash32, TxError> {
        let mut preimage = [0u8; 112];
        preimage[0..32].copy_from_slice(chain_id);
        preimage[32..48].copy_from_slice(&self.header_core());
        preimage[48..80].copy_from_slice(&self.full_inputs_root());
        preimage[80..112].copy_from_slice(&self.outputs_root()?);
        Ok(tagged_hash(TAG_TXHASH, &preimage))
    }

    /// Compute the 32-byte `SigMessage` for a spend input under signing mode `0x00`, `0x01`, or `0x02`.
    ///
    /// `leaf_hash` is `branch_leaf(script)` for a native spend or `legacy_bridge_leaf(...)` for a legacy bridge spend.
    /// `resolved_coins` must have length `self.inputs.len()`, with `Some(coin_output)` for each spend input
    /// and `None` for each mint input.
    pub fn signature_message(
        &self,
        chain_id: &Hash32,
        mode: SigMode,
        input_index: usize,
        branch_index: u32,
        leaf_hash: &Hash32,
        resolved_coins: &[Option<CoinOutput>],
    ) -> Result<Hash32, TxError> {
        if input_index >= self.inputs.len() {
            return Err(TxError::InputIndexOutOfRange {
                index: input_index,
                count: self.inputs.len(),
            });
        }
        if !matches!(self.inputs[input_index].auth, InputAuth::Spend { .. }) {
            return Err(TxError::InvalidSigModeForInput { mode });
        }

        // SpendSelector = 0x01 || input_index:u32 || branch_index:u32 || leaf_hash:32 (41 bytes)
        let mut selector = [0u8; 41];
        selector[0] = INPUT_FLAG_SPEND;
        selector[1..5].copy_from_slice(&(input_index as u32).to_le_bytes());
        selector[5..9].copy_from_slice(&branch_index.to_le_bytes());
        selector[9..41].copy_from_slice(leaf_hash);

        match mode {
            SigMode::Full => {
                if resolved_coins.len() != self.inputs.len() {
                    return Err(TxError::CoinCountMismatch {
                        provided: resolved_coins.len(),
                        expected: self.inputs.len(),
                    });
                }
                let mut encoded_coins: Vec<Option<Vec<u8>>> =
                    Vec::with_capacity(resolved_coins.len());
                for (i, c) in resolved_coins.iter().enumerate() {
                    match (&self.inputs[i].auth, c) {
                        (InputAuth::Spend { .. }, Some(co)) => {
                            encoded_coins.push(Some(co.encode_to_vec()?));
                        }
                        (InputAuth::Spend { .. }, None) => {
                            return Err(TxError::MissingResolvedCoin(i));
                        }
                        (InputAuth::Mint { .. }, _) => encoded_coins.push(None),
                        (InputAuth::Coinbase { .. }, _) => {
                            return Err(TxError::InvalidSigModeForInput { mode });
                        }
                    }
                }
                let slices: Vec<Option<&[u8]>> =
                    encoded_coins.iter().map(|o| o.as_deref()).collect();
                let c_root = coins_root(&slices);
                let txid = self.txid(chain_id)?;

                // 32 + 1 + 32 + 32 + 41 = 138 bytes
                let mut preimage = [0u8; 138];
                preimage[0..32].copy_from_slice(chain_id);
                preimage[32] = SigMode::Full as u8;
                preimage[33..65].copy_from_slice(&txid);
                preimage[65..97].copy_from_slice(&c_root);
                preimage[97..138].copy_from_slice(&selector);
                Ok(tagged_hash(TAG_SIGHASH, &preimage))
            }
            SigMode::OwnInputAllOutputs => {
                let coin = resolved_coins
                    .get(input_index)
                    .and_then(|c| c.as_ref())
                    .ok_or(TxError::MissingResolvedCoin(input_index))?;
                let mut input_core = Vec::new();
                self.inputs[input_index].encode_core(&mut input_core);
                let coin_bytes = coin.encode_to_vec()?;
                let own_hash = own_input_hash(&input_core, &coin_bytes);
                let o_root = self.outputs_root()?;

                // 32 + 1 + 4 + 8 + 32 + 32 + 41 = 150 bytes
                let mut preimage = [0u8; 150];
                preimage[0..32].copy_from_slice(chain_id);
                preimage[32] = SigMode::OwnInputAllOutputs as u8;
                preimage[33..37].copy_from_slice(&self.version.to_le_bytes());
                preimage[37..45].copy_from_slice(&self.lock.to_le_bytes());
                preimage[45..77].copy_from_slice(&own_hash);
                preimage[77..109].copy_from_slice(&o_root);
                preimage[109..150].copy_from_slice(&selector);
                Ok(tagged_hash(TAG_SIGHASH, &preimage))
            }
            SigMode::OwnInputOneOutput => {
                if input_index >= self.outputs.len() {
                    return Err(TxError::OutputIndexOutOfRange {
                        index: input_index,
                        count: self.outputs.len(),
                    });
                }
                let coin = resolved_coins
                    .get(input_index)
                    .and_then(|c| c.as_ref())
                    .ok_or(TxError::MissingResolvedCoin(input_index))?;
                let mut input_core = Vec::new();
                self.inputs[input_index].encode_core(&mut input_core);
                let coin_bytes = coin.encode_to_vec()?;
                let own_hash = own_input_hash(&input_core, &coin_bytes);
                let out_bytes = self.outputs[input_index].encode_to_vec()?;
                let out_leaf = output_leaf(&out_bytes);

                // 32 + 1 + 4 + 8 + 32 + 32 + 41 = 150 bytes
                let mut preimage = [0u8; 150];
                preimage[0..32].copy_from_slice(chain_id);
                preimage[32] = SigMode::OwnInputOneOutput as u8;
                preimage[33..37].copy_from_slice(&self.version.to_le_bytes());
                preimage[37..45].copy_from_slice(&self.lock.to_le_bytes());
                preimage[45..77].copy_from_slice(&own_hash);
                preimage[77..109].copy_from_slice(&out_leaf);
                preimage[109..150].copy_from_slice(&selector);
                Ok(tagged_hash(TAG_SIGHASH, &preimage))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::{branch_leaf, coin_leaf, keyhash, keyhash_program, legacy_bridge_leaf};
    use crate::schnorr::SecretKey;

    #[test]
    fn p01_worked_example_exact_digests() {
        // docs/lotus-v2/decisions/encoding-and-signatures.md lines 210-221
        let tx_hex = concat!(
            "07000000",
            "0000000000000000",
            "0100",
            "0100",
            "0000000000000000000000000000000000000000000000000000000000000001",
            "00000000",
            "ffffffff",
            "01",
            "00",
            "01",
            "00",
            "00",
            "02",
            "40",
            "0000000000000000000000000000000000000000000000000000000000000000",
            "0000000000000000000000000000000000000000000000000000000000000000",
            "21",
            "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
            "00",
            "4054890000000000",
            "01",
            "a88cef369f758aec3e594eaa4e8d08c9f12ef3f11bea972ec53a416a148f0605",
            "01",
            "01",
            "00"
        );
        let tx_bytes = hex::decode(tx_hex).unwrap();
        let tx = Transaction::decode(&tx_bytes).unwrap();
        assert_eq!(tx.encode().unwrap(), tx_bytes);

        let chain_id = [0u8; 32];
        let txid = tx.txid(&chain_id).unwrap();
        assert_eq!(
            hex::encode(txid),
            "3aa542c01ec4dc328791cf2dd5155108ccbac14650ef0b2b5f88acda62aeb657"
        );

        let spk = hex::decode("76a914751e76e8199196d454941c45d1b3a323f1433bd688ac").unwrap();
        let legacy_coin = CoinOutput::Legacy(LegacyCoinOutput {
            value: 10_000_000,
            script_pub_key: spk.clone(),
        });
        let legacy_coin_bytes = legacy_coin.encode_to_vec().unwrap();
        assert_eq!(
            hex::encode(&legacy_coin_bytes),
            "8080969800000000001976a914751e76e8199196d454941c45d1b3a323f1433bd688ac"
        );

        let bridge_leaf = legacy_bridge_leaf(&spk, &[]);
        assert_eq!(
            hex::encode(bridge_leaf),
            "943ec67e1dd394da454208d43d3957b77b23ea6a70ff6e61707347efbb12b45e"
        );

        assert_eq!(
            hex::encode(coin_leaf(Some(&legacy_coin_bytes))),
            "a881470d5e29d864e07d2094e0fe8a7195d68be36f32e470ff0e2fe2ec7e5d99"
        );

        let mut input_core = Vec::new();
        tx.inputs[0].encode_core(&mut input_core);
        assert_eq!(
            hex::encode(own_input_hash(&input_core, &legacy_coin_bytes)),
            "8b3978b64ccd6e14070ffed671e151eaa363ebc46ca6e48a2e5abc119a160e09"
        );

        let resolved = vec![Some(legacy_coin)];
        let m0 = tx
            .signature_message(&chain_id, SigMode::Full, 0, 0, &bridge_leaf, &resolved)
            .unwrap();
        assert_eq!(
            hex::encode(m0),
            "584dbc9bbbba009203e8233f89f17518c9ea121844249f3ad2cdfab291e5b78c"
        );
        let m1 = tx
            .signature_message(
                &chain_id,
                SigMode::OwnInputAllOutputs,
                0,
                0,
                &bridge_leaf,
                &resolved,
            )
            .unwrap();
        assert_eq!(
            hex::encode(m1),
            "abffe6f725ee8914b5c97c53ceead472073600598d70055c91b16150347e955a"
        );
        let m2 = tx
            .signature_message(
                &chain_id,
                SigMode::OwnInputOneOutput,
                0,
                0,
                &bridge_leaf,
                &resolved,
            )
            .unwrap();
        assert_eq!(
            hex::encode(m2),
            "c61e5af8cd8ab6a6fcae5c39105990312cd2f45580bbbcbccc0d17a082d6791b"
        );
    }

    #[test]
    fn native_spend_txid_txhash_and_bip340_sign_verify_roundtrip() {
        let mut sk_bytes = [0u8; 32];
        sk_bytes[31] = 1;
        let sk = SecretKey::from_bytes(sk_bytes).unwrap();
        let pk = sk.xonly_public_key();
        let prog = keyhash_program(&keyhash(pk.as_bytes()));
        let leaf = branch_leaf(&prog);

        let spent_coin = CoinOutput::Native(Output::native_payment(100_000, leaf));
        let mut tx = Transaction {
            version: TX_VERSION_V7,
            lock: 0,
            inputs: vec![Input {
                prev_out: OutPoint {
                    txid: [0x22; 32],
                    index: 0,
                },
                sequence: 0xffff_ffff,
                auth: InputAuth::Spend {
                    path_index: 0,
                    witnesses: vec![BranchWitness {
                        script: prog.to_vec(),
                        siblings: vec![],
                        args: vec![],
                    }],
                },
            }],
            outputs: vec![Output::native_payment(99_000, leaf)],
        };

        let chain_id = [0x42u8; 32];
        let txid_before = tx.txid(&chain_id).unwrap();
        let txhash_before = tx.txhash(&chain_id).unwrap();

        let msg = tx
            .signature_message(
                &chain_id,
                SigMode::Full,
                0,
                0,
                &leaf,
                &[Some(spent_coin)],
            )
            .unwrap();
        let sig = sk.sign(&msg).unwrap();
        pk.verify(&msg, &sig).unwrap();

        // Populate witness arguments: [signature, xonly_pubkey]
        if let InputAuth::Spend { witnesses, .. } = &mut tx.inputs[0].auth {
            witnesses[0].args = vec![sig.to_vec(), pk.as_bytes().to_vec()];
        }

        // TxID MUST remain unchanged while TxHash MUST change
        let txid_after = tx.txid(&chain_id).unwrap();
        let txhash_after = tx.txhash(&chain_id).unwrap();
        assert_eq!(txid_before, txid_after);
        assert_ne!(txhash_before, txhash_after);

        // Full wire round-trip
        let wire = tx.encode().unwrap();
        let decoded = Transaction::decode(&wire).unwrap();
        assert_eq!(decoded, tx);
    }
}
