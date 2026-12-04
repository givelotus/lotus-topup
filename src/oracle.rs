use crate::model::MAX_ATOMS;
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use url::Url;

#[derive(Debug, Error)]
pub enum OracleError {
    #[error("XPI pricing is temporarily unavailable. Try again shortly.")]
    Unavailable,
    #[error("This purchase cannot be priced in XPI.")]
    InvalidQuote,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Price {
    pub usd_per_xpi: String,
    pub source: String,
    pub snapshot: Option<Value>,
}

#[async_trait]
pub trait PriceOracle: Send + Sync {
    async fn price(&self) -> Result<Price, OracleError>;
}

pub struct ExplorerOracle {
    pub client: Client,
    pub url: Url,
}

#[async_trait]
impl PriceOracle for ExplorerOracle {
    async fn price(&self) -> Result<Price, OracleError> {
        let mut response = self
            .client
            .get(self.url.clone())
            .send()
            .await
            .map_err(|_| OracleError::Unavailable)?;
        if !response.status().is_success() {
            return Err(OracleError::Unavailable);
        }
        if response.content_length().is_some_and(|len| len > 128_000) {
            return Err(OracleError::Unavailable);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| OracleError::Unavailable)?
        {
            if body.len().saturating_add(chunk.len()) > 128_000 {
                return Err(OracleError::Unavailable);
            }
            body.extend_from_slice(&chunk);
        }
        read_price(&body)
    }
}

fn read_price(body: &[u8]) -> Result<Price, OracleError> {
    let body: Value = serde_json::from_slice(body).map_err(|_| OracleError::Unavailable)?;
    if body.get("api_version").and_then(Value::as_str) != Some("1") || body.get("error").is_some() {
        return Err(OracleError::Unavailable);
    }
    let value = body
        .pointer("/data/usd_per_xpi")
        .and_then(Value::as_str)
        .ok_or(OracleError::Unavailable)?;
    positive_decimal(value).map_err(|_| OracleError::Unavailable)?;
    Ok(Price {
        usd_per_xpi: value.to_owned(),
        source: "explorer_energy_reference".into(),
        snapshot: body.get("snapshot").cloned(),
    })
}

pub struct FixedOracle(pub String);

#[async_trait]
impl PriceOracle for FixedOracle {
    async fn price(&self) -> Result<Price, OracleError> {
        positive_decimal(&self.0)?;
        Ok(Price {
            usd_per_xpi: self.0.clone(),
            source: "override".into(),
            snapshot: None,
        })
    }
}

/// Exact positive decimal, normalized internally to eight fractional places.
pub fn positive_decimal(raw: &str) -> Result<u128, OracleError> {
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    if whole.is_empty()
        || whole.len() > 10
        || fraction.len() > 8
        || (raw.contains('.') && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return Err(OracleError::InvalidQuote);
    }
    let whole = whole
        .parse::<u128>()
        .map_err(|_| OracleError::InvalidQuote)?;
    let decimal = if fraction.is_empty() {
        0
    } else {
        fraction
            .parse::<u128>()
            .map_err(|_| OracleError::InvalidQuote)?
            * 10_u128.pow(8 - fraction.len() as u32)
    };
    let units = whole * 100_000_000 + decimal;
    if units == 0 {
        Err(OracleError::InvalidQuote)
    } else {
        Ok(units)
    }
}

pub fn quote_atoms(usd: &str, usd_per_xpi: &str, markup_bps: i32) -> Result<i64, OracleError> {
    if !(0..=10_000).contains(&markup_bps) {
        return Err(OracleError::InvalidQuote);
    }
    let cost = positive_decimal(usd)?;
    let rate = positive_decimal(usd_per_xpi)?;
    let atoms = (cost * ((10_000 + markup_bps) as u128) * 1_000_000).div_ceil(rate * 10_000);
    i64::try_from(atoms)
        .ok()
        .filter(|atoms| (1..=MAX_ATOMS).contains(atoms))
        .ok_or(OracleError::InvalidQuote)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_up_once_and_applies_numeric_markup() {
        assert_eq!(quote_atoms("2.00", "0.25", 2500).unwrap(), 10_000_000);
        assert_eq!(quote_atoms("1", "3", 0).unwrap(), 333_334);
        assert_eq!(quote_atoms("0.00000001", "99999", 0).unwrap(), 1);
        assert!(quote_atoms("9999999999", "0.00000001", 10000).is_err());
        for bad in ["-1", "0", "", "1.", ".1", "1e3", "NaN", "0.000000001"] {
            assert!(positive_decimal(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn insists_on_exact_explorer_envelope_and_positive_string() {
        assert_eq!(
            read_price(br#"{"api_version":"1","data":{"usd_per_xpi":"0.01230000"}}"#)
                .unwrap()
                .usd_per_xpi,
            "0.01230000"
        );
        for bad in [
            br#"{"api_version":"1","error":{"code":"index_unavailable"}}"#.as_slice(),
            br#"{"api_version":"1","data":{"usd_per_xpi":0.01}}"#,
            br#"{"api_version":"1","data":{"usd_per_xpi":null}}"#,
            br#"{"api_version":"1","data":{"usd_per_xpi":"0"}}"#,
            br#"{"usd_per_xpi":"1"}"#,
        ] {
            assert!(read_price(bad).is_err());
        }
    }

    #[tokio::test]
    async fn live_oracle_handles_index_unavailable_without_fallback() {
        use axum::{Json, Router, http::StatusCode, routing::get};
        use serde_json::json;
        let app = Router::new()
            .route(
                "/price",
                get(|| async {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({
                            "api_version":"1", "error":{"code":"index_unavailable"}
                        })),
                    )
                }),
            )
            .route(
                "/recovered",
                get(|| async {
                    Json(json!({"api_version":"1","data":{"usd_per_xpi":"0.12340000"}}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = crate::config::http_client().unwrap();
        let oracle = ExplorerOracle {
            client: client.clone(),
            url: Url::parse(&format!("http://{address}/price")).unwrap(),
        };
        assert!(matches!(
            oracle.price().await,
            Err(OracleError::Unavailable)
        ));
        let recovered = ExplorerOracle {
            client,
            url: Url::parse(&format!("http://{address}/recovered")).unwrap(),
        };
        assert_eq!(recovered.price().await.unwrap().usd_per_xpi, "0.12340000");
        server.abort();
    }
}
