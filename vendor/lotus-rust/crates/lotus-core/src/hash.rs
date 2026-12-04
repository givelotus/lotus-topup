//! BLAKE3 domain-tagged hashing, branch MAST commitments, and indexed Merkle trees.
//!
//! Specification: `docs/lotus-v2/decisions/commitments-and-state.md` (P02) and
//! `docs/lotus-v2/addresses.md`.

use std::cmp::Ordering;

/// 32-byte digest / commitment.
pub type Hash32 = [u8; 32];

/// Zero 32-byte value used for odd-layer padding in [`indexed_tree_root`].
pub const ZERO32: Hash32 = [0u8; 32];

/// Exact P02 domain-separation tags (wire-frozen ASCII strings).
pub const TAG_BRANCH: &str = "Lotus/v2/branch";
pub const TAG_TXID: &str = "Lotus/v2/txid";
pub const TAG_TXHASH: &str = "Lotus/v2/txhash";
pub const TAG_SIGHASH: &str = "Lotus/v2/sighash";
pub const TAG_INPUTCORE: &str = "Lotus/v2/inputcore";
pub const TAG_INPUTFULL: &str = "Lotus/v2/inputfull";
pub const TAG_COINENTRY: &str = "Lotus/v2/coinentry";
pub const TAG_OWNINPUT: &str = "Lotus/v2/owninput";
pub const TAG_OUTPUT: &str = "Lotus/v2/output";
pub const TAG_TXROOT: &str = "Lotus/v2/txroot";
pub const TAG_UTXO: &str = "Lotus/v2/utxo";
pub const TAG_STATE: &str = "Lotus/v2/state";
pub const TAG_CONTRACTSTATE: &str = "Lotus/v2/contractstate";
pub const TAG_MERKLEIDX: &str = "Lotus/v2/merkleidx";

/// Unkeyed 32-byte BLAKE3 hash.
#[inline]
pub fn blake3_hash(data: &[u8]) -> Hash32 {
    *blake3::hash(data).as_bytes()
}

/// Domain-tagged BLAKE3 hash: `H_tag(data) = BLAKE3(ASCII(tag) || 0x00 || data)`.
pub fn tagged_hash(tag: &str, data: &[u8]) -> Hash32 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(tag.as_bytes());
    hasher.update(&[0x00]);
    hasher.update(data);
    *hasher.finalize().as_bytes()
}

/// Encode an unsigned integer using Bitcoin/Lotus shortest-form CompactSize.
pub fn encode_compact_size(n: u64, out: &mut Vec<u8>) {
    if n < 253 {
        out.push(n as u8);
    } else if n <= u16::MAX as u64 {
        out.push(253);
        out.extend_from_slice(&(n as u16).to_le_bytes());
    } else if n <= u32::MAX as u64 {
        out.push(254);
        out.extend_from_slice(&(n as u32).to_le_bytes());
    } else {
        out.push(255);
        out.extend_from_slice(&n.to_le_bytes());
    }
}

/// Encode `Bytes(x) = CS(len(x)) || x`.
pub fn encode_length_prefixed(data: &[u8], out: &mut Vec<u8>) {
    encode_compact_size(data.len() as u64, out);
    out.extend_from_slice(data);
}

/// Type-1 address keyhash: unkeyed BLAKE3 of the 32-byte x-only public key.
#[inline]
pub fn keyhash(xonly_pubkey: &[u8; 32]) -> Hash32 {
    blake3_hash(xonly_pubkey)
}

/// Standard 37-byte type-1 keyhash spending program:
/// `7a ba 20 <keyhash:32> 92 bb` (`DUP BLAKE3 PUSH32(keyhash) EQUALVERIFY CHECKSIG`).
pub fn keyhash_program(kh: &[u8; 32]) -> [u8; 37] {
    let mut prog = [0u8; 37];
    prog[0] = 0x7a;
    prog[1] = 0xba;
    prog[2] = 0x20;
    prog[3..35].copy_from_slice(kh);
    prog[35] = 0x92;
    prog[36] = 0xbb;
    prog
}

/// Standard 34-byte direct x-only public-key spending program:
/// `20 <xonly_pubkey:32> bb` (`PUSH32(pubkey) CHECKSIG`).
pub fn public_key_program(xonly_pubkey: &[u8; 32]) -> [u8; 34] {
    let mut prog = [0u8; 34];
    prog[0] = 0x20;
    prog[1..33].copy_from_slice(xonly_pubkey);
    prog[33] = 0xbb;
    prog
}

/// Compare two 32-byte hashes as unsigned 256-bit little-endian integers.
pub fn cmp_le_u256(a: &Hash32, b: &Hash32) -> Ordering {
    for i in (0..32).rev() {
        match a[i].cmp(&b[i]) {
            Ordering::Equal => continue,
            non_eq => return non_eq,
        }
    }
    Ordering::Equal
}

/// MAST branch leaf hash: `Leaf(script) = H_branch(0x00 || Bytes(script))`.
pub fn branch_leaf(script: &[u8]) -> Hash32 {
    let mut buf = Vec::with_capacity(1 + 9 + script.len());
    buf.push(0x00);
    encode_length_prefixed(script, &mut buf);
    tagged_hash(TAG_BRANCH, &buf)
}

/// MAST branch interior node: `BranchNode(a, b) = H_branch(0x01 || min_le(a, b) || max_le(a, b))`.
pub fn branch_node(a: &Hash32, b: &Hash32) -> Hash32 {
    let (low, high) = if cmp_le_u256(a, b) != Ordering::Greater {
        (a, b)
    } else {
        (b, a)
    };
    let mut buf = [0u8; 65];
    buf[0] = 0x01;
    buf[1..33].copy_from_slice(low);
    buf[33..65].copy_from_slice(high);
    tagged_hash(TAG_BRANCH, &buf)
}

/// Fold a MAST membership proof bottom-up. With no siblings, returns `leaf`.
pub fn branch_proof_root(leaf: &Hash32, siblings: &[Hash32]) -> Hash32 {
    let mut root = *leaf;
    for sib in siblings {
        root = branch_node(&root, sib);
    }
    root
}

/// Legacy bridge selector leaf:
/// `LegacyBridgeLeaf(coin_script, witness_script) = H_branch(0x03 || Bytes(coin_script) || Bytes(witness_script))`.
pub fn legacy_bridge_leaf(coin_script: &[u8], witness_script: &[u8]) -> Hash32 {
    let mut buf = Vec::with_capacity(1 + 18 + coin_script.len() + witness_script.len());
    buf.push(0x03);
    encode_length_prefixed(coin_script, &mut buf);
    encode_length_prefixed(witness_script, &mut buf);
    tagged_hash(TAG_BRANCH, &buf)
}

/// Output leaf hash: `OutputLeaf(j) = H_output(Bytes(Output[j]))`.
pub fn output_leaf(encoded_output: &[u8]) -> Hash32 {
    let mut buf = Vec::with_capacity(9 + encoded_output.len());
    encode_length_prefixed(encoded_output, &mut buf);
    tagged_hash(TAG_OUTPUT, &buf)
}

/// Resolved coin leaf hash:
/// - Spend input (`Some(coin_output_bytes)`): `H_coinentry(Bytes(coin_output_bytes))`
/// - Mint input (`None`): `H_coinentry(0x00)`
pub fn coin_leaf(encoded_coin_output: Option<&[u8]>) -> Hash32 {
    match encoded_coin_output {
        Some(bytes) => {
            let mut buf = Vec::with_capacity(9 + bytes.len());
            encode_length_prefixed(bytes, &mut buf);
            tagged_hash(TAG_COINENTRY, &buf)
        }
        None => tagged_hash(TAG_COINENTRY, &[0x00]),
    }
}

/// Indexed binary Merkle root over resolved coin outputs (`CoinsRoot`).
pub fn coins_root(coin_outputs: &[Option<&[u8]>]) -> Hash32 {
    let leaves: Vec<Hash32> = coin_outputs.iter().map(|c| coin_leaf(*c)).collect();
    indexed_tree_root(&leaves)
}

/// Per-input commitment for partial signing modes (`0x01`, `0x02`):
/// `OwnInputHash(i) = H_owninput(InputCore(i) || Bytes(CoinOutput(resolved_coin_i)))`.
pub fn own_input_hash(input_core_bytes: &[u8], resolved_coin_output: &[u8]) -> Hash32 {
    let mut buf = Vec::with_capacity(input_core_bytes.len() + 9 + resolved_coin_output.len());
    buf.extend_from_slice(input_core_bytes);
    encode_length_prefixed(resolved_coin_output, &mut buf);
    tagged_hash(TAG_OWNINPUT, &buf)
}

/// P02 `IndexedTreeRoot`:
/// - Empty (`n == 0`): `H_merkleidx(0x02)`
/// - Single (`n == 1`): `leaves[0]`
/// - Multi (`n > 1`): bottom-up layers `s = 0, 1, ...` of `H_merkleidx(0x01 || u16_le(s) || l || r)`,
///   padding any odd layer on the right with `ZERO32`.
pub fn indexed_tree_root(leaves: &[Hash32]) -> Hash32 {
    if leaves.is_empty() {
        return tagged_hash(TAG_MERKLEIDX, &[0x02]);
    }
    if leaves.len() == 1 {
        return leaves[0];
    }

    let mut layer = leaves.to_vec();
    let mut depth: u16 = 0;
    while layer.len() > 1 {
        if layer.len() % 2 == 1 {
            layer.push(ZERO32);
        }
        let mut next = Vec::with_capacity(layer.len() / 2);
        let mut buf = [0u8; 67];
        buf[0] = 0x01;
        buf[1..3].copy_from_slice(&depth.to_le_bytes());
        for pair in layer.chunks_exact(2) {
            buf[3..35].copy_from_slice(&pair[0]);
            buf[35..67].copy_from_slice(&pair[1]);
            next.push(tagged_hash(TAG_MERKLEIDX, &buf));
        }
        layer = next;
        depth = depth.checked_add(1).expect("indexed tree depth overflow");
    }
    layer[0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyhash_and_branch_leaf_scalar_1_vector() {
        // docs/lotus-v2/addresses.md lines 77-79
        let xonly: [u8; 32] =
            hex::decode("79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798")
                .unwrap()
                .try_into()
                .unwrap();
        let kh = keyhash(&xonly);
        assert_eq!(
            hex::encode(kh),
            "f9f2a0b353f482f415281da3a00929d08a7d9a6498054f5ef6623b5580e607f7"
        );
        let prog = keyhash_program(&kh);
        assert_eq!(prog.len(), 37);
        assert_eq!(&prog[..3], &[0x7a, 0xba, 0x20]);
        assert_eq!(&prog[35..], &[0x92, 0xbb]);
        let leaf = branch_leaf(&prog);
        assert_eq!(
            hex::encode(leaf),
            "84f3ac422780d391bc9210fa6e19dc8d0fd2bb1acd390e065c6a0acda9f667bb"
        );
    }

    #[test]
    fn branch_node_is_commutative_and_le_sorted() {
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        a[0] = 0xff;
        a[31] = 0x01;
        b[0] = 0x00;
        b[31] = 0x02;
        assert_eq!(cmp_le_u256(&a, &b), Ordering::Less);
        assert_eq!(branch_node(&a, &b), branch_node(&b, &a));
    }

    #[test]
    fn indexed_tree_root_edge_cases() {
        let empty = indexed_tree_root(&[]);
        assert_eq!(empty, tagged_hash(TAG_MERKLEIDX, &[0x02]));

        let leaf0 = [0x11u8; 32];
        assert_eq!(indexed_tree_root(&[leaf0]), leaf0);

        let leaf1 = [0x22u8; 32];
        let leaf2 = [0x33u8; 32];
        let r3 = indexed_tree_root(&[leaf0, leaf1, leaf2]);

        // Manual layer 0: (leaf0, leaf1), (leaf2, ZERO32); layer 1: (h0, h1)
        let mut buf = [0u8; 67];
        buf[0] = 0x01;
        buf[1..3].copy_from_slice(&0u16.to_le_bytes());
        buf[3..35].copy_from_slice(&leaf0);
        buf[35..67].copy_from_slice(&leaf1);
        let h0 = tagged_hash(TAG_MERKLEIDX, &buf);
        buf[3..35].copy_from_slice(&leaf2);
        buf[35..67].copy_from_slice(&ZERO32);
        let h1 = tagged_hash(TAG_MERKLEIDX, &buf);
        buf[1..3].copy_from_slice(&1u16.to_le_bytes());
        buf[3..35].copy_from_slice(&h0);
        buf[35..67].copy_from_slice(&h1);
        let expected = tagged_hash(TAG_MERKLEIDX, &buf);
        assert_eq!(r3, expected);
    }
}
