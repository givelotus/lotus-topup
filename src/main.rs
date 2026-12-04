use lotus_topup::{
    app::{App, Site, router},
    chain::{Chain, REGTEST, TESTNET, mock::MockChain, native::NativeChain},
    config::{ChainMode, Config, http_client},
    crypto::{Keys, hash},
    oracle::{ExplorerOracle, FixedOracle, PriceOracle},
    providers::Providers,
    store::Store,
};
use sqlx::postgres::PgPoolOptions;
use std::{sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    time::{MissedTickBehavior, interval},
};

#[tokio::main]
async fn main() {
    if let Err(error) = start().await {
        eprintln!("Lotus Top Up failed to start. {error}");
        std::process::exit(1);
    }
}

async fn start() -> Result<(), String> {
    let config = Config::from_env()?;
    let pool = PgPoolOptions::new()
        .max_connections(16)
        .connect(&config.database)
        .await
        .map_err(|_| "Could not connect to Postgres.")?;
    sqlx::migrate!()
        .run(&pool)
        .await
        .map_err(|_| "Could not migrate Postgres.")?;
    let http = http_client().map_err(|_| "Could not initialize the HTTP client.")?;
    let keys = Keys::new(&config.checkout_key);
    let (chain, chain_installation): (Arc<dyn Chain>, String) = match config.chain_mode {
        ChainMode::Mock => (
            Arc::new(MockChain::new(pool.clone(), keys.clone())),
            "mock-regtest".into(),
        ),
        ChainMode::Regtest | ChainMode::Testnet => {
            let profile = if config.chain_mode == ChainMode::Testnet {
                &TESTNET
            } else {
                &REGTEST
            };
            let native =
                NativeChain::from_env(pool.clone(), keys.clone(), profile, config.confirmations)
                    .await
                    .map_err(|_| format!("{} node identity verification failed.", profile.label))?;
            eprintln!(
                "{} refund reserve address {}",
                profile.label,
                native
                    .reserve_address()
                    .map_err(|_| "Unable to derive the fixture refund reserve.")?
            );
            let installation = if config.chain_mode == ChainMode::Testnet {
                profile.id.to_owned()
            } else {
                let checkpoint = std::env::var("LOTUS_REGTEST_BLOCK_ONE")
                    .map_err(|_| "Missing regtest checkpoint.")?;
                format!("native-regtest:{checkpoint}")
            };
            (Arc::new(native), installation)
        }
    };
    let key_id = hash(keys.token(b"database", b"installation"));
    sqlx::query("INSERT INTO installation (id,chain_identity,key_id) VALUES (1,$1,$2) ON CONFLICT DO NOTHING")
        .bind(&chain_installation).bind(key_id.as_slice()).execute(&pool).await
        .map_err(|_| "Could not fence the database installation.")?;
    let installed: (String, Vec<u8>) =
        sqlx::query_as("SELECT chain_identity,key_id FROM installation WHERE id=1")
            .fetch_one(&pool)
            .await
            .map_err(|_| "Could not verify the database installation.")?;
    if installed.0 != chain_installation || installed.1 != key_id {
        return Err("This database belongs to another chain fixture or checkout key.".into());
    }
    let oracle: Arc<dyn PriceOracle> = match config.usd_override {
        Some(price) => Arc::new(FixedOracle(price)),
        None => Arc::new(ExplorerOracle {
            client: http,
            url: config.price_url,
        }),
    };
    let store = Store {
        providers: Arc::new(Providers::mock(&pool)),
        pool,
        keys,
        oracle,
        chain,
        confirmations: config.confirmations,
    };
    let state = App {
        store: store.clone(),
        site: Arc::new(Site {
            brand: config.brand,
            public_origin: config.public_origin.origin().ascii_serialization(),
            vase_origin: config.vase_origin.origin().ascii_serialization(),
            vase_web_intents: config.vase_web_intents,
            vase_native_intents: config.vase_native_intents,
            markups: config.markup,
            mock_key: config.mock_key,
            asset_dir: config.asset_dir,
        }),
    };
    tokio::spawn(async move {
        let mut interval = interval(Duration::from_secs(1));
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            // The generic message deliberately excludes order labels, reference IDs and transport URLs.
            if store.tick().await.is_err() {
                eprintln!("Background processing temporarily failed. It will retry.");
            }
        }
    });
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .map_err(|_| "Could not bind the storefront port.")?;
    println!("Lotus Top Up serving port {}.", config.port);
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|_| "The storefront listener stopped.".to_owned())
}
