pub mod mock;
pub mod native;

use crate::model::PaymentOutput;
use async_trait::async_trait;
use lotus_core::address::Network;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
#[error("The isolated Lotus payment service is unavailable.")]
pub struct ChainError;

pub struct NetworkProfile {
    pub address_network: Network,
    pub id: &'static str,
    pub label: &'static str,
    pub caip2: &'static str,
    rpc_genesis: &'static str,
    index_genesis: &'static str,
    index_profile: &'static str,
    chain_id: &'static str,
    checkpoint: Option<&'static str>,
}

pub static REGTEST: NetworkProfile = NetworkProfile {
    address_network: Network::Regtest,
    id: "lotus-v2-regtest-0464de78",
    label: "Current Lotus regtest",
    caip2: "bip122:1974af31d01f0a6fdc73ce1d3cd26074",
    rpc_genesis: "1974af31d01f0a6fdc73ce1d3cd26074a3581bf5fdb137bcff96739339917afe",
    index_genesis: "fe7a9139937396ffbc37b1fdf51b58a37460d23c1dce73dc6f0a1fd031af7419",
    index_profile: "79cfff930f7bf113d3f301ea962e090aa4da1c2ed04c54ecb91096a33fae3d96",
    chain_id: "0000000000000000000000000000000000000000000000000000000000000000",
    checkpoint: None,
};

// Canonical Lotus v1 registry entry for testnet.lotus.net.
pub static TESTNET: NetworkProfile = NetworkProfile {
    address_network: Network::Testnet,
    id: "lotus-v2-public-testnet-2",
    label: "Current Lotus public testnet",
    caip2: "bip122:73385671f9a3af0b0f7d2d31b8756ab5",
    rpc_genesis: "73385671f9a3af0b0f7d2d31b8756ab5359f533f6ce1204840577b8400000000",
    index_genesis: "73385671f9a3af0b0f7d2d31b8756ab5359f533f6ce1204840577b8400000000",
    index_profile: "7cd89c95aec29cd3bbcf9beda31c959a5442e1f7a52c5457fd608a8ec0e592f4",
    chain_id: "5f5e904cc5dfab62a8b62ee22551bca02e47a6d92d0de1f73c150e906bc3851b",
    checkpoint: Some("a84e97d8699152d7f6e785b81a3b52df5fe7178cdc50ce62002e782bca060000"),
};

#[derive(Debug, Clone)]
pub struct RefundInput {
    pub txid: String,
    pub vout: i32,
    pub atoms: i64,
}

#[derive(Clone, Copy)]
pub struct RefundLease {
    pub job: Uuid,
    pub token: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreparedRefund {
    pub txid: String,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
pub enum BroadcastStatus {
    Pending,
    Confirmed,
}

pub struct PaymentSnapshot {
    pub outputs: Vec<PaymentOutput>,
    pub mempool_complete: bool,
}

#[async_trait]
pub trait Chain: Send + Sync {
    fn profile(&self) -> &'static NetworkProfile {
        &REGTEST
    }
    /// An order's unique, exclusively-controlled current-Lotus payment address.
    fn address(&self, order: Uuid) -> Result<String, ChainError>;
    /// Confirmed results are complete. Mempool absence is meaningful only when marked complete.
    async fn outputs(&self, address: &str) -> Result<PaymentSnapshot, ChainError>;
    /// Assemble a refund whose signed bytes can safely be stored and broadcast repeatedly.
    async fn prepare_refund(
        &self,
        lease: RefundLease,
        order: Uuid,
        from: &str,
        to: &str,
        atoms: i64,
        inputs: &[RefundInput],
    ) -> Result<PreparedRefund, ChainError>;
    /// Reconcile an existing transaction, or submit these exact bytes, never construct a replacement.
    async fn broadcast_refund(
        &self,
        refund: &PreparedRefund,
    ) -> Result<BroadcastStatus, ChainError>;
}
