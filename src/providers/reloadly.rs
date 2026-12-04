use super::{Outcome, ProviderError, TopUpProvider};
use crate::{
    model::{Category, Delivery, Offer, Target},
    oracle::positive_decimal,
};
use async_trait::async_trait;
use reqwest::{Client, Method};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tokio::{
    sync::Mutex,
    time::{Duration, Instant},
};
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
pub enum Product {
    Airtime,
    Utility,
    GiftCard,
}

impl Product {
    fn category(self) -> Category {
        match self {
            Self::Airtime => Category::Airtime,
            Self::Utility => Category::Utility,
            Self::GiftCard => Category::Giftcard,
        }
    }

    fn media_type(self) -> &'static str {
        match self {
            Self::Airtime => "application/com.reloadly.topups-v1+json",
            Self::Utility => "application/com.reloadly.utilities-v1+json",
            Self::GiftCard => "application/com.reloadly.giftcards-v1+json",
        }
    }

    pub fn origin(self) -> &'static str {
        match self {
            Self::Airtime => "https://topups.reloadly.com/",
            Self::Utility => "https://utilities.reloadly.com/",
            Self::GiftCard => "https://giftcards.reloadly.com/",
        }
    }
}

/// An operator-qualified, fixed-denomination SKU. A utility must have e.g. a signed
/// provider contract plus wire evidence for both no-debt verification and token retrieval.
#[derive(Clone)]
pub struct QualifiedSku {
    pub id: u64,
    pub country: String,
    pub brand: String,
    pub label: String,
    pub denomination_usd: String,
    pub cost_usd: String,
    pub utility_verify_path: Option<String>,
    pub utility_token_field: Option<String>,
    /// The operator has verified closed-loop redemption and a single code with no separate PIN.
    pub gift_code_only: bool,
}

pub struct ReloadlyProvider {
    client: Client,
    product: Product,
    api: Url,
    auth: Url,
    client_id: String,
    client_secret: Zeroizing<String>,
    token: Mutex<Option<(Zeroizing<String>, Instant)>>,
    merchant_name: String,
    qualified: Vec<QualifiedSku>,
}

impl ReloadlyProvider {
    pub fn new(
        client: Client,
        product: Product,
        client_id: String,
        client_secret: String,
        merchant_name: String,
        qualified: Vec<QualifiedSku>,
    ) -> Self {
        Self {
            client,
            product,
            api: Url::parse(product.origin()).expect("Reloadly origin"),
            auth: Url::parse("https://auth.reloadly.com/oauth/token").expect("Reloadly auth"),
            client_id,
            client_secret: Zeroizing::new(client_secret),
            token: Mutex::new(None),
            merchant_name,
            qualified,
        }
    }

    async fn token(&self) -> Result<Zeroizing<String>, ProviderError> {
        let mut cache = self.token.lock().await;
        if let Some((token, expires)) = &*cache
            && *expires > Instant::now()
        {
            return Ok(token.clone());
        }
        let body: Value = self
            .client
            .post(self.auth.clone())
            .json(&json!({
                "client_id": self.client_id,
                "client_secret": self.client_secret.as_str(),
                "grant_type": "client_credentials",
                "audience": self.api.origin().ascii_serialization(),
            }))
            .send()
            .await
            .map_err(|_| ProviderError)?
            .error_for_status()
            .map_err(|_| ProviderError)?
            .json()
            .await
            .map_err(|_| ProviderError)?;
        let token = Zeroizing::new(
            body.get("access_token")
                .and_then(Value::as_str)
                .filter(|token| !token.is_empty() && token.len() <= 8192)
                .ok_or(ProviderError)?
                .to_owned(),
        );
        let seconds = body
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(300)
            .clamp(60, 86400);
        *cache = Some((
            token.clone(),
            Instant::now() + Duration::from_secs(seconds - 30),
        ));
        Ok(token)
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        json: Option<Value>,
    ) -> Result<Value, ProviderError> {
        let url = self.api.join(path).map_err(|_| ProviderError)?;
        if url.origin() != self.api.origin() {
            return Err(ProviderError);
        }
        let token = self.token().await?;
        let mut req = self
            .client
            .request(method, url)
            .header("accept", self.product.media_type())
            .bearer_auth(token.as_str());
        if let Some(json) = json {
            req = req.json(&json);
        }
        let response = req.send().await.map_err(|_| ProviderError)?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            self.token.lock().await.take();
        }
        response
            .error_for_status()
            .map_err(|_| ProviderError)?
            .json()
            .await
            .map_err(|_| ProviderError)
    }

    fn qualified_offer(&self, target: &Target, sku: &QualifiedSku) -> Option<Offer> {
        if target.country != sku.country
            || self.product.category() != target.category
            || (matches!(self.product, Product::GiftCard) && !sku.gift_code_only)
            || positive_decimal(&sku.cost_usd).is_err()
            || positive_decimal(&sku.denomination_usd).is_err()
        {
            return None;
        }
        Some(Offer {
            id: format!("{}-{}-{}", target.category, sku.id, sku.denomination_usd),
            category: target.category,
            provider: "reloadly".into(),
            label: sku.label.clone(),
            supplier: sku.brand.clone(),
            usd: sku.cost_usd.clone(),
            coverage: BTreeSet::from([sku.country.clone()]),
            validity: None,
            sku: sku.id.to_string(),
            denomination: sku.denomination_usd.clone(),
            currency: "USD".into(),
        })
    }

    fn sku(&self, target: &Target, offer: &Offer) -> Option<&QualifiedSku> {
        self.qualified
            .iter()
            .find(|sku| self.qualified_offer(target, sku).as_ref() == Some(offer))
    }

    async fn current_selection(
        &self,
        target: &Target,
        sku: &QualifiedSku,
    ) -> Result<bool, ProviderError> {
        match self.product {
            Product::Airtime => {
                let Some(phone) = national_number(target) else {
                    return Ok(false);
                };
                let detected = self.request(Method::GET,
                    &format!("operators/auto-detect/phone/{phone}/countries/{}?includeBundles=true&includeData=true", target.country), None).await?;
                Ok(detected.get("operatorId").and_then(number) == Some(sku.id)
                    && detected.pointer("/country/isoName").and_then(Value::as_str)
                        == Some(&target.country)
                    && detected.get("senderCurrencyCode").and_then(Value::as_str) == Some("USD")
                    && detected
                        .get("fixedAmounts")
                        .and_then(Value::as_array)
                        .is_some_and(|prices| {
                            prices.iter().filter_map(amount).any(|price| {
                                positive_decimal(&price).ok()
                                    == positive_decimal(&sku.denomination_usd).ok()
                            })
                        }))
            }
            Product::GiftCard => {
                if !sku.gift_code_only {
                    return Ok(false);
                }
                let product = self
                    .request(Method::GET, &format!("products/{}", sku.id), None)
                    .await?;
                Ok(product.get("productId").and_then(number) == Some(sku.id)
                    && ["pinRequired", "redemptionPinRequired", "requiresPin"]
                        .iter()
                        .all(|key| {
                            product
                                .get(*key)
                                .is_none_or(|value| value.as_bool() == Some(false))
                        })
                    && product
                        .get("productAdditionalRequirements")
                        .is_none_or(|value| {
                            value.is_null()
                                || value.as_object().is_some_and(|requirements| {
                                    requirements.is_empty()
                                        || requirements.values().all(|field| {
                                            field.is_null() || field.as_bool() == Some(false)
                                        })
                                })
                        })
                    && product.pointer("/country/isoName").and_then(Value::as_str)
                        == Some(&target.country)
                    && product.get("senderCurrencyCode").and_then(Value::as_str) == Some("USD")
                    && product.get("recipientCurrencyCode").and_then(Value::as_str) == Some("USD")
                    && product
                        .get("fixedRecipientDenominations")
                        .and_then(Value::as_array)
                        .is_some_and(|prices| {
                            prices.iter().filter_map(amount).any(|price| {
                                positive_decimal(&price).ok()
                                    == positive_decimal(&sku.denomination_usd).ok()
                            })
                        }))
            }
            Product::Utility => {
                let (Some(account), Some(verify), Some(_)) = (
                    &target.account,
                    &sku.utility_verify_path,
                    &sku.utility_token_field,
                ) else {
                    return Ok(false);
                };
                let biller = self
                    .request(Method::GET, &format!("billers/{}", sku.id), None)
                    .await?;
                if biller.get("serviceType").and_then(Value::as_str) != Some("PREPAID")
                    || biller.get("countryCode").and_then(Value::as_str) != Some(&target.country)
                {
                    return Ok(false);
                }
                let verified = self
                    .request(
                        Method::POST,
                        verify,
                        Some(json!({
                            "billerId": sku.id, "subscriberAccountNumber": account,
                        })),
                    )
                    .await?;
                Ok(
                    verified.get("verified").and_then(Value::as_bool) == Some(true)
                        && verified.get("prepaid").and_then(Value::as_bool) == Some(true)
                        && verified.get("collectsArrears").and_then(Value::as_bool) == Some(false),
                )
            }
        }
    }

    fn outcome(&self, record: Value, sku: &QualifiedSku) -> Outcome {
        let Some(reference) = record.get("transactionId").and_then(reference) else {
            return Outcome::Unknown;
        };
        let status = record
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match status {
            "REFUNDED" | "REVERSED" => Outcome::Refused,
            "SUCCESSFUL" | "SUCCESS" => {
                let delivery = match self.product {
                    Product::Airtime => Some(Delivery::Airtime),
                    Product::Utility => sku
                        .utility_token_field
                        .as_ref()
                        .and_then(|field| record.pointer(field))
                        .and_then(Value::as_str)
                        .map(|token| Delivery::Utility {
                            token: token.into(),
                        }),
                    Product::GiftCard => None,
                };
                if let Some(delivery) = delivery {
                    Outcome::Delivered {
                        reference,
                        delivery,
                    }
                } else {
                    Outcome::Pending {
                        reference,
                        artifact_pending: true,
                    }
                }
            }
            _ => Outcome::Pending {
                reference,
                artifact_pending: false,
            },
        }
    }

    fn body(
        &self,
        order: Uuid,
        target: &Target,
        sku: &QualifiedSku,
    ) -> Option<(&'static str, Value)> {
        let price: Value = serde_json::from_str(&sku.denomination_usd).ok()?;
        if !price.is_number() {
            return None;
        }
        Some(match self.product {
            Product::Airtime => (
                "topups-async",
                json!({
                    "operatorId": sku.id, "amount": price, "useLocalAmount": false, "customIdentifier": order,
                    "recipientPhone": {"countryCode": target.country, "number": national_number(target)?},
                }),
            ),
            Product::Utility => (
                "pay",
                json!({
                    "billerId": sku.id, "amount": price, "subscriberAccountNumber": target.account.as_ref()?,
                    "useLocalAmount": false, "referenceId": order,
                }),
            ),
            Product::GiftCard => (
                "orders",
                json!({
                    "productId": sku.id, "quantity": 1, "unitPrice": price, "customIdentifier": order,
                    "preOrder": false, "senderName": self.merchant_name,
                }),
            ),
        })
    }
}

fn amount(value: &Value) -> Option<String> {
    match value {
        Value::Number(value) => Some(value.to_string()),
        Value::String(value) => Some(value.clone()),
        _ => None,
    }
}

fn reference(value: &Value) -> Option<String> {
    let reference = amount(value)?;
    (!reference.is_empty()
        && reference.len() <= 64
        && reference
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)))
    .then_some(reference)
}

fn number(value: &Value) -> Option<u64> {
    amount(value)?.parse().ok()
}

fn national_number(target: &Target) -> Option<String> {
    let phone = phonenumber::parse(None, target.account.as_ref()?).ok()?;
    Some(phone.national().to_string())
}

#[async_trait]
impl TopUpProvider for ReloadlyProvider {
    async fn offers(&self, target: &Target) -> Result<Vec<Offer>, ProviderError> {
        let mut offers = Vec::new();
        for sku in &self.qualified {
            if let Some(offer) = self.qualified_offer(target, sku)
                && offer.permits(target)
                && self.current_selection(target, sku).await?
            {
                offers.push(offer);
            }
        }
        Ok(offers)
    }

    async fn submit(&self, order: Uuid, target: &Target, offer: &Offer) -> Outcome {
        let Some(sku) = self.sku(target, offer) else {
            return Outcome::Refused;
        };
        if !offer.permits(target) {
            return Outcome::Refused;
        }
        let Some((path, body)) = self.body(order, target, sku) else {
            return Outcome::Refused;
        };
        match self.request(Method::POST, path, Some(body)).await {
            Ok(record) => self.outcome(record, sku),
            Err(_) => Outcome::Unknown,
        }
    }

    async fn reconcile(
        &self,
        order: Uuid,
        target: &Target,
        offer: &Offer,
        reference: Option<&str>,
    ) -> Outcome {
        let Some(sku) = self.sku(target, offer) else {
            return Outcome::Unknown;
        };
        let (path, field) = match self.product {
            Product::Airtime => ("topups/reports/transactions", "customIdentifier"),
            Product::Utility => ("transactions", "referenceId"),
            Product::GiftCard => ("reports/transactions", "customIdentifier"),
        };
        let order = order.to_string();
        let records = if let Some(reference) = reference {
            let path = format!("{path}/{reference}");
            self.request(Method::GET, &path, None)
                .await
                .ok()
                .filter(|value| value.get(field).and_then(Value::as_str) == Some(order.as_str()))
        } else {
            let path = format!("{path}?{field}={order}&page=1&size=10");
            self.request(Method::GET, &path, None)
                .await
                .ok()
                .and_then(|response| {
                    let mut matching = response
                        .get("content")
                        .and_then(Value::as_array)?
                        .iter()
                        .filter(|value| {
                            value.get(field).and_then(Value::as_str) == Some(order.as_str())
                        });
                    let only = matching.next()?;
                    matching.next().is_none().then(|| only.clone())
                })
        };
        match records {
            Some(record) => self.outcome(record, sku),
            None => Outcome::Unknown,
        }
    }

    async fn artifact(
        &self,
        order: Uuid,
        target: &Target,
        offer: &Offer,
        transfer: &str,
    ) -> Outcome {
        if !matches!(self.product, Product::GiftCard) {
            return self.reconcile(order, target, offer, Some(transfer)).await;
        }
        if self.sku(target, offer).is_none() {
            return Outcome::Unknown;
        }
        let Some(reference) = reference(&Value::String(transfer.into())) else {
            return Outcome::Unknown;
        };
        let codes = self
            .request(
                Method::GET,
                &format!("orders/transactions/{reference}/cards"),
                None,
            )
            .await;
        let delivery = codes.ok().and_then(|value| {
            let [entry] = value.as_array()?.as_slice() else {
                return None;
            };
            if ["pin", "pinCode", "cardPin", "securityCode"]
                .iter()
                .any(|key| {
                    entry
                        .get(*key)
                        .is_some_and(|value| !value.is_null() && value.as_str() != Some(""))
                })
            {
                return None;
            }
            let code = entry
                .get("cardNumber")
                .or_else(|| entry.get("code"))?
                .as_str()?;
            Some(Delivery::Giftcard { code: code.into() })
        });
        match delivery {
            Some(delivery) => Outcome::Delivered {
                reference,
                delivery,
            },
            None => Outcome::Pending {
                reference,
                artifact_pending: true,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, StatusCode},
        routing::{get, post},
    };
    use std::sync::{Arc, Mutex};

    struct Fixture {
        requests: Mutex<Vec<Value>>,
        artifact_reads: std::sync::atomic::AtomicUsize,
        requires_pin: std::sync::atomic::AtomicBool,
        order: Uuid,
    }

    #[tokio::test]
    async fn gift_purchase_and_code_retrieval_are_distinct_requests() {
        let capture = Arc::new(Fixture {
            requests: Mutex::new(Vec::new()),
            artifact_reads: std::sync::atomic::AtomicUsize::new(0),
            requires_pin: std::sync::atomic::AtomicBool::new(false),
            order: Uuid::new_v4(),
        });
        let app = Router::new()
            .route("/oauth/token", post(|| async { Json(json!({"access_token":"fixture-token", "expires_in":3600})) }))
            .route("/products/55", get(|State(state): State<Arc<Fixture>>| async move {
                Json(json!({
                    "productId":55, "country":{"isoName":"US"}, "senderCurrencyCode":"USD",
                    "recipientCurrencyCode":"USD", "fixedRecipientDenominations":[10],
                    "pinRequired":state.requires_pin.load(std::sync::atomic::Ordering::SeqCst)
                }))
            }))
            .route("/orders", post(|State(state): State<Arc<Fixture>>, headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(headers["authorization"], "Bearer fixture-token");
                state.requests.lock().unwrap().push(body);
                Json(json!({"transactionId":22, "status":"SUCCESSFUL", "customIdentifier":state.order}))
            }))
            .route("/orders/transactions/22/cards", get(|State(state): State<Arc<Fixture>>| async move {
                state.artifact_reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                (StatusCode::OK, Json(json!([{"cardNumber":"SIMULATED-CODE"}])))
            }))
            .with_state(capture.clone());
        let incoming = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", incoming.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(incoming, app).await.unwrap() });
        let sdk = crate::config::http_client().unwrap();
        let sku = QualifiedSku {
            id: 55,
            country: "US".into(),
            brand: "Fixture store".into(),
            label: "$10 gift card".into(),
            denomination_usd: "10".into(),
            cost_usd: "9.75".into(),
            utility_verify_path: None,
            utility_token_field: None,
            gift_code_only: true,
        };
        let mut provider = ReloadlyProvider::new(
            sdk,
            Product::GiftCard,
            "fixture-id".into(),
            "fixture-secret".into(),
            "Top Up".into(),
            vec![sku],
        );
        provider.api = Url::parse(&base).unwrap();
        provider.auth = provider.api.join("/oauth/token").unwrap();
        let target = Target {
            category: Category::Giftcard,
            country: "US".into(),
            account: None,
        };
        let offer = provider.offers(&target).await.unwrap().remove(0);
        assert_eq!(offer.usd, "9.75");
        let issuance = provider.submit(capture.order, &target, &offer).await;
        assert!(
            matches!(issuance, Outcome::Pending { ref reference, artifact_pending: true } if reference == "22")
        );
        assert_eq!(
            capture
                .artifact_reads
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        let artifact = provider
            .artifact(capture.order, &target, &offer, "22")
            .await;
        assert!(
            matches!(artifact, Outcome::Delivered { delivery: Delivery::Giftcard { code }, .. } if code == "SIMULATED-CODE")
        );
        assert_eq!(
            capture
                .artifact_reads
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        capture
            .requires_pin
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(provider.offers(&target).await.unwrap().is_empty());
        provider.qualified[0].gift_code_only = false;
        assert!(
            provider
                .qualified_offer(&target, &provider.qualified[0])
                .is_none()
        );
        let calls = capture.requests.lock().unwrap();
        assert_eq!(
            calls.as_slice(),
            &[json!({
                "productId": 55,"quantity": 1,"unitPrice": 10,"customIdentifier": capture.order,
                "preOrder": false,"senderName": "Top Up"
            })]
        );
        server.abort();
    }

    #[tokio::test]
    async fn unverified_utility_skus_never_call_the_vendor_or_offer_checkout() {
        let sku = QualifiedSku {
            id: 55,
            country: "KE".into(),
            brand: "Fixture biller".into(),
            label: "Meter token".into(),
            denomination_usd: "10".into(),
            cost_usd: "10".into(),
            utility_verify_path: None,
            utility_token_field: None,
            gift_code_only: false,
        };
        let sdk = crate::config::http_client().unwrap();
        let provider = ReloadlyProvider::new(
            sdk,
            Product::Utility,
            "fixture-id".into(),
            "fixture-secret".into(),
            "Top Up".into(),
            vec![sku],
        );
        let target = Target {
            category: Category::Utility,
            country: "KE".into(),
            account: Some("12345".into()),
        };
        assert!(provider.offers(&target).await.unwrap().is_empty());
    }
}
