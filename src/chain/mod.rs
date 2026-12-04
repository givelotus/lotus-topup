pub mod mock;
pub mod native;

use crate::model::PaymentOutput;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
#[error("The isolated Lotus payment service is unavailable.")]
pub struct ChainError;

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

#[async_trait]
pub trait Chain: Send + Sync {
    /// An order's unique, exclusively-controlled current-Lotus payment address.
    fn address(&self, order: Uuid) -> Result<String, ChainError>;
    /// A complete, coherent snapshot. Absence after a successful observation removes an outpoint.
    async fn outputs(&self, address: &str) -> Result<Vec<PaymentOutput>, ChainError>;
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
