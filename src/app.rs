use crate::{
    crypto::valid_token,
    model::{InvalidTarget, Offer, PaymentOutput, Receipt, TargetInput, canonical_refund},
    store::{Checkout, Store, StoreError},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};
use subtle::ConstantTimeEq;
use tower_http::{
    compression::CompressionLayer,
    services::{ServeDir, ServeFile},
};

#[derive(Clone)]
pub struct App {
    pub store: Store,
    pub site: Arc<Site>,
}

#[derive(Clone)]
pub struct Site {
    pub brand: String,
    pub public_origin: String,
    pub vase_origin: String,
    pub vase_web_intents: bool,
    pub vase_native_intents: bool,
    pub markups: [i32; 4],
    pub mock_key: Option<String>,
    pub asset_dir: PathBuf,
}

impl Site {
    fn markup(&self, target: &TargetInput) -> i32 {
        self.markups[target.category as usize]
    }
}

pub fn router(app: App) -> Router {
    let assets = &app.site.asset_dir;
    let mut routes = Router::new()
        .route("/api/config", get(site))
        .route("/api/health", get(health))
        .route("/api/offers", post(offers))
        .route("/api/orders", post(create))
        .route("/api/receipts/{token}", get(receipt))
        .route_service("/", ServeFile::new(assets.join("index.html")))
        .route_service("/r/{token}", ServeFile::new(assets.join("index.html")))
        .route("/manifest.webmanifest", get(manifest))
        .route_service("/sw.js", ServeFile::new(assets.join("sw.js")))
        .route_service("/icon-192.png", ServeFile::new(assets.join("icon-192.png")))
        .route_service("/icon-512.png", ServeFile::new(assets.join("icon-512.png")))
        .nest_service(
            "/assets",
            axum::routing::get_service(ServeDir::new(assets.join("assets")))
                .layer(CompressionLayer::new()),
        );
    if app.site.mock_key.is_some() {
        routes = routes.route("/api/mock/payments", post(mock_payments));
    }
    routes
        .layer(DefaultBodyLimit::max(8192))
        .layer(middleware::from_fn(privacy_headers))
        .with_state(app)
}

async fn privacy_headers(request: Request, next: Next) -> Response {
    let immutable = request.uri().path().starts_with("/assets/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if immutable {
            "public,max-age=31536000,immutable"
        } else {
            "no-store"
        }),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:;             connect-src 'self'; font-src 'self'; worker-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"),
    );
    response
}

#[derive(Serialize)]
struct PublicSite<'a> {
    brand: &'a str,
    vase_url: &'a str,
    public_origin: &'a str,
    network: &'static str,
    caip2: &'static str,
    minimum_payment: &'static str,
    address_hrp: &'static str,
    vase_web_intents: bool,
    vase_native_intents: bool,
}

async fn site(State(app): State<App>) -> Response {
    let profile = app.store.chain.profile();
    Json(PublicSite {
        brand: &app.site.brand,
        vase_url: &app.site.vase_origin,
        public_origin: &app.site.public_origin,
        network: profile.label,
        caip2: profile.caip2,
        minimum_payment: "0.546",
        address_hrp: profile.address_network.hrp(),
        vase_web_intents: app.site.vase_web_intents,
        vase_native_intents: app.site.vase_native_intents,
    })
    .into_response()
}

async fn health(State(app): State<App>) -> StatusCode {
    if sqlx::query("SELECT 1")
        .execute(&app.store.pool)
        .await
        .is_ok()
    {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

#[derive(Serialize)]
struct OfferResponse {
    country: String,
    target: String,
    options: Vec<PublicOffer>,
}

#[derive(Serialize)]
struct PublicOffer {
    id: String,
    product: String,
    supplier: String,
    coverage: Vec<String>,
    validity: Option<String>,
}

impl From<Offer> for PublicOffer {
    fn from(offer: Offer) -> Self {
        Self {
            id: offer.id,
            product: offer.label,
            supplier: offer.supplier,
            coverage: offer.coverage.into_iter().collect(),
            validity: offer.validity,
        }
    }
}

async fn offers(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<TargetInput>,
) -> Result<Json<OfferResponse>, ApiError> {
    same_origin(&headers, &app.site.public_origin)?;
    let target = input.normalize()?;
    let options = app
        .store
        .offers(&target)
        .await?
        .into_iter()
        .map(PublicOffer::from)
        .collect();
    Ok(Json(OfferResponse {
        target: target.masked(),
        country: target.country,
        options,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateOrder {
    target: TargetInput,
    offer: String,
    refund_address: String,
    idempotency_key: String,
}

async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CreateOrder>,
) -> Result<Json<Checkout>, ApiError> {
    same_origin(&headers, &app.site.public_origin)?;
    if !valid_token(&input.idempotency_key) || input.offer.len() > 120 || input.offer.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Invalid checkout request.".into(),
        ));
    }
    let markup = app.site.markup(&input.target);
    let target = input.target.normalize()?;
    let refund = canonical_refund(
        &input.refund_address,
        app.store.chain.profile().address_network,
    )?;
    Ok(Json(
        app.store
            .create(
                &input.idempotency_key,
                target,
                &input.offer,
                &refund,
                markup,
            )
            .await?,
    ))
}

async fn receipt(
    State(app): State<App>,
    Path(token): Path<String>,
) -> Result<Json<Receipt>, ApiError> {
    if !valid_token(&token) {
        return Err(StoreError::MissingReceipt.into());
    }
    Ok(Json(app.store.receipt(&token).await?))
}

#[derive(Deserialize)]
struct MockPayment {
    address: String,
    #[serde(flatten)]
    payment: PaymentOutput,
}

async fn mock_payments(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<MockPayment>,
) -> Result<StatusCode, ApiError> {
    let Some(expected) = &app.site.mock_key else {
        return Err(ApiError(StatusCode::NOT_FOUND, "Not found.".into()));
    };
    let supplied = headers
        .get("x-mock-chain-key")
        .and_then(|header| header.to_str().ok())
        .unwrap_or_default();
    if crate::crypto::hash(supplied)
        .ct_eq(&crate::crypto::hash(expected))
        .unwrap_u8()
        != 1
    {
        return Err(ApiError(StatusCode::NOT_FOUND, "Not found.".into()));
    }
    if !input.payment.valid()
        || canonical_refund(&input.address, app.store.chain.profile().address_network)?
            != input.address
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Invalid fixture output.".into(),
        ));
    }
    let mut tx = app.store.pool.begin().await.map_err(StoreError::from)?;
    let order = sqlx::query_scalar::<_, uuid::Uuid>(
        "SELECT id FROM orders WHERE payment_address=$1 FOR UPDATE",
    )
    .bind(&input.address)
    .fetch_optional(&mut *tx)
    .await
    .map_err(StoreError::from)?;
    let Some(id) = order else {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "Fixture order not found.".into(),
        ));
    };
    let changes = sqlx::query(
        "INSERT INTO mock_chain (address, txid, vout, atoms, confirmations, canonical) VALUES ($1,$2,$3,$4,$5,$6)
         ON CONFLICT (txid,vout) DO UPDATE SET confirmations=EXCLUDED.confirmations,canonical=EXCLUDED.canonical
         WHERE mock_chain.address=EXCLUDED.address AND mock_chain.atoms=EXCLUDED.atoms",
    ).bind(input.address).bind(input.payment.txid).bind(input.payment.vout).bind(input.payment.atoms)
        .bind(input.payment.confirmations).bind(input.payment.canonical).execute(&mut *tx).await.map_err(StoreError::from)?;
    if changes.rows_affected() != 1 {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Fixture outpoint already exists.".into(),
        ));
    }
    sqlx::query("UPDATE orders SET next_scan_at=clock_timestamp() WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(StoreError::from)?;
    tx.commit().await.map_err(StoreError::from)?;
    Ok(StatusCode::NO_CONTENT)
}

fn same_origin(headers: &HeaderMap, origin: &str) -> Result<(), ApiError> {
    if headers
        .get(header::ORIGIN)
        .is_some_and(|header| header.to_str().ok() != Some(origin))
        || headers
            .get("sec-fetch-site")
            .is_some_and(|value| value == "cross-site")
    {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Use the storefront to submit this request.".into(),
        ));
    }
    Ok(())
}

struct ApiError(StatusCode, String);

impl From<InvalidTarget> for ApiError {
    fn from(error: InvalidTarget) -> Self {
        Self(StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        let status = match error {
            StoreError::OfferUnavailable | StoreError::Conflict => StatusCode::CONFLICT,
            StoreError::MissingReceipt => StatusCode::NOT_FOUND,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        };
        Self(status, error.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct ErrorBody {
            error: String,
        }
        (self.0, Json(ErrorBody { error: self.1 })).into_response()
    }
}

async fn manifest(State(app): State<App>) -> Response {
    let mut data: serde_json::Value =
        serde_json::from_str(include_str!("../frontend/public/manifest.webmanifest"))
            .expect("checked manifest template");
    data["name"] = serde_json::json!(app.site.brand);
    data["short_name"] = serde_json::json!(app.site.brand);
    let mut response = Json(data).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/manifest+json"),
    );
    response
}
