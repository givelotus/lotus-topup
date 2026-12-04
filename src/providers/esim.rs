use super::{EsimProvider, Outcome, ProviderError, TopUpProvider};
use crate::model::{Category, Delivery, Offer, Target, country};
use async_trait::async_trait;
use chrono::Utc;
use hmac::{Hmac, Mac};
use reqwest::Client;
use serde_json::{Value, json};
use sha2::Sha256;
use std::collections::BTreeSet;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

pub struct EsimAccessProvider {
    client: Client,
    origin: Url,
    access: Zeroizing<String>,
    secret: Zeroizing<String>,
}

impl EsimAccessProvider {
    pub fn new(client: Client, access: String, secret: String) -> Self {
        Self {
            client,
            origin: Url::parse("https://api.esimaccess.com/api/v1/open/")
                .expect("eSIM Access origin"),
            access: Zeroizing::new(access),
            secret: Zeroizing::new(secret),
        }
    }

    async fn post(&self, route: &str, body: Value) -> Result<Value, ProviderError> {
        let url = self.origin.join(route).map_err(|_| ProviderError)?;
        if url.origin() != self.origin.origin() {
            return Err(ProviderError);
        }
        let body = serde_json::to_string(&body).map_err(|_| ProviderError)?;
        let timestamp = Utc::now().timestamp_millis().to_string();
        let request_id = Uuid::new_v4().to_string();
        let mut mac =
            Hmac::<Sha256>::new_from_slice(self.secret.as_bytes()).map_err(|_| ProviderError)?;
        for part in [&timestamp, &request_id, self.access.as_str(), &body] {
            mac.update(part.as_bytes());
        }
        let signature = hex::encode(mac.finalize().into_bytes());
        self.client
            .post(url)
            .header("RT-Timestamp", timestamp)
            .header("RT-RequestID", request_id)
            .header("RT-AccessCode", self.access.as_str())
            .header("RT-Signature", signature)
            .header("RT-AuthType", "KEY_PAIR")
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|_| ProviderError)?
            .error_for_status()
            .map_err(|_| ProviderError)?
            .json()
            .await
            .map_err(|_| ProviderError)
    }

    async fn place_order(
        &self,
        order: Uuid,
        target: &Target,
        offer: &Offer,
        recovery: bool,
    ) -> Outcome {
        let Ok(price) = offer.denomination.parse::<u64>() else {
            return if recovery {
                Outcome::Unknown
            } else {
                Outcome::Refused
            };
        };
        if offer.provider != "esim_access" || !offer.permits(target) || price == 0 {
            return if recovery {
                Outcome::Unknown
            } else {
                Outcome::Refused
            };
        }
        let result = self
            .post(
                "esim/order",
                json!({
                    "transactionId": order, "amount": price,
                    "packageInfoList": [{"packageCode": offer.sku, "count": 1, "price": price}],
                }),
            )
            .await;
        let Ok(record) = result else {
            return Outcome::Unknown;
        };
        if record.get("success").and_then(Value::as_bool) == Some(false)
            && matches!(
                record.get("errorCode").and_then(Value::as_str),
                Some("200005" | "200006")
            )
        {
            return if recovery {
                Outcome::Unknown
            } else {
                Outcome::Refused
            };
        }
        if record.get("success").and_then(Value::as_bool) != Some(true) {
            return Outcome::Unknown;
        }
        if record
            .pointer("/obj/transactionId")
            .is_some_and(|value| value.as_str() != Some(order.to_string().as_str()))
        {
            return Outcome::Unknown;
        }
        let order_ref = record
            .pointer("/obj/orderNo")
            .and_then(Value::as_str)
            .and_then(reference);
        match order_ref {
            Some(reference) => Outcome::Pending {
                reference,
                artifact_pending: true,
            },
            None => Outcome::Unknown,
        }
    }

    async fn check_order(&self, reference: String) -> Outcome {
        let record = self
            .post(
                "esim/query",
                json!({
                    "orderNo": reference, "pager": {"pageNum": 1, "pageSize": 20},
                }),
            )
            .await;
        let delivery = record
            .ok()
            .and_then(|value| activation_for_order(&value, &reference));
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

fn activation_for_order(value: &Value, order: &str) -> Option<Delivery> {
    if value.get("success")?.as_bool() != Some(true) {
        return None;
    }
    let [entry] = value.pointer("/obj/esimList")?.as_array()?.as_slice() else {
        return None;
    };
    if entry.get("orderNo")?.as_str()? != order {
        return None;
    }
    let lpa = entry.get("ac")?.as_str()?;
    Some(Delivery::Esim { lpa: lpa.into() })
}

fn package(target: &Target, record: &Value) -> Option<Offer> {
    if record.get("currencyCode")?.as_str()? != "USD" || target.category != Category::Esim {
        return None;
    }
    let mut coverage = BTreeSet::new();
    for iso in record.get("location")?.as_str()?.split(',') {
        coverage.insert(country(iso).ok()?);
    }
    let raw_price = record.get("price")?.as_u64()?;
    if !coverage.contains(&target.country) || raw_price == 0 || raw_price > 10_000_000_000 {
        return None;
    }
    let sku = reference(record.get("packageCode")?.as_str()?)?;
    let label = record.get("name")?.as_str()?;
    let days = record.get("duration")?.as_u64()?;
    if !(1..=365).contains(&days)
        || record.get("durationUnit")?.as_str()? != "DAY"
        || label.chars().count() > 100
        || label.chars().any(char::is_control)
    {
        return None;
    }
    Some(Offer {
        id: format!("esim-{sku}"),
        category: Category::Esim,
        provider: "esim_access".into(),
        label: label.into(),
        supplier: "eSIM Access".into(),
        usd: format!("{}.{:04}", raw_price / 10_000, raw_price % 10_000),
        coverage,
        validity: Some(format!("{days} days")),
        sku,
        denomination: raw_price.to_string(),
        currency: "USD".into(),
    })
}

fn reference(raw: &str) -> Option<String> {
    (!raw.is_empty()
        && raw.len() <= 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)))
    .then(|| raw.to_owned())
}

#[cfg(test)]
#[test]
fn activation_must_belong_to_the_requested_order() {
    let response = json!({
        "success": true,
        "obj": {
            "esimList": [{"orderNo": "test1", "ac": "LPA:1$esim.example$fixture"}]
        }
    });
    assert!(activation_for_order(&response, "test2").is_none());
    assert!(matches!(
        activation_for_order(&response, "test1"),
        Some(Delivery::Esim { lpa }) if lpa == "LPA:1$esim.example$fixture"
    ));
}

#[async_trait]
impl TopUpProvider for EsimAccessProvider {
    async fn offers(&self, target: &Target) -> Result<Vec<Offer>, ProviderError> {
        if country(&target.country).is_err() || target.category != Category::Esim {
            return Ok(vec![]);
        }
        let records = self
            .post(
                "package/list",
                json!({
                    "locationCode": target.country, "type": "BASE", "dataType": "1",
                }),
            )
            .await?;
        if records.get("success").and_then(Value::as_bool) != Some(true) {
            return Err(ProviderError);
        }
        let records = records
            .pointer("/obj/packageList")
            .and_then(Value::as_array)
            .ok_or(ProviderError)?;
        Ok(records
            .iter()
            .filter_map(|record| package(target, record))
            .collect())
    }

    async fn submit(&self, order: Uuid, target: &Target, offer: &Offer) -> Outcome {
        self.place_order(order, target, offer, false).await
    }

    fn supports_submission_replay(&self) -> bool {
        true
    }

    async fn recover_submission(&self, order: Uuid, target: &Target, offer: &Offer) -> Outcome {
        // eSIM Access Order Profiles treats the same transactionId as the same request.
        // The outbox bounds replays and the committed SKU, quantity and price are immutable.
        self.place_order(order, target, offer, true).await
    }

    async fn reconcile(
        &self,
        _order: Uuid,
        _target: &Target,
        _offer: &Offer,
        transfer: Option<&str>,
    ) -> Outcome {
        match transfer.and_then(reference) {
            Some(reference) => Outcome::Pending {
                reference,
                artifact_pending: true,
            },
            None => Outcome::Unknown,
        }
    }

    async fn artifact(
        &self,
        _order: Uuid,
        _target: &Target,
        _offer: &Offer,
        transfer: &str,
    ) -> Outcome {
        match reference(transfer) {
            Some(reference) => self.check_order(reference).await,
            None => Outcome::Unknown,
        }
    }
}

impl EsimProvider for EsimAccessProvider {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regional_esim_coverage_must_be_explicit_and_every_market_allowed() {
        let target = Target {
            category: Category::Esim,
            country: "KE".into(),
            account: None,
        };
        let mut record = json!({
            "location":"KE,TZ", "currencyCode":"USD", "packageCode":"XK-12",
            "name":"East Africa data", "duration":7, "durationUnit":"DAY", "price":15900,
        });
        let valid = package(&target, &record).unwrap();
        assert_eq!(valid.usd, "1.5900");
        assert_eq!(valid.coverage.len(), 2);
        for blocked in ["KE,SY", "KE,IR", "KE,CU", "KE,KP", "ZA,JP", "KE,Global"] {
            record["location"] = json!(blocked);
            assert!(package(&target, &record).is_none());
        }
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;
    use axum::{
        Json, Router, extract::State, http::StatusCode, response::IntoResponse, routing::post,
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    #[derive(Default)]
    struct Fixture {
        orders: Mutex<Vec<Value>>,
        artifact_reads: AtomicUsize,
    }

    #[tokio::test]
    async fn lost_reply_replays_the_same_order_once_and_defers_artifact_read() {
        let fixture = Arc::new(Fixture::default());
        let app = Router::new()
            .route("/api/v1/open/esim/order", post(|State(fixture): State<Arc<Fixture>>, Json(body): Json<Value>| async move {
                let mut orders = fixture.orders.lock().unwrap();
                orders.push(body.clone());
                if orders.len() == 1 {
                    // Accepted at the vendor, but its successful response body was lost.
                    return (StatusCode::OK, "").into_response();
                }
                assert_eq!(orders[0], body);
                Json(json!({"success":true,"obj":{"orderNo":"accepted-42","transactionId":body["transactionId"]}})).into_response()
            }))
            .route("/api/v1/open/esim/query", post(|State(fixture): State<Arc<Fixture>>, Json(body): Json<Value>| async move {
                assert_eq!(body["orderNo"], "accepted-42");
                fixture.artifact_reads.fetch_add(1, Ordering::SeqCst);
                Json(json!({"success":true,"obj":{"esimList":[{"orderNo":"accepted-42","ac":"LPA:1$fixture.example.test$CODE-42"}]}}))
            }))
            .with_state(fixture.clone());
        let incoming = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/api/v1/open/", incoming.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(incoming, app).await.unwrap() });
        let mut adapter = EsimAccessProvider::new(
            crate::config::http_client().unwrap(),
            "fixture-id".into(),
            "fixture-secret".into(),
        );
        adapter.origin = Url::parse(&origin).unwrap();
        let target = Target {
            category: Category::Esim,
            country: "KE".into(),
            account: None,
        };
        let offer = package(
            &target,
            &json!({
                "location":"KE", "currencyCode":"USD", "packageCode":"XK-12",
                "name":"East Africa data", "duration":7, "durationUnit":"DAY", "price":15900,
            }),
        )
        .unwrap();
        let id = Uuid::new_v4();
        assert!(matches!(
            adapter.submit(id, &target, &offer).await,
            Outcome::Unknown
        ));
        assert!(matches!(
            adapter.reconcile(id, &target, &offer, None).await,
            Outcome::Unknown
        ));
        let calls = fixture.orders.lock().unwrap().len();
        assert_eq!(calls, 1);
        assert!(
            matches!(adapter.recover_submission(id, &target, &offer).await,
            Outcome::Pending { reference, artifact_pending: true } if reference == "accepted-42")
        );
        assert_eq!(fixture.artifact_reads.load(Ordering::SeqCst), 0);
        assert!(
            matches!(adapter.artifact(id, &target, &offer, "accepted-42").await,
            Outcome::Delivered { delivery: Delivery::Esim { lpa }, .. } if lpa == "LPA:1$fixture.example.test$CODE-42")
        );
        assert_eq!(fixture.orders.lock().unwrap().len(), 2);
        assert_eq!(fixture.artifact_reads.load(Ordering::SeqCst), 1);
        server.abort();
    }
}
