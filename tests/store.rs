use async_trait::async_trait;
use lotus_core::address::{Address, Network};
use lotus_topup::{
    chain::{
        BroadcastStatus, Chain, ChainError, PaymentSnapshot, PreparedRefund, RefundInput,
        RefundLease, mock::MockChain,
    },
    crypto::Keys,
    model::{Category, Delivery, Offer, Target},
    oracle::FixedOracle,
    providers::{
        EsimProvider, Outcome, ProviderError, Providers, TopUpProvider,
        mock::{MockEsimProvider, MockGiftCardProvider, MockTopUpProvider, MockUtilityProvider},
    },
    store::{Checkout, Store, StoreError},
};
use sqlx::PgPool;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::sync::Notify;
use uuid::Uuid;

fn storefront(pool: PgPool, providers: Option<Arc<Providers>>) -> Store {
    let keys = Keys::new(&[12; 32]);
    Store {
        providers: providers.unwrap_or_else(|| Arc::new(Providers::mock(&pool))),
        chain: Arc::new(MockChain::new(pool.clone(), keys.clone())),
        pool,
        keys,
        oracle: Arc::new(FixedOracle("0.25".into())),
        confirmations: 2,
    }
}

fn airtime() -> Target {
    Target {
        category: Category::Airtime,
        country: "ZW".into(),
        account: Some("+263771234567".into()),
    }
}

fn refund_address() -> String {
    Address::from_branch_root(Network::Regtest, [11; 32]).encode()
}

async fn quote(store: &Store, target: Target) -> Checkout {
    let offer = store.offers(&target).await.unwrap().remove(0);
    store
        .create(
            &Uuid::new_v4().to_string(),
            target,
            &offer.id,
            &refund_address(),
            0,
        )
        .await
        .unwrap()
}

async fn output(
    store: &Store,
    checkout: &Checkout,
    byte: u8,
    atoms: i64,
    depth: i32,
    canonical: bool,
) {
    sqlx::query(
        "INSERT INTO mock_chain (address,txid,vout,atoms,confirmations,canonical)
                 VALUES ($1,$2,0,$3,$4,$5)
                 ON CONFLICT (txid,vout) DO UPDATE SET
                    confirmations=EXCLUDED.confirmations,canonical=EXCLUDED.canonical",
    )
    .bind(checkout.receipt.payment_address.as_ref().unwrap())
    .bind(hex::encode([byte; 32]))
    .bind(atoms)
    .bind(depth)
    .bind(canonical)
    .execute(&store.pool)
    .await
    .unwrap();
    wake(store).await;
}

async fn wake(store: &Store) {
    sqlx::query("UPDATE orders SET next_scan_at=clock_timestamp()")
        .execute(&store.pool)
        .await
        .unwrap();
}

async fn status(store: &Store, path: &str) -> lotus_topup::model::Receipt {
    store.receipt(&path[3..]).await.unwrap()
}

#[sqlx::test]
async fn one_order_and_dispatch_under_concurrent_creation_and_workers(pool: PgPool) {
    let store = storefront(pool, None);
    let address = refund_address();
    let target = airtime();
    let both = tokio::join!(
        store.create("same_attempt", target.clone(), "ZW-data-500", &address, 0),
        store.create("same_attempt", target.clone(), "ZW-data-500", &address, 0),
    );
    let checkout = both.0.unwrap();
    assert_eq!(checkout.receipt_path, both.1.unwrap().receipt_path);
    assert!(matches!(
        store
            .create("same_attempt", target, "ZW-data-1000", &address, 0)
            .await,
        Err(StoreError::Conflict)
    ));
    output(&store, &checkout, 2, 4_000_000, 2, true).await;
    let (one, two) = tokio::join!(store.tick(), store.tick());
    one.unwrap();
    two.unwrap();
    assert_eq!(
        status(&store, &checkout.receipt_path).await.status,
        "delivered"
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM mock_vendor_orders")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[sqlx::test]
async fn provisional_reorg_and_last_partial_crossing_the_price(pool: PgPool) {
    let store = storefront(pool, None);
    let checkout = quote(&store, airtime()).await;
    output(&store, &checkout, 3, 2_500_000, 2, true).await;
    store.tick().await.unwrap();
    let part = status(&store, &checkout.receipt_path).await;
    assert_eq!(
        (part.status.as_str(), part.remaining.as_str()),
        ("partial", "1.5")
    );

    output(&store, &checkout, 4, 2_000_000, 0, true).await;
    store.tick().await.unwrap();
    assert_eq!(
        status(&store, &checkout.receipt_path).await.status,
        "confirming"
    );
    output(&store, &checkout, 4, 2_000_000, 0, false).await;
    store.tick().await.unwrap();
    assert_eq!(
        status(&store, &checkout.receipt_path).await.status,
        "partial"
    );
    output(&store, &checkout, 5, 2_000_000, 2, true).await;
    store.tick().await.unwrap();
    wake(&store).await;
    store.tick().await.unwrap();
    let receipt = status(&store, &checkout.receipt_path).await;
    assert_eq!(
        (receipt.status.as_str(), receipt.refunded.as_str()),
        ("delivered", "0.5")
    );
    let recorded: (i64, i64) =
        sqlx::query_as("SELECT principal_atoms,refund_atoms FROM chain_outputs WHERE txid=$1")
            .bind(hex::encode([5; 32]))
            .fetch_one(&store.pool)
            .await
            .unwrap();
    assert_eq!(recorded, (1_500_000, 500_000));
    let sent: (String, i64) = sqlx::query_as("SELECT address,atoms FROM mock_broadcasts")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(sent, (refund_address(), 500_000));
}

#[sqlx::test]
async fn settled_expiry_cannot_reopen_when_late_coins_mature(pool: PgPool) {
    let store = storefront(pool, None);
    let checkout = quote(&store, airtime()).await;
    output(&store, &checkout, 6, 3_000_000, 2, true).await;
    store.tick().await.unwrap();
    output(&store, &checkout, 7, 1_000_000, 0, true).await;
    store.tick().await.unwrap();
    assert_eq!(
        status(&store, &checkout.receipt_path).await.status,
        "confirming"
    );

    sqlx::query(
        "UPDATE orders SET created_at=created_at-interval '36 minutes',
           expires_at=expires_at-interval '36 minutes',settle_by=settle_by-interval '36 minutes',
           next_scan_at=clock_timestamp()",
    )
    .execute(&store.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE chain_outputs SET first_seen_at=first_seen_at-interval '36 minutes'")
        .execute(&store.pool)
        .await
        .unwrap();
    store.tick().await.unwrap();
    assert_eq!(status(&store, &checkout.receipt_path).await.refunded, "3");
    output(&store, &checkout, 7, 1_000_000, 2, true).await;
    store.tick().await.unwrap();
    let receipt = status(&store, &checkout.receipt_path).await;
    assert_eq!(
        (receipt.status.as_str(), receipt.refunded.as_str()),
        ("refunded", "4")
    );
    let dispatched: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM fulfillment_jobs)")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert!(!dispatched);
}

#[sqlx::test]
async fn carrier_refusal_refunds_once_and_unknown_result_reconciles_without_retry(pool: PgPool) {
    let store = storefront(pool, None);
    for (suffix, byte, wanted) in [("9999", 12, "refunded"), ("9998", 13, "delivered")] {
        let target = Target {
            account: Some(format!("+26377123{suffix}")),
            ..airtime()
        };
        let checkout = quote(&store, target).await;
        output(&store, &checkout, byte, 4_000_000, 2, true).await;
        store.tick().await.unwrap();
        sqlx::query("UPDATE fulfillment_jobs SET due_at=clock_timestamp()")
            .execute(&store.pool)
            .await
            .unwrap();
        wake(&store).await;
        store.tick().await.unwrap();
        store.tick().await.unwrap();
        assert_eq!(status(&store, &checkout.receipt_path).await.status, wanted);
    }
    let transfers: i64 = sqlx::query_scalar("SELECT count(*) FROM mock_broadcasts")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(transfers, 1);
    let ledger: i64 = sqlx::query_scalar("SELECT count(*) FROM mock_vendor_orders")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(ledger, 2);
}

#[sqlx::test]
async fn protected_goods_are_only_disclosed_with_private_receipt(pool: PgPool) {
    let store = storefront(pool, None);
    for (category, account, output_id, cost) in [
        (Category::Utility, Some("942214798"), 20, 20_000_000),
        (Category::Giftcard, None, 21, 20_000_000),
        (Category::Esim, None, 22, 16_000_000),
    ] {
        let target = Target {
            category,
            country: "ZW".into(),
            account: account.map(str::to_owned),
        };
        let checkout = quote(&store, target).await;
        output(&store, &checkout, output_id, cost, 2, true).await;
        store.tick().await.unwrap();
        let private = status(&store, &checkout.receipt_path).await;
        let public = status(&store, &checkout.return_path).await;
        assert_eq!(public.status, "delivered");
        assert!(
            public.delivery.is_none()
                && public.payment_address.is_none()
                && public.refund_address.is_none()
        );
        let raw = match private.delivery.unwrap() {
            Delivery::Utility { token } => token,
            Delivery::Giftcard { code } => code,
            Delivery::Esim { lpa } => lpa,
            Delivery::Airtime => panic!("wrong receipt"),
        };
        let stored: Vec<u8> =
            sqlx::query_scalar("SELECT encrypted_delivery FROM orders WHERE category=$1")
                .bind(category.to_string())
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert!(
            !stored
                .windows(raw.len())
                .any(|window| window == raw.as_bytes())
        );
        assert_eq!(
            raw,
            match status(&store, &checkout.receipt_path)
                .await
                .delivery
                .unwrap()
            {
                Delivery::Utility { token } => token,
                Delivery::Giftcard { code } => code,
                Delivery::Esim { lpa } => lpa,
                Delivery::Airtime => panic!("wrong receipt"),
            }
        );
    }
}

struct SlowPreflight {
    reached: Notify,
    release: Notify,
    requests: AtomicUsize,
    charged: AtomicUsize,
}

#[async_trait]
impl TopUpProvider for SlowPreflight {
    async fn offers(&self, target: &Target) -> Result<Vec<Offer>, ProviderError> {
        if self.requests.fetch_add(1, Ordering::SeqCst) == 2 {
            self.reached.notify_one();
            self.release.notified().await;
        }
        Ok(MockTopUpProvider::catalog(target))
    }

    async fn submit(&self, _order: Uuid, _target: &Target, _offer: &Offer) -> Outcome {
        self.charged.fetch_add(1, Ordering::SeqCst);
        Outcome::Unknown
    }

    async fn reconcile(
        &self,
        _order: Uuid,
        _target: &Target,
        _offer: &Offer,
        _reference: Option<&str>,
    ) -> Outcome {
        Outcome::Unknown
    }
}

#[sqlx::test]
async fn vendor_preflight_delayed_until_after_reorg_does_not_charge(pool: PgPool) {
    let provider = Arc::new(SlowPreflight {
        reached: Notify::new(),
        release: Notify::new(),
        requests: AtomicUsize::new(0),
        charged: AtomicUsize::new(0),
    });
    let providers = Arc::new(Providers::new(
        provider.clone(),
        Arc::new(MockUtilityProvider::new(&pool)),
        Arc::new(MockGiftCardProvider::new(&pool)),
        Arc::new(MockEsimProvider::new(&pool)),
    ));
    let store = storefront(pool, Some(providers));
    let checkout = quote(&store, airtime()).await;
    output(&store, &checkout, 41, 4_000_000, 2, true).await;
    let background = tokio::spawn({
        let store = store.clone();
        async move { store.tick().await }
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(8),
        provider.reached.notified(),
    )
    .await
    .unwrap();
    output(&store, &checkout, 41, 4_000_000, 0, false).await;
    provider.release.notify_one();
    background.await.unwrap().unwrap();
    assert_eq!(provider.charged.load(Ordering::SeqCst), 0);
    assert_eq!(
        status(&store, &checkout.receipt_path).await.status,
        "awaiting_payment"
    );
}

struct ContradictoryGiftDelivery;

#[async_trait]
impl TopUpProvider for ContradictoryGiftDelivery {
    async fn offers(&self, target: &Target) -> Result<Vec<Offer>, ProviderError> {
        Ok(MockGiftCardProvider::catalog(target))
    }

    async fn submit(&self, _order: Uuid, _target: &Target, _offer: &Offer) -> Outcome {
        Outcome::Pending {
            reference: "original-vendor-order".into(),
            artifact_pending: true,
        }
    }

    async fn reconcile(
        &self,
        _order: Uuid,
        _target: &Target,
        _offer: &Offer,
        reference: Option<&str>,
    ) -> Outcome {
        assert_eq!(reference, Some("original-vendor-order"));
        Outcome::Refused
    }
}

#[sqlx::test]
async fn provider_claiming_failure_after_issuing_a_gift_never_triggers_a_refund(pool: PgPool) {
    let providers = Arc::new(Providers::new(
        Arc::new(MockTopUpProvider::new(&pool)),
        Arc::new(MockUtilityProvider::new(&pool)),
        Arc::new(ContradictoryGiftDelivery),
        Arc::new(MockEsimProvider::new(&pool)),
    ));
    let store = storefront(pool, Some(providers));
    let checkout = quote(
        &store,
        Target {
            category: Category::Giftcard,
            country: "ZW".into(),
            account: None,
        },
    )
    .await;
    output(&store, &checkout, 63, 20_000_000, 2, true).await;
    store.tick().await.unwrap();
    assert_eq!(
        status(&store, &checkout.receipt_path).await.status,
        "pending_code"
    );
    sqlx::query("UPDATE fulfillment_jobs SET due_at=clock_timestamp()")
        .execute(&store.pool)
        .await
        .unwrap();
    store.tick().await.unwrap();
    assert_eq!(
        status(&store, &checkout.receipt_path).await.status,
        "reconciling"
    );
    wake(&store).await;
    store.tick().await.unwrap();
    let refunds: i64 = sqlx::query_scalar("SELECT count(*) FROM refund_jobs")
        .fetch_one(&store.pool)
        .await
        .unwrap();
    assert_eq!(refunds, 0);
}

struct ControlledRefunds {
    chain: MockChain,
    mempool_unavailable: AtomicBool,
    prepare_blocked: AtomicBool,
    refund_orphaned: AtomicBool,
    attempts: std::sync::Mutex<Vec<PreparedRefund>>,
}

#[async_trait]
impl Chain for ControlledRefunds {
    fn address(&self, order: Uuid) -> Result<String, ChainError> {
        self.chain.address(order)
    }

    async fn outputs(&self, address: &str) -> Result<PaymentSnapshot, ChainError> {
        let mut snapshot = self.chain.outputs(address).await?;
        if self.mempool_unavailable.load(Ordering::SeqCst) {
            snapshot.mempool_complete = false;
            snapshot.outputs.retain(|coin| coin.confirmations > 0);
        }
        Ok(snapshot)
    }

    async fn prepare_refund(
        &self,
        lease: RefundLease,
        order: Uuid,
        from: &str,
        to: &str,
        atoms: i64,
        coins: &[RefundInput],
    ) -> Result<PreparedRefund, ChainError> {
        if self.prepare_blocked.load(Ordering::SeqCst) {
            return Err(ChainError);
        }
        self.chain
            .prepare_refund(lease, order, from, to, atoms, coins)
            .await
    }

    async fn broadcast_refund(
        &self,
        prepared: &PreparedRefund,
    ) -> Result<BroadcastStatus, ChainError> {
        self.attempts.lock().unwrap().push(prepared.clone());
        if self.refund_orphaned.load(Ordering::SeqCst) {
            return Ok(BroadcastStatus::Pending);
        }
        self.chain.broadcast_refund(prepared).await
    }
}

fn controlled_refunds(pool: PgPool, prepare_blocked: bool) -> (Store, Arc<ControlledRefunds>) {
    let mut store = storefront(pool, None);
    let chain = Arc::new(ControlledRefunds {
        chain: MockChain::new(store.pool.clone(), store.keys.clone()),
        mempool_unavailable: AtomicBool::new(false),
        prepare_blocked: AtomicBool::new(prepare_blocked),
        refund_orphaned: AtomicBool::new(false),
        attempts: std::sync::Mutex::new(Vec::new()),
    });
    store.chain = chain.clone();
    (store, chain)
}

async fn tick_refunds_now(store: &Store) {
    sqlx::query("UPDATE refund_jobs SET due_at=clock_timestamp()")
        .execute(&store.pool)
        .await
        .unwrap();
    store.tick().await.unwrap();
}

#[sqlx::test]
async fn incomplete_mempool_keeps_earlier_payment_eligible_after_quote_expiry(pool: PgPool) {
    let (store, chain) = controlled_refunds(pool, false);
    let checkout = quote(&store, airtime()).await;
    output(&store, &checkout, 69, 4_000_000, 0, true).await;
    store.tick().await.unwrap();

    chain.mempool_unavailable.store(true, Ordering::SeqCst);
    sqlx::query("UPDATE orders SET expires_at=clock_timestamp(), next_scan_at=clock_timestamp()")
        .execute(&store.pool)
        .await
        .unwrap();
    store.tick().await.unwrap();
    assert_eq!(
        status(&store, &checkout.receipt_path).await.status,
        "confirming"
    );

    output(&store, &checkout, 69, 4_000_000, 2, true).await;
    store.tick().await.unwrap();
    assert_eq!(
        status(&store, &checkout.receipt_path).await.status,
        "delivered"
    );
}

#[sqlx::test]
async fn unprepared_refund_releases_orphan_and_pays_canonical_survivor_once(pool: PgPool) {
    let (store, chain) = controlled_refunds(pool, true);
    let order = quote(&store, airtime()).await;
    output(&store, &order, 70, 1_250_000, 2, true).await;
    output(&store, &order, 71, 1_000_000, 2, true).await;
    store.tick().await.unwrap();

    sqlx::query("UPDATE orders SET created_at=created_at-interval '6 minutes',
                   expires_at=expires_at-interval '6 minutes',settle_by=settle_by-interval '6 minutes'")
        .execute(&store.pool).await.unwrap();
    sqlx::query("UPDATE chain_outputs SET first_seen_at=first_seen_at-interval '6 minutes'")
        .execute(&store.pool)
        .await
        .unwrap();
    wake(&store).await;
    store.tick().await.unwrap();

    let old: Uuid =
        sqlx::query_scalar("SELECT id FROM refund_jobs WHERE payload IS NULL AND atoms=2250000")
            .fetch_one(&store.pool)
            .await
            .unwrap();
    sqlx::query("INSERT INTO refund_fee_reservations (job_id,txid,vout) VALUES ($1,$2,0)")
        .bind(old)
        .bind(hex::encode([100; 32]))
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(chain.attempts.lock().unwrap().is_empty());
    output(&store, &order, 70, 1_250_000, 0, false).await;
    chain.prepare_blocked.store(false, Ordering::SeqCst);
    tick_refunds_now(&store).await;

    assert_eq!(status(&store, &order.receipt_path).await.refunded, "1");
    let actual: Vec<(Uuid, i64)> = sqlx::query_as("SELECT id,atoms FROM refund_jobs")
        .fetch_all(&store.pool)
        .await
        .unwrap();
    assert_eq!(actual.len(), 1);
    assert_ne!(actual[0].0, old);
    assert_eq!(actual[0].1, 1_000_000);
    assert_eq!(chain.attempts.lock().unwrap().len(), 1);
    let reserve: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM refund_fee_reservations WHERE job_id=$1)")
            .bind(old)
            .fetch_one(&store.pool)
            .await
            .unwrap();
    assert!(!reserve);
}

#[sqlx::test]
async fn confirmed_refund_is_counted_once_even_through_orphan_and_remine(pool: PgPool) {
    let (store, chain) = controlled_refunds(pool, false);
    let order = quote(
        &store,
        Target {
            account: Some("+263771239999".into()),
            ..airtime()
        },
    )
    .await;
    output(&store, &order, 73, 4_000_000, 2, true).await;
    store.tick().await.unwrap();
    wake(&store).await;
    tick_refunds_now(&store).await;
    assert_eq!(status(&store, &order.receipt_path).await.refunded, "4");
    tick_refunds_now(&store).await;
    assert_eq!(status(&store, &order.receipt_path).await.refunded, "4");

    chain.refund_orphaned.store(true, Ordering::SeqCst);
    tick_refunds_now(&store).await;
    let orphaned = status(&store, &order.receipt_path).await;
    assert_eq!(
        (orphaned.status.as_str(), orphaned.refunded.as_str()),
        ("refund_pending", "0")
    );
    chain.refund_orphaned.store(false, Ordering::SeqCst);
    tick_refunds_now(&store).await;
    let reminted = status(&store, &order.receipt_path).await;
    assert_eq!(
        (reminted.status.as_str(), reminted.refunded.as_str()),
        ("refunded", "4")
    );
    let attempts = chain.attempts.lock().unwrap();
    assert_eq!(attempts.len(), 4);
    assert!(
        attempts
            .iter()
            .all(|item| item.txid == attempts[0].txid && item.payload == attempts[0].payload)
    );
}

struct OutageAirtime(AtomicBool);

#[async_trait]
impl TopUpProvider for OutageAirtime {
    async fn offers(&self, target: &Target) -> Result<Vec<Offer>, ProviderError> {
        if self.0.load(Ordering::SeqCst) {
            Err(ProviderError)
        } else {
            Ok(MockTopUpProvider::catalog(target))
        }
    }

    async fn submit(&self, _order: Uuid, _target: &Target, _offer: &Offer) -> Outcome {
        panic!("outage must keep preflight from charging");
    }

    async fn reconcile(
        &self,
        _order: Uuid,
        _target: &Target,
        _offer: &Offer,
        _reference: Option<&str>,
    ) -> Outcome {
        Outcome::Unknown
    }
}

#[sqlx::test]
async fn provider_outage_cannot_starve_a_chain_only_refund(pool: PgPool) {
    let vendor = Arc::new(OutageAirtime(AtomicBool::new(false)));
    let providers = Arc::new(Providers::new(
        vendor.clone(),
        Arc::new(MockUtilityProvider::new(&pool)),
        Arc::new(MockGiftCardProvider::new(&pool)),
        Arc::new(MockEsimProvider::new(&pool)),
    ));
    let store = storefront(pool, Some(providers));
    let refused = quote(
        &store,
        Target {
            category: Category::Utility,
            country: "ZW".into(),
            account: Some("74879999".into()),
        },
    )
    .await;
    output(&store, &refused, 74, 20_000_000, 2, true).await;
    store.tick().await.unwrap();

    let funded = quote(&store, airtime()).await;
    vendor.0.store(true, Ordering::SeqCst);
    output(&store, &funded, 75, 4_000_000, 2, true).await;
    assert!(matches!(store.tick().await, Err(StoreError::Provider(_))));
    assert_eq!(
        status(&store, &refused.receipt_path).await.status,
        "refunded"
    );
    assert_eq!(
        status(&store, &funded.receipt_path).await.status,
        "processing"
    );
}

struct RecoverableGift {
    submits: AtomicUsize,
    artifacts: AtomicUsize,
}

#[async_trait]
impl TopUpProvider for RecoverableGift {
    async fn offers(&self, target: &Target) -> Result<Vec<Offer>, ProviderError> {
        Ok(MockGiftCardProvider::catalog(target))
    }

    async fn submit(&self, _order: Uuid, _target: &Target, _offer: &Offer) -> Outcome {
        self.submits.fetch_add(1, Ordering::SeqCst);
        Outcome::Pending {
            reference: "vendor-accepted".into(),
            artifact_pending: true,
        }
    }

    async fn reconcile(
        &self,
        _order: Uuid,
        _target: &Target,
        _offer: &Offer,
        _reference: Option<&str>,
    ) -> Outcome {
        panic!("durable acceptance should proceed directly to code retrieval");
    }

    async fn artifact(
        &self,
        _order: Uuid,
        _target: &Target,
        _offer: &Offer,
        reference: &str,
    ) -> Outcome {
        assert_eq!(reference, "vendor-accepted");
        self.artifacts.fetch_add(1, Ordering::SeqCst);
        Outcome::Delivered {
            reference: reference.into(),
            delivery: Delivery::Giftcard {
                code: "FIXTURE-ARTIFACT-1".into(),
            },
        }
    }
}

#[sqlx::test]
async fn restart_after_vendor_accepted_resumes_artifact_without_new_purchase(pool: PgPool) {
    let vendor = Arc::new(RecoverableGift {
        submits: AtomicUsize::new(0),
        artifacts: AtomicUsize::new(0),
    });
    let providers = Arc::new(Providers::new(
        Arc::new(MockTopUpProvider::new(&pool)),
        Arc::new(MockUtilityProvider::new(&pool)),
        vendor.clone(),
        Arc::new(MockEsimProvider::new(&pool)),
    ));
    let first = storefront(pool.clone(), Some(providers.clone()));
    let checkout = quote(
        &first,
        Target {
            category: Category::Giftcard,
            country: "ZW".into(),
            account: None,
        },
    )
    .await;
    output(&first, &checkout, 76, 20_000_000, 2, true).await;
    first.tick().await.unwrap();
    let accepted: (String, bool) =
        sqlx::query_as("SELECT provider_reference,artifact_issued FROM fulfillment_jobs")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(accepted, ("vendor-accepted".into(), true));
    assert_eq!(vendor.artifacts.load(Ordering::SeqCst), 0);
    drop(first);

    let restarted = storefront(pool.clone(), Some(providers));
    sqlx::query("UPDATE fulfillment_jobs SET due_at=clock_timestamp()")
        .execute(&pool)
        .await
        .unwrap();
    restarted.tick().await.unwrap();
    assert_eq!(
        status(&restarted, &checkout.receipt_path).await.status,
        "delivered"
    );
    assert_eq!(vendor.submits.load(Ordering::SeqCst), 1);
    assert_eq!(vendor.artifacts.load(Ordering::SeqCst), 1);
}

#[sqlx::test]
async fn only_provider_verified_alternative_can_be_committed_as_carrier(pool: PgPool) {
    let store = storefront(pool, None);
    let target = Target {
        account: Some("+263771237770".into()),
        ..airtime()
    };
    let offers = store.offers(&target).await.unwrap();
    assert_eq!(offers[0].supplier, "Econet");
    let alt = offers
        .iter()
        .find(|option| option.supplier == "NetOne")
        .unwrap();
    let saved = store
        .create(
            "ported-number-fixture",
            target,
            &alt.id,
            &refund_address(),
            0,
        )
        .await
        .unwrap();
    assert_eq!(saved.receipt.supplier, "NetOne");
    assert!(matches!(
        store
            .create(
                "wrong-number-fixture",
                airtime(),
                &alt.id,
                &refund_address(),
                0
            )
            .await,
        Err(StoreError::OfferUnavailable)
    ));
}

#[sqlx::test]
async fn replay_uses_only_encrypted_committed_destination_for_low_entropy_inputs(pool: PgPool) {
    let store = storefront(pool, None);
    let target = Target {
        category: Category::Utility,
        country: "ZW".into(),
        account: Some("11234".into()),
    };
    let first = store
        .create(
            "replay-destination",
            target.clone(),
            "ZW-utility-5",
            &refund_address(),
            0,
        )
        .await
        .unwrap();
    let next = store
        .create(
            "replay-destination",
            target,
            "ZW-utility-5",
            &refund_address(),
            0,
        )
        .await
        .unwrap();
    assert_eq!(first.receipt_path, next.receipt_path);
    let changed = Target {
        category: Category::Utility,
        country: "ZW".into(),
        account: Some("21234".into()),
    };
    assert!(matches!(
        store
            .create(
                "replay-destination",
                changed,
                "ZW-utility-5",
                &refund_address(),
                0
            )
            .await,
        Err(StoreError::Conflict)
    ));
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns
            WHERE table_name='orders' AND column_name='request_hash')",
    )
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert!(!exists);
}

#[sqlx::test]
async fn prepared_refund_is_not_replanned_after_an_order_input_is_orphaned(pool: PgPool) {
    let (store, chain) = controlled_refunds(pool, false);
    let order = quote(
        &store,
        Target {
            account: Some("+263771239999".into()),
            ..airtime()
        },
    )
    .await;
    output(&store, &order, 81, 2_000_000, 2, true).await;
    output(&store, &order, 82, 2_000_000, 2, true).await;
    store.tick().await.unwrap();
    wake(&store).await;
    chain.refund_orphaned.store(true, Ordering::SeqCst);
    tick_refunds_now(&store).await;
    let old: Uuid = sqlx::query_scalar("SELECT id FROM refund_jobs WHERE payload IS NOT NULL")
        .fetch_one(&store.pool)
        .await
        .unwrap();

    output(&store, &order, 81, 2_000_000, 0, false).await;
    tick_refunds_now(&store).await;
    let jobs: Vec<(Uuid, i64)> = sqlx::query_as("SELECT id,atoms FROM refund_jobs")
        .fetch_all(&store.pool)
        .await
        .unwrap();
    assert_eq!(jobs, [(old, 4_000_000)]);
    assert_eq!(status(&store, &order.receipt_path).await.refunded, "0");
    let attempts = chain.attempts.lock().unwrap();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0].payload, attempts[1].payload);
    assert_eq!(attempts[0].txid, attempts[1].txid);
}

#[derive(Default)]
struct LostReplyEsim {
    submitted: std::sync::Mutex<Vec<(Uuid, Offer)>>,
    replayed: AtomicUsize,
    parked: AtomicUsize,
}

#[async_trait]
impl TopUpProvider for LostReplyEsim {
    async fn offers(&self, target: &Target) -> Result<Vec<Offer>, ProviderError> {
        Ok(MockEsimProvider::catalog(target))
    }

    async fn submit(&self, order: Uuid, _target: &Target, offer: &Offer) -> Outcome {
        self.submitted.lock().unwrap().push((order, offer.clone()));
        Outcome::Unknown
    }

    fn supports_submission_replay(&self) -> bool {
        true
    }

    async fn recover_submission(&self, order: Uuid, _target: &Target, offer: &Offer) -> Outcome {
        assert!(
            self.submitted
                .lock()
                .unwrap()
                .contains(&(order, offer.clone()))
        );
        self.replayed.fetch_add(1, Ordering::SeqCst);
        Outcome::Pending {
            reference: "same-vendor-order".into(),
            artifact_pending: true,
        }
    }

    async fn reconcile(
        &self,
        _order: Uuid,
        _target: &Target,
        _offer: &Offer,
        reference: Option<&str>,
    ) -> Outcome {
        assert!(reference.is_none());
        self.parked.fetch_add(1, Ordering::SeqCst);
        Outcome::Unknown
    }
    async fn artifact(
        &self,
        _order: Uuid,
        _target: &Target,
        _offer: &Offer,
        reference: &str,
    ) -> Outcome {
        Outcome::Pending {
            reference: reference.into(),
            artifact_pending: true,
        }
    }
}

impl EsimProvider for LostReplyEsim {}

#[sqlx::test]
async fn ambiguous_esim_replay_keeps_original_body_and_closes_after_the_window(pool: PgPool) {
    let vendor = Arc::new(LostReplyEsim::default());
    let providers = Arc::new(Providers::new(
        Arc::new(MockTopUpProvider::new(&pool)),
        Arc::new(MockUtilityProvider::new(&pool)),
        Arc::new(MockGiftCardProvider::new(&pool)),
        vendor.clone(),
    ));
    let store = storefront(pool.clone(), Some(providers));
    let target = Target {
        category: Category::Esim,
        country: "ZW".into(),
        account: None,
    };
    let recent = quote(&store, target.clone()).await;
    let expired = quote(&store, target).await;
    output(&store, &recent, 90, 16_000_000, 2, true).await;
    output(&store, &expired, 91, 16_000_000, 2, true).await;
    store.tick().await.unwrap();
    assert_eq!(vendor.submitted.lock().unwrap().len(), 2);
    sqlx::query(
        "UPDATE fulfillment_jobs AS f SET due_at=clock_timestamp(),dispatch_started_at=CASE
          WHEN o.payment_address=$1 THEN clock_timestamp()-interval '6 minutes' ELSE dispatch_started_at END
          FROM orders AS o WHERE o.id=f.order_id",
    ).bind(expired.receipt.payment_address.as_deref().unwrap())
        .execute(&pool).await.unwrap();
    store.tick().await.unwrap();
    assert_eq!(vendor.replayed.load(Ordering::SeqCst), 1);
    assert_eq!(vendor.parked.load(Ordering::SeqCst), 1);
    assert_eq!(
        status(&store, &recent.receipt_path).await.status,
        "pending_code"
    );
    assert_eq!(
        status(&store, &expired.receipt_path).await.status,
        "reconciling"
    );
}

#[sqlx::test]
async fn delivered_order_reports_an_orphaned_excess_refund_as_pending(pool: PgPool) {
    let (store, chain) = controlled_refunds(pool, false);
    let order = quote(&store, airtime()).await;
    output(&store, &order, 92, 4_500_000, 2, true).await;
    store.tick().await.unwrap();
    wake(&store).await;
    tick_refunds_now(&store).await;
    let confirmed = status(&store, &order.receipt_path).await;
    assert_eq!(
        (
            confirmed.status.as_str(),
            confirmed.refunded.as_str(),
            confirmed.pending_refund.as_str()
        ),
        ("delivered", "0.5", "0")
    );
    chain.refund_orphaned.store(true, Ordering::SeqCst);
    tick_refunds_now(&store).await;
    let pending = status(&store, &order.receipt_path).await;
    assert_eq!(
        (
            pending.status.as_str(),
            pending.refunded.as_str(),
            pending.pending_refund.as_str()
        ),
        ("delivered", "0", "0.5")
    );
}
