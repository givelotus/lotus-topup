use crate::{
    chain::{BroadcastStatus, Chain, ChainError, PreparedRefund, RefundInput, RefundLease},
    crypto::{CryptoError, Keys, hash},
    model::{Offer, Receipt, Target, xpi},
    oracle::{OracleError, Price, PriceOracle, quote_atoms},
    providers::{Outcome, ProviderError, Providers},
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgPool, Postgres, Transaction, types::Json};
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("The order service is temporarily unavailable.")]
    Database(#[from] sqlx::Error),
    #[error("The order service is temporarily unavailable.")]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Chain(#[from] ChainError),
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error(transparent)]
    Oracle(#[from] OracleError),
    #[error("This offer is no longer available. Check the options again.")]
    OfferUnavailable,
    #[error("This checkout was already used for another order.")]
    Conflict,
    #[error("The receipt link could not be found.")]
    MissingReceipt,
}

#[derive(Clone)]
pub struct Store {
    pub pool: PgPool,
    pub keys: Keys,
    pub oracle: Arc<dyn PriceOracle>,
    pub providers: Arc<Providers>,
    pub chain: Arc<dyn Chain>,
    pub confirmations: i32,
}

#[derive(FromRow)]
struct Order {
    id: Uuid,
    idempotency_hash: Vec<u8>,
    receipt_hash: Vec<u8>,
    return_hash: Vec<u8>,
    destination: Vec<u8>,
    offer: Json<Offer>,
    target_mask: String,
    price_atoms: i64,
    payment_address: String,
    refund_address: String,
    expires_at: DateTime<Utc>,
    settle_by: DateTime<Utc>,
    disposition: String,
    state: String,
    confirmed_atoms: i64,
    seen_atoms: i64,
    refunded_atoms: i64,
    encrypted_delivery: Option<Vec<u8>>,
    incident: bool,
}

#[derive(FromRow)]
struct Coin {
    txid: String,
    vout: i32,
    atoms: i64,
    canonical: bool,
    confirmations: i32,
    timely: bool,
    principal_atoms: i64,
    refund_atoms: i64,
    reserved: bool,
}

#[derive(FromRow)]
struct Fulfillment {
    state: String,
    provider_reference: Option<String>,
    artifact_issued: bool,
    can_replay_original: bool,
}

#[derive(FromRow)]
struct Refund {
    id: Uuid,
    order_id: Uuid,
    atoms: i64,
    payload: Option<Vec<u8>>,
    broadcast_id: Option<String>,
}

#[derive(Serialize)]
pub struct Checkout {
    pub receipt_path: String,
    pub return_path: String,
    pub receipt: Receipt,
}

fn delivery_aad(order: &Order) -> String {
    format!(
        "delivery:{}:{}:{}",
        order.id, order.offer.category, order.offer.provider
    )
}

impl Store {
    pub async fn offers(&self, target: &Target) -> Result<Vec<Offer>, StoreError> {
        let offers = self.providers.get(target.category).offers(target).await?;
        Ok(offers
            .into_iter()
            .filter(|offer| offer.permits(target))
            .collect())
    }

    pub async fn create(
        &self,
        idempotency: &str,
        target: Target,
        offer_id: &str,
        refund: &str,
        markup: i32,
    ) -> Result<Checkout, StoreError> {
        let creation_key = hash(idempotency);
        let receipt_token = self.keys.token(b"receipt", &creation_key);
        let return_token = self.keys.token(b"status", &creation_key);
        let receipt_hash = hash(&receipt_token);
        let return_hash = hash(&return_token);

        if let Some(order) = lookup_order(&self.pool, &creation_key).await? {
            self.validate_replay(&order, &target, offer_id, refund)?;
            return self.checkout(order, receipt_token, return_token).await;
        }
        let offer = self
            .offers(&target)
            .await?
            .into_iter()
            .find(|offer| offer.id == offer_id)
            .ok_or(StoreError::OfferUnavailable)?;
        let price = self.oracle.price().await?;
        let amount = quote_atoms(&offer.usd, &price.usd_per_xpi, markup)?;
        if amount < 546_000 {
            return Err(OracleError::InvalidQuote.into());
        }
        let order_id = Uuid::new_v4();
        let address = self.chain.address(order_id)?;
        let encrypted_target = self
            .keys
            .encrypt(format!("destination:{order_id}").as_bytes(), &target)?;
        sqlx::query(
            "WITH boundary AS (SELECT clock_timestamp() AS now)
             INSERT INTO orders (id,idempotency_hash,receipt_hash,return_hash,category,
              destination,offer,target_mask,price_snapshot,markup_bps,price_atoms,payment_address,
              refund_address,chain_profile,created_at,expires_at,settle_by)
             SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,now,
              now + interval '5 minutes',now + interval '35 minutes' FROM boundary
             ON CONFLICT DO NOTHING",
        )
        .bind(order_id)
        .bind(creation_key.as_slice())
        .bind(receipt_hash.as_slice())
        .bind(return_hash.as_slice())
        .bind(target.category.to_string())
        .bind(encrypted_target)
        .bind(Json(&offer))
        .bind(target.masked())
        .bind(Json::<&Price>(&price))
        .bind(markup)
        .bind(amount)
        .bind(address)
        .bind(refund)
        .bind(self.chain.profile().id)
        .execute(&self.pool)
        .await?;
        let order = lookup_order(&self.pool, &creation_key)
            .await?
            .ok_or(StoreError::Conflict)?;
        self.validate_replay(&order, &target, offer_id, refund)?;
        self.checkout(order, receipt_token, return_token).await
    }

    fn validate_replay(
        &self,
        order: &Order,
        target: &Target,
        offer_id: &str,
        refund: &str,
    ) -> Result<(), StoreError> {
        let committed: Target = self.keys.decrypt(
            format!("destination:{}", order.id).as_bytes(),
            &order.destination,
        )?;
        if &committed != target || order.offer.id != offer_id || order.refund_address != refund {
            return Err(StoreError::Conflict);
        }
        Ok(())
    }

    async fn checkout(
        &self,
        order: Order,
        receipt_token: String,
        return_token: String,
    ) -> Result<Checkout, StoreError> {
        if order.receipt_hash != hash(&receipt_token) || order.return_hash != hash(&return_token) {
            return Err(StoreError::Conflict);
        }
        Ok(Checkout {
            receipt_path: format!("/r/{receipt_token}"),
            return_path: format!("/r/{return_token}"),
            receipt: self.read_receipt(order, true).await?,
        })
    }

    pub async fn receipt(&self, token: &str) -> Result<Receipt, StoreError> {
        let hashed = hash(token);
        let order = sqlx::query_as::<_, Order>(
            "SELECT * FROM orders WHERE receipt_hash=$1 OR return_hash=$1",
        )
        .bind(hashed.as_slice())
        .fetch_optional(&self.pool)
        .await?
        .ok_or(StoreError::MissingReceipt)?;
        let private = order.receipt_hash == hashed;
        self.read_receipt(order, private).await
    }

    async fn read_receipt(&self, order: Order, private: bool) -> Result<Receipt, StoreError> {
        let (now, pending_refund) = sqlx::query_as::<_, (DateTime<Utc>, i64)>(
            "SELECT clock_timestamp(),LEAST(9223372036854775807,COALESCE(SUM(atoms),0))::bigint
             FROM refund_jobs WHERE order_id=$1 AND state<>'refunded'",
        )
        .bind(order.id)
        .fetch_one(&self.pool)
        .await?;
        let can_pay = private
            && order.disposition == "open"
            && now < order.expires_at
            && order.seen_atoms < order.price_atoms;
        let delivery = if private && order.state == "delivered" {
            order
                .encrypted_delivery
                .as_ref()
                .map(|data| self.keys.decrypt(delivery_aad(&order).as_bytes(), data))
                .transpose()?
        } else {
            None
        };
        Ok(Receipt {
            status: if order.incident {
                "reconciling".into()
            } else {
                order.state
            },
            category: order.offer.category,
            product: order.offer.label.clone(),
            supplier: order.offer.supplier.clone(),
            target: order.target_mask,
            expected: xpi(order.price_atoms),
            seen: xpi(order.seen_atoms),
            confirmed: xpi(order.confirmed_atoms),
            remaining: xpi((order.price_atoms - order.seen_atoms).max(0)),
            refunded: xpi(order.refunded_atoms),
            pending_refund: xpi(pending_refund),
            expires_at: order.expires_at,
            expires_in_seconds: (order.expires_at - now).num_seconds().max(0),
            payment_address: can_pay.then_some(order.payment_address),
            refund_address: private.then_some(order.refund_address),
            delivery,
            return_path: private
                .then(|| format!("/r/{}", self.keys.token(b"status", &order.idempotency_hash))),
        })
    }

    pub async fn tick(&self) -> Result<(), StoreError> {
        let orders = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM orders WHERE next_scan_at <= clock_timestamp() ORDER BY next_scan_at LIMIT 24",
        ).fetch_all(&self.pool).await?;
        let mut error = None;
        for order in orders {
            if let Err(problem) = self.observe(order, false).await {
                sqlx::query("UPDATE orders SET next_scan_at=clock_timestamp()+interval '10 seconds' WHERE id=$1")
                    .bind(order).execute(&self.pool).await?;
                error = Some(problem);
            }
        }
        for _ in 0..8 {
            match self.fulfill_one().await {
                Ok(true) => (),
                Ok(false) => break,
                Err(problem) => {
                    error = Some(problem);
                    break;
                }
            }
        }
        for _ in 0..8 {
            match self.refund_one().await {
                Ok(true) => (),
                Ok(false) => break,
                Err(problem) => {
                    error = Some(problem);
                    break;
                }
            }
        }
        error.map_or(Ok(()), Err)
    }

    async fn observe(&self, id: Uuid, force: bool) -> Result<(), StoreError> {
        let mut tx = self.pool.begin().await?;
        let Some(mut order) = sqlx::query_as::<_, Order>(
            "SELECT * FROM orders WHERE id=$1 AND ($2 OR next_scan_at <= clock_timestamp()) FOR UPDATE SKIP LOCKED",
        ).bind(id).bind(force).fetch_optional(&mut *tx).await? else {
            return Ok(());
        };
        self.observe_locked(&mut tx, &mut order).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn observe_locked(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        order: &mut Order,
    ) -> Result<(), StoreError> {
        let snapshot = self.chain.outputs(&order.payment_address).await?;
        let outputs = snapshot.outputs;
        if outputs.iter().any(|output| !output.valid()) {
            return Err(ChainError.into());
        }
        let now = sqlx::query_scalar::<_, DateTime<Utc>>("SELECT clock_timestamp()")
            .fetch_one(&mut **tx)
            .await?;
        sqlx::query(
            "UPDATE chain_outputs SET canonical=false, confirmations=0
                     WHERE order_id=$1 AND ($2 OR confirmations > 0)",
        )
        .bind(order.id)
        .bind(snapshot.mempool_complete)
        .execute(&mut **tx)
        .await?;
        for output in outputs.iter().filter(|output| output.canonical) {
            let inserted = sqlx::query(
                "INSERT INTO chain_outputs
                 (chain_profile,txid,vout,order_id,atoms,first_seen_at,canonical,confirmations)
                 VALUES ($1,$2,$3,$4,$5,$6,true,$7)
                 ON CONFLICT (chain_profile,txid,vout) DO UPDATE SET
                  canonical=EXCLUDED.canonical,confirmations=EXCLUDED.confirmations
                 WHERE chain_outputs.order_id=EXCLUDED.order_id AND chain_outputs.atoms=EXCLUDED.atoms",
            ).bind(self.chain.profile().id).bind(&output.txid).bind(output.vout).bind(order.id)
                .bind(output.atoms).bind(now).bind(output.confirmations).execute(&mut **tx).await?;
            if inserted.rows_affected() != 1 {
                return Err(ChainError.into());
            }
        }
        let coins = self.coins(tx, order).await?;
        let matured = |coin: &&Coin| coin.canonical && coin.confirmations >= self.confirmations;
        let confirmed_principal = sum(coins
            .iter()
            .filter(matured)
            .map(|coin| coin.principal_atoms));
        let status = sqlx::query_scalar::<_, String>(
            "SELECT state FROM fulfillment_jobs WHERE order_id=$1 FOR UPDATE",
        )
        .bind(order.id)
        .fetch_optional(&mut **tx)
        .await?;
        if order.disposition == "fulfill" && confirmed_principal < order.price_atoms {
            if status.as_deref() == Some("pending") {
                sqlx::query("DELETE FROM fulfillment_jobs WHERE order_id=$1")
                    .bind(order.id)
                    .execute(&mut **tx)
                    .await?;
                sqlx::query(
                    "UPDATE chain_outputs SET principal_atoms=0,refund_atoms=0 WHERE order_id=$1",
                )
                .bind(order.id)
                .execute(&mut **tx)
                .await?;
                order.disposition = "open".into();
            } else {
                order.incident = true;
            }
        }
        let timely_seen = sum(coins
            .iter()
            .filter(|coin| coin.canonical && coin.timely)
            .map(|coin| coin.atoms));
        let timely_confirmed = sum(coins
            .iter()
            .filter(matured)
            .filter(|coin| coin.timely)
            .map(|coin| coin.atoms));
        order.seen_atoms = timely_seen;
        order.confirmed_atoms = timely_confirmed;

        if order.disposition == "open" {
            let paid_in_time = timely_confirmed >= order.price_atoms && now < order.settle_by;
            if paid_in_time {
                let mut principal = order.price_atoms;
                for coin in coins.iter().filter(matured).filter(|coin| coin.timely) {
                    let applied = principal.min(coin.atoms);
                    principal -= applied;
                    self.allocate(tx, coin, applied, coin.atoms - applied)
                        .await?;
                }
                order.disposition = "fulfill".into();
                order.state = "processing".into();
                sqlx::query(
                    "INSERT INTO fulfillment_jobs (order_id) VALUES ($1) ON CONFLICT DO NOTHING",
                )
                .bind(order.id)
                .execute(&mut **tx)
                .await?;
            } else if now >= order.settle_by
                || (snapshot.mempool_complete
                    && now >= order.expires_at
                    && timely_seen < order.price_atoms)
            {
                order.disposition = "refund".into();
                order.state = "expired".into();
            } else if timely_seen >= order.price_atoms || now >= order.expires_at {
                order.state = "confirming".into();
            } else if timely_seen > 0 {
                order.state = "partial".into();
            } else {
                order.state = "awaiting_payment".into();
            }
        }
        let finalized = order.disposition == "refund" || order.state == "delivered";
        if finalized && !order.incident {
            let coins = self.coins(tx, order).await?;
            self.enqueue_refunds(tx, order, &coins).await?;
        }
        save_progress(tx, order).await?;
        Ok(())
    }

    async fn coins(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        order: &Order,
    ) -> Result<Vec<Coin>, StoreError> {
        Ok(sqlx::query_as::<_, Coin>(
            "SELECT o.*, first_seen_at < $2 AS timely,
              EXISTS(SELECT 1 FROM refund_inputs r
                WHERE (r.chain_profile,r.txid,r.vout)=(o.chain_profile,o.txid,o.vout)) AS reserved
             FROM chain_outputs o WHERE o.order_id=$1 ORDER BY first_seen_at,txid,vout",
        )
        .bind(order.id)
        .bind(order.expires_at)
        .fetch_all(&mut **tx)
        .await?)
    }

    async fn allocate(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        coin: &Coin,
        principal: i64,
        refund: i64,
    ) -> Result<(), StoreError> {
        sqlx::query("UPDATE chain_outputs SET principal_atoms=$1,refund_atoms=$2 WHERE chain_profile=$3 AND txid=$4 AND vout=$5")
            .bind(principal).bind(refund).bind(self.chain.profile().id).bind(&coin.txid).bind(coin.vout)
            .execute(&mut **tx).await?;
        Ok(())
    }

    async fn enqueue_refunds(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        order: &mut Order,
        coins: &[Coin],
    ) -> Result<(), StoreError> {
        // A formerly earmarked provider payment is returned only after definitive refusal. The
        // entire unreserved value can now be reimbursed, regardless of its prior allocation.
        let candidates: Vec<_> = coins
            .iter()
            .filter(|coin| {
                !coin.reserved
                    && coin.canonical
                    && coin.confirmations >= self.confirmations
                    && (order.disposition == "refund"
                        || coin.refund_atoms > 0
                        || coin.principal_atoms == 0)
            })
            .map(|coin| {
                let refund = if order.disposition == "refund" || coin.principal_atoms == 0 {
                    coin.atoms
                } else {
                    coin.refund_atoms
                };
                (coin, refund)
            })
            .collect();
        if candidates.is_empty() {
            return Ok(());
        }

        // A spend may consist of normal change plus excess; limit each transaction to the
        // native input cap minus a reserved fee input.
        for batch in candidates.chunks(100) {
            let atoms = sum(batch.iter().map(|(_, refund)| *refund));
            let id = Uuid::new_v4();
            sqlx::query("INSERT INTO refund_jobs (id,order_id,atoms) VALUES ($1,$2,$3)")
                .bind(id)
                .bind(order.id)
                .bind(atoms)
                .execute(&mut **tx)
                .await?;
            for (coin, refund) in batch {
                self.allocate(tx, coin, coin.atoms - refund, *refund)
                    .await?;
                sqlx::query("INSERT INTO refund_inputs (chain_profile,txid,vout,job_id,principal_atoms,refund_atoms) VALUES ($1,$2,$3,$4,$5,$6)")
                    .bind(self.chain.profile().id).bind(&coin.txid).bind(coin.vout).bind(id)
                    .bind(coin.atoms - refund).bind(refund).execute(&mut **tx).await?;
            }
        }
        if order.disposition == "refund" {
            order.state = "refund_pending".into();
        }
        Ok(())
    }

    async fn fulfill_one(&self) -> Result<bool, StoreError> {
        let next = sqlx::query_scalar::<_, Uuid>(
            "SELECT f.order_id FROM fulfillment_jobs f JOIN orders o ON o.id=f.order_id
              WHERE f.state NOT IN ('delivered','failed') AND NOT o.incident AND
                f.due_at<=clock_timestamp() AND (f.lease_until IS NULL OR f.lease_until<=clock_timestamp())
              ORDER BY f.due_at LIMIT 1",
        ).fetch_optional(&self.pool).await?;
        let Some(id) = next else {
            return Ok(false);
        };
        let mut tx = self.pool.begin().await?;
        let Some(order) = sqlx::query_as::<_, Order>(
            "SELECT * FROM orders WHERE id=$1 AND NOT incident FOR UPDATE SKIP LOCKED",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(false);
        };
        let Some(job) = sqlx::query_as::<_, Fulfillment>(
            "SELECT state,provider_reference,artifact_issued,
                COALESCE(dispatch_started_at>clock_timestamp()-interval '5 minutes',false) AS can_replay_original
              FROM fulfillment_jobs WHERE order_id=$1 AND state NOT IN ('delivered','failed') AND
                due_at<=clock_timestamp() AND (lease_until IS NULL OR lease_until<=clock_timestamp()) FOR UPDATE",
        ).bind(id).fetch_optional(&mut *tx).await? else { return Ok(false); };
        let target: Target = self
            .keys
            .decrypt(format!("destination:{id}").as_bytes(), &order.destination)?;
        let fresh_dispatch = job.state == "pending";
        let lease = Uuid::new_v4();
        sqlx::query("UPDATE fulfillment_jobs SET lease=$2,lease_until=clock_timestamp()+interval '45 seconds' WHERE order_id=$1")
            .bind(id).bind(lease).execute(&mut *tx).await?;
        tx.commit().await?;

        let provider = self.providers.get(target.category);
        let outcome = if fresh_dispatch {
            match self.offers(&target).await {
                Ok(options) if order.offer.permits(&target) && options.contains(&order.offer) => {
                    if !self.start_dispatch(id, lease, false).await? {
                        return Ok(true);
                    }
                    provider.submit(id, &target, &order.offer).await
                }
                Ok(_) => Outcome::Refused,
                Err(problem) => {
                    sqlx::query(
                        "UPDATE fulfillment_jobs SET lease=NULL,lease_until=NULL,
                                  due_at=clock_timestamp()+interval '10 seconds'
                                  WHERE order_id=$1 AND lease=$2 AND state='pending'",
                    )
                    .bind(id)
                    .bind(lease)
                    .execute(&self.pool)
                    .await?;
                    return Err(problem);
                }
            }
        } else if let Some(reference) = job.provider_reference.as_deref() {
            if job.artifact_issued {
                provider
                    .artifact(id, &target, &order.offer, reference)
                    .await
            } else {
                provider
                    .reconcile(id, &target, &order.offer, Some(reference))
                    .await
            }
        } else if provider.supports_submission_replay()
            && job.can_replay_original
            && self
                .offers(&target)
                .await
                .is_ok_and(|offers| offers.contains(&order.offer))
            && self.start_dispatch(id, lease, true).await?
        {
            provider.recover_submission(id, &target, &order.offer).await
        } else {
            provider.reconcile(id, &target, &order.offer, None).await
        };
        self.finish_fulfillment(id, lease, outcome).await?;
        Ok(true)
    }

    async fn start_dispatch(
        &self,
        id: Uuid,
        lease: Uuid,
        recovery: bool,
    ) -> Result<bool, StoreError> {
        let mut tx = self.pool.begin().await?;
        let Some(mut order) = sqlx::query_as::<_, Order>(
            "SELECT * FROM orders WHERE id=$1 AND NOT incident FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(false);
        };
        let current = sqlx::query_scalar::<_, Uuid>(
            "SELECT lease FROM fulfillment_jobs
             WHERE order_id=$1 AND lease=$2 AND lease_until>clock_timestamp() AND
               CASE WHEN $3 THEN state IN ('started','reconcile') AND provider_reference IS NULL
                  AND dispatch_started_at>clock_timestamp()-interval '5 minutes'
               ELSE state='pending' END FOR UPDATE",
        )
        .bind(id)
        .bind(lease)
        .bind(recovery)
        .fetch_optional(&mut *tx)
        .await?;
        if current.is_none() {
            return Ok(false);
        }
        self.observe_locked(&mut tx, &mut order).await?;
        if order.disposition != "fulfill" || order.incident {
            tx.commit().await?;
            return Ok(false);
        }
        let changed = sqlx::query(
            "UPDATE fulfillment_jobs SET state='started',
              lease_until=clock_timestamp()+interval '45 seconds',
              dispatch_started_at=COALESCE(dispatch_started_at,clock_timestamp())
              WHERE order_id=$1 AND lease=$2 AND lease_until>clock_timestamp()
                AND (NOT $3 OR dispatch_started_at>clock_timestamp()-interval '5 minutes')",
        )
        .bind(id)
        .bind(lease)
        .bind(recovery)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(changed.rows_affected() == 1)
    }

    async fn finish_fulfillment(
        &self,
        id: Uuid,
        lease: Uuid,
        outcome: Outcome,
    ) -> Result<(), StoreError> {
        let mut tx = self.pool.begin().await?;
        let mut order = sqlx::query_as::<_, Order>("SELECT * FROM orders WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let updated = sqlx::query_as::<_, (bool, Option<String>)>(
            "SELECT artifact_issued,provider_reference FROM fulfillment_jobs WHERE order_id=$1 AND lease=$2 FOR UPDATE",
        ).bind(id).bind(lease).fetch_optional(&mut *tx).await?;
        let Some((mut artifact_issued, known_reference)) = updated else {
            return Ok(());
        };
        let next_reference = match &outcome {
            Outcome::Pending { reference, .. } | Outcome::Delivered { reference, .. } => {
                Some(reference)
            }
            _ => None,
        };
        let outcome = if known_reference
            .as_ref()
            .is_some_and(|known| next_reference.is_some_and(|received| received != known))
        {
            Outcome::Unknown
        } else {
            outcome
        };
        let (job_state, reference) = match outcome {
            Outcome::Delivered {
                reference,
                delivery,
            } if delivery.valid_for(order.offer.category) => {
                artifact_issued = true;
                let payload = self
                    .keys
                    .encrypt(delivery_aad(&order).as_bytes(), &delivery)?;
                sqlx::query("UPDATE orders SET encrypted_delivery=$2 WHERE id=$1 AND encrypted_delivery IS NULL")
                    .bind(id).bind(payload).execute(&mut *tx).await?;
                order.state = "delivered".into();
                ("delivered", Some(reference))
            }
            Outcome::Delivered { reference, .. } => {
                artifact_issued = true;
                order.state = "pending_code".into();
                ("accepted", Some(reference))
            }
            Outcome::Pending {
                reference,
                artifact_pending,
            } => {
                artifact_issued |= artifact_pending;
                order.state = if artifact_issued {
                    "pending_code"
                } else {
                    "processing"
                }
                .into();
                ("accepted", Some(reference))
            }
            Outcome::Refused if order.encrypted_delivery.is_none() && !artifact_issued => {
                order.disposition = "refund".into();
                order.state = "refund_pending".into();
                ("failed", None)
            }
            _ => {
                order.state = "reconciling".into();
                ("reconcile", None)
            }
        };
        sqlx::query("UPDATE fulfillment_jobs SET state=$2,provider_reference=COALESCE(provider_reference,$3),
                     lease=NULL, lease_until=NULL, due_at=clock_timestamp()+interval '2 seconds',artifact_issued=$4 WHERE order_id=$1")
            .bind(id).bind(job_state).bind(reference).bind(artifact_issued).execute(&mut *tx).await?;
        save_progress(&mut tx, &order).await?;
        sqlx::query("UPDATE orders SET next_scan_at=clock_timestamp() WHERE id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn refund_one(&self) -> Result<bool, StoreError> {
        let mut tx = self.pool.begin().await?;
        let Some(job) = sqlx::query_as::<_, Refund>(
            "SELECT r.* FROM refund_jobs r JOIN orders o ON o.id=r.order_id WHERE (
                r.state<>'refunded' OR r.monitor_until>clock_timestamp()
              ) AND NOT o.incident AND r.due_at<=clock_timestamp()
              AND (r.lease_until IS NULL OR r.lease_until<=clock_timestamp())
              ORDER BY (r.state='refunded'),r.due_at LIMIT 1 FOR UPDATE OF r SKIP LOCKED",
        )
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(false);
        };
        let lease = Uuid::new_v4();
        sqlx::query("UPDATE refund_jobs SET lease=$2,lease_until=clock_timestamp()+interval '45 seconds' WHERE id=$1")
            .bind(job.id).bind(lease).execute(&mut *tx).await?;
        tx.commit().await?;

        let result = self.refund_external(&job, lease).await;
        let mut tx = self.pool.begin().await?;
        // Lock orders before mutating a refund row, matching the scanner's order of locks.
        let mut order = sqlx::query_as::<_, Order>("SELECT * FROM orders WHERE id=$1 FOR UPDATE")
            .bind(job.order_id)
            .fetch_one(&mut *tx)
            .await?;
        let new_state = match result {
            Ok(BroadcastStatus::Confirmed) => "refunded",
            Ok(BroadcastStatus::Pending) => "broadcast",
            Err(_) => "reconcile",
        };
        let changed = sqlx::query(
            "UPDATE refund_jobs SET state=$3,lease=NULL,lease_until=NULL,
              due_at=clock_timestamp()+CASE WHEN $3='refunded' THEN interval '30 seconds' ELSE interval '3 seconds' END,
              monitor_until=CASE WHEN $3='refunded' THEN COALESCE(monitor_until,clock_timestamp()+interval '24 hours')
                ELSE monitor_until END
              WHERE id=$1 AND lease=$2",
        ).bind(job.id).bind(lease).bind(new_state).execute(&mut *tx).await?;
        if changed.rows_affected() == 1 {
            order.refunded_atoms = sqlx::query_scalar::<_, i64>(
                "SELECT LEAST(9223372036854775807,COALESCE(SUM(atoms),0))::bigint
                  FROM refund_jobs WHERE order_id=$1 AND state='refunded'",
            )
            .bind(order.id)
            .fetch_one(&mut *tx)
            .await?;
            if order.disposition == "refund" {
                let pending: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM refund_jobs WHERE order_id=$1 AND state <> 'refunded')")
                    .bind(order.id).fetch_one(&mut *tx).await?;
                order.state = if pending {
                    "refund_pending"
                } else {
                    "refunded"
                }
                .into();
            }
            save_progress(&mut tx, &order).await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    async fn refund_external(
        &self,
        job: &Refund,
        lease: Uuid,
    ) -> Result<BroadcastStatus, StoreError> {
        if let (Some(payload), Some(txid)) = (&job.payload, &job.broadcast_id) {
            return Ok(self
                .chain
                .broadcast_refund(&PreparedRefund {
                    txid: txid.clone(),
                    payload: payload.clone(),
                })
                .await?);
        }
        let order = sqlx::query_as::<_, Order>("SELECT * FROM orders WHERE id=$1")
            .bind(job.order_id)
            .fetch_one(&self.pool)
            .await?;
        let live = self.chain.outputs(&order.payment_address).await?.outputs;
        let rows = sqlx::query_as::<_, (String,i32,i64)>(
            "SELECT o.txid,o.vout,o.atoms FROM chain_outputs o JOIN refund_inputs r
             ON (r.chain_profile,r.txid,r.vout)=(o.chain_profile,o.txid,o.vout) WHERE r.job_id=$1 ORDER BY o.txid,o.vout",
        ).bind(job.id).fetch_all(&self.pool).await?;
        let mut inputs = Vec::new();
        for (txid, vout, atoms) in rows {
            if !live.iter().any(|coin| {
                coin.txid == txid
                    && coin.vout == vout
                    && coin.atoms == atoms
                    && coin.canonical
                    && coin.confirmations >= self.confirmations
            }) {
                self.replan_unprepared_refund(job, lease).await?;
                return Err(ChainError.into());
            }
            inputs.push(RefundInput { txid, vout, atoms });
        }
        if inputs.is_empty() {
            return Err(ChainError.into());
        }
        let refund = self
            .chain
            .prepare_refund(
                RefundLease {
                    job: job.id,
                    token: lease,
                },
                order.id,
                &order.payment_address,
                &order.refund_address,
                job.atoms,
                &inputs,
            )
            .await?;
        let saved = sqlx::query(
            "UPDATE refund_jobs SET payload=$3,broadcast_id=$4,state='prepared'
              WHERE id=$1 AND lease=$2 AND lease_until>clock_timestamp() AND payload IS NULL",
        )
        .bind(job.id)
        .bind(lease)
        .bind(&refund.payload)
        .bind(&refund.txid)
        .execute(&self.pool)
        .await?;
        if saved.rows_affected() != 1 {
            return Err(ChainError.into());
        }
        Ok(self.chain.broadcast_refund(&refund).await?)
    }

    async fn replan_unprepared_refund(&self, job: &Refund, lease: Uuid) -> Result<(), StoreError> {
        let mut tx = self.pool.begin().await?;
        let mut order = sqlx::query_as::<_, Order>("SELECT * FROM orders WHERE id=$1 FOR UPDATE")
            .bind(job.order_id)
            .fetch_one(&mut *tx)
            .await?;
        let unlocked = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM refund_jobs WHERE id=$1 AND order_id=$2 AND lease=$3 AND
              lease_until>clock_timestamp() AND payload IS NULL AND broadcast_id IS NULL
              AND state IN ('pending','reconcile') FOR UPDATE",
        )
        .bind(job.id)
        .bind(order.id)
        .bind(lease)
        .fetch_optional(&mut *tx)
        .await?;
        if unlocked.is_none() || order.incident {
            return Ok(());
        }

        self.observe_locked(&mut tx, &mut order).await?;
        let invalid: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM refund_inputs r JOIN chain_outputs o
               ON (r.chain_profile,r.txid,r.vout)=(o.chain_profile,o.txid,o.vout)
               WHERE r.job_id=$1 AND (NOT o.canonical OR o.confirmations<$2))",
        )
        .bind(job.id)
        .bind(self.confirmations)
        .fetch_one(&mut *tx)
        .await?;
        if !invalid {
            tx.commit().await?;
            return Ok(());
        }

        // All three deletions occur under the order and old job locks. A previous lease
        // whose signer is still running cannot persist or broadcast after losing that job.
        sqlx::query("DELETE FROM refund_fee_reservations WHERE job_id=$1")
            .bind(job.id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM refund_inputs WHERE job_id=$1")
            .bind(job.id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM refund_jobs WHERE id=$1")
            .bind(job.id)
            .execute(&mut *tx)
            .await?;

        if !order.incident {
            let coins = self.coins(&mut tx, &order).await?;
            self.enqueue_refunds(&mut tx, &mut order, &coins).await?;
            if order.disposition == "refund" {
                let pending: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM refund_jobs WHERE order_id=$1 AND state<>'refunded')")
                    .bind(order.id).fetch_one(&mut *tx).await?;
                order.state = if pending {
                    "refund_pending"
                } else if order.refunded_atoms > 0 {
                    "refunded"
                } else {
                    "expired"
                }
                .into();
            }
            save_progress(&mut tx, &order).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn lookup_order(pool: &PgPool, idempotency: &[u8]) -> Result<Option<Order>, sqlx::Error> {
    sqlx::query_as("SELECT * FROM orders WHERE idempotency_hash=$1")
        .bind(idempotency)
        .fetch_optional(pool)
        .await
}

async fn save_progress(
    tx: &mut Transaction<'_, Postgres>,
    order: &Order,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE orders SET disposition=$2,state=$3,confirmed_atoms=$4,seen_atoms=$5,
        refunded_atoms=$6,incident=$7,next_scan_at=clock_timestamp()+CASE
          WHEN created_at<clock_timestamp()-interval '1 day' THEN interval '5 minutes'
          WHEN state IN ('expired','delivered','refunded') THEN interval '15 seconds'
          ELSE interval '1 second' END WHERE id=$1",
    )
    .bind(order.id)
    .bind(&order.disposition)
    .bind(&order.state)
    .bind(order.confirmed_atoms)
    .bind(order.seen_atoms)
    .bind(order.refunded_atoms)
    .bind(order.incident)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn sum(iter: impl Iterator<Item = i64>) -> i64 {
    iter.fold(0_i64, i64::saturating_add)
}
