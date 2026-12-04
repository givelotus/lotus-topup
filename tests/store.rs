use async_trait::async_trait;
use lotus_core::address::{Address, Network};
use lotus_topup::{
    chain::mock::MockChain,
    crypto::Keys,
    model::{Category, Delivery, Offer, Target},
    oracle::FixedOracle,
    providers::{
        Outcome, ProviderError, Providers, TopUpProvider,
        mock::{MockEsimProvider, MockGiftCardProvider, MockTopUpProvider, MockUtilityProvider},
    },
    store::{Checkout, Store, StoreError},
};
use sqlx::PgPool;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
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
