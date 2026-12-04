use super::{
    BroadcastStatus, Chain, ChainError, PaymentSnapshot, PreparedRefund, RefundInput, RefundLease,
};
use crate::{
    crypto::{Keys, hash},
    model::PaymentOutput,
};
use async_trait::async_trait;
use lotus_core::{
    address::{Address, Network},
    schnorr::SecretKey,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

pub struct MockChain {
    pool: PgPool,
    keys: Keys,
}

#[derive(Serialize, Deserialize)]
struct MockTransfer {
    job: Uuid,
    address: String,
    atoms: i64,
}

impl MockChain {
    pub fn new(pool: PgPool, keys: Keys) -> Self {
        Self { pool, keys }
    }
}

#[async_trait]
impl Chain for MockChain {
    fn address(&self, order: Uuid) -> Result<String, ChainError> {
        let key = SecretKey::from_bytes(self.keys.address_key(order.as_bytes()))
            .map_err(|_| ChainError)?;
        Ok(
            Address::from_xonly_pubkey(Network::Regtest, key.xonly_public_key().as_bytes())
                .encode(),
        )
    }

    async fn outputs(&self, address: &str) -> Result<PaymentSnapshot, ChainError> {
        let rows = sqlx::query_as::<_, (String, i32, i64, i32, bool)>(
            "SELECT txid, vout, atoms, confirmations, canonical FROM mock_chain WHERE address=$1 ORDER BY txid, vout",
        ).bind(address).fetch_all(&self.pool).await.map_err(|_| ChainError)?;
        let outputs = rows
            .into_iter()
            .map(
                |(txid, vout, atoms, confirmations, canonical)| PaymentOutput {
                    txid,
                    vout,
                    atoms,
                    confirmations,
                    canonical,
                },
            )
            .collect();
        Ok(PaymentSnapshot {
            outputs,
            mempool_complete: true,
        })
    }

    async fn prepare_refund(
        &self,
        lease: RefundLease,
        _order: Uuid,
        _from: &str,
        to: &str,
        atoms: i64,
        inputs: &[RefundInput],
    ) -> Result<PreparedRefund, ChainError> {
        if atoms <= 0
            || inputs
                .iter()
                .map(|input| i128::from(input.atoms))
                .sum::<i128>()
                < i128::from(atoms)
        {
            return Err(ChainError);
        }
        let data = MockTransfer {
            job: lease.job,
            address: to.to_owned(),
            atoms,
        };
        let payload = serde_json::to_vec(&data).map_err(|_| ChainError)?;
        Ok(PreparedRefund {
            txid: hex::encode(hash(&payload)),
            payload,
        })
    }

    async fn broadcast_refund(
        &self,
        refund: &PreparedRefund,
    ) -> Result<BroadcastStatus, ChainError> {
        if hex::encode(hash(&refund.payload)) != refund.txid {
            return Err(ChainError);
        }
        let transfer: MockTransfer =
            serde_json::from_slice(&refund.payload).map_err(|_| ChainError)?;
        sqlx::query("INSERT INTO mock_broadcasts (txid,address,atoms) VALUES ($1,$2,$3) ON CONFLICT (txid) DO NOTHING")
            .bind(&refund.txid).bind(transfer.address).bind(transfer.atoms)
            .execute(&self.pool).await.map_err(|_| ChainError)?;
        Ok(BroadcastStatus::Confirmed)
    }
}
