//! Async JSON-RPC 1.0 client for `lotusd`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use reqwest::Client;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use thiserror::Error;

/// Authentication mode for [`RpcClient`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpcAuth {
    None,
    UserPass { username: String, password: String },
    CookieFile(PathBuf),
}

/// Typed errors returned by [`RpcClient`].
#[derive(Debug, Error)]
pub enum RpcError {
    /// JSON-RPC error object returned by `lotusd`.
    #[error("RPC error {code}: {message}")]
    Rpc { code: i64, message: String },
    /// Non-success HTTP response that did not contain a JSON-RPC error object.
    #[error("HTTP error {status}: {body}")]
    HttpStatus { status: u16, body: String },
    /// Underlying HTTP transport error.
    #[error("transport error: {0}")]
    Transport(#[from] reqwest::Error),
    /// Failed to read the `.cookie` authentication file.
    #[error("cookie file I/O error: {0}")]
    CookieIo(#[from] std::io::Error),
    /// `.cookie` file did not contain `<username>:<password>`.
    #[error("invalid cookie file format (expected username:password)")]
    InvalidCookieFormat,
    /// JSON decoding failure.
    #[error("JSON decode error: {0}")]
    Decode(#[from] serde_json::Error),
    /// Response contained neither `result` nor `error`.
    #[error("missing result field in JSON-RPC response")]
    MissingResult,
}

#[derive(Debug, Serialize)]
struct RpcRequest<'a> {
    jsonrpc: &'static str,
    id: u64,
    method: &'a str,
    params: Value,
}

#[derive(Debug, Deserialize)]
struct RpcResponse<T> {
    result: Option<T>,
    error: Option<RpcErrorObject>,
}

#[derive(Debug, Deserialize)]
struct RpcErrorObject {
    code: i64,
    message: String,
}

/// Async JSON-RPC 1.0 client for `lotusd`.
#[derive(Debug)]
pub struct RpcClient {
    url: String,
    auth: RpcAuth,
    http: Client,
    next_id: AtomicU64,
}

impl RpcClient {
    /// Create a new JSON-RPC client for `url` with the given [`RpcAuth`].
    pub fn new(url: impl Into<String>, auth: RpcAuth) -> Self {
        Self::with_client(url, auth, Client::new())
    }

    /// Create a new JSON-RPC client using a caller-supplied [`reqwest::Client`].
    pub fn with_client(url: impl Into<String>, auth: RpcAuth, http: Client) -> Self {
        Self {
            url: url.into(),
            auth,
            http,
            next_id: AtomicU64::new(1),
        }
    }

    /// Invoke an arbitrary JSON-RPC 1.0 method on `lotusd`.
    pub async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, RpcError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let payload = RpcRequest {
            jsonrpc: "1.0",
            id,
            method,
            params,
        };

        let mut req = self.http.post(&self.url).json(&payload);
        match &self.auth {
            RpcAuth::None => {}
            RpcAuth::UserPass { username, password } => {
                req = req.basic_auth(username, Some(password));
            }
            RpcAuth::CookieFile(path) => {
                let raw = std::fs::read_to_string(path)?;
                let trimmed = raw.trim();
                let (user, pass) = trimmed
                    .split_once(':')
                    .ok_or(RpcError::InvalidCookieFormat)?;
                req = req.basic_auth(user, Some(pass));
            }
        }

        let resp = req.send().await?;
        let status = resp.status();
        let body = resp.text().await?;

        if let Ok(parsed) = serde_json::from_str::<RpcResponse<T>>(&body) {
            if let Some(err) = parsed.error {
                return Err(RpcError::Rpc {
                    code: err.code,
                    message: err.message,
                });
            }
            if status.is_success() {
                return parsed.result.ok_or(RpcError::MissingResult);
            }
        }

        if !status.is_success() {
            return Err(RpcError::HttpStatus {
                status: status.as_u16(),
                body,
            });
        }

        // Fallback to surface exact serde_json decode error
        let parsed: RpcResponse<T> = serde_json::from_str(&body)?;
        parsed.result.ok_or(RpcError::MissingResult)
    }

    /// `getblockchaininfo`
    pub async fn getblockchaininfo(&self) -> Result<Value, RpcError> {
        self.call("getblockchaininfo", json!([])).await
    }

    /// `getblockcount`
    pub async fn getblockcount(&self) -> Result<u64, RpcError> {
        self.call("getblockcount", json!([])).await
    }

    /// `getblockhash <height>`
    pub async fn getblockhash(&self, height: u64) -> Result<String, RpcError> {
        self.call("getblockhash", json!([height])).await
    }

    /// `getblock <hash> <verbosity>`
    pub async fn getblock(&self, hash: &str, verbosity: u8) -> Result<Value, RpcError> {
        self.call("getblock", json!([hash, verbosity])).await
    }

    /// `getrawtransaction <txid> <verbose>`
    pub async fn getrawtransaction(&self, txid: &str, verbose: bool) -> Result<Value, RpcError> {
        self.call("getrawtransaction", json!([txid, verbose])).await
    }

    /// `sendrawtransaction <hex_tx>`
    pub async fn sendrawtransaction(&self, hex_tx: &str) -> Result<String, RpcError> {
        self.call("sendrawtransaction", json!([hex_tx])).await
    }

    /// `testmempoolaccept [<raw_txs>...]`
    pub async fn testmempoolaccept(&self, raw_txs: &[&str]) -> Result<Value, RpcError> {
        self.call("testmempoolaccept", json!([raw_txs])).await
    }

    /// `gettxout <txid> <vout> <include_mempool>`
    pub async fn gettxout(
        &self,
        txid: &str,
        vout: u32,
        include_mempool: bool,
    ) -> Result<Option<Value>, RpcError> {
        let val: Value = self
            .call("gettxout", json!([txid, vout, include_mempool]))
            .await?;
        if val.is_null() {
            Ok(None)
        } else {
            Ok(Some(val))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_rpc<F>(handler: F) -> String
    where
        F: Fn(String, Value) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = std::sync::Arc::new(handler);

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let h = handler.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req_str = String::from_utf8_lossy(&buf[..n]).to_string();
                    let body_str = req_str.split("\r\n\r\n").nth(1).unwrap_or("");
                    let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                    let (status, resp_body) = h(req_str, json_body);
                    let reason = if status == 200 { "OK" } else { "Internal Server Error" };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                        resp_body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });

        format!("http://{addr}")
    }

    #[tokio::test]
    async fn rpc_methods_auth_and_error_handling() {
        let url = spawn_mock_rpc(|raw_req, body| {
            // Verify Basic auth header is present (dXNlcjpwYXNz == base64("user:pass"))
            assert!(
                raw_req
                    .to_ascii_lowercase()
                    .contains("authorization: basic dxnlcjpwyxnz"),
                "missing expected basic auth header: {raw_req}"
            );
            assert_eq!(body["jsonrpc"], "1.0");
            let id = &body["id"];
            match body["method"].as_str().unwrap_or("") {
                "getblockcount" => (200, json!({"result": 12345, "error": null, "id": id}).to_string()),
                "getblockhash" => {
                    assert_eq!(body["params"], json!([12345]));
                    (
                        200,
                        json!({"result": "0000abcd", "error": null, "id": id}).to_string(),
                    )
                }
                "sendrawtransaction" => (
                    500,
                    json!({"result": null, "error": {"code": -26, "message": "min relay fee not met"}, "id": id})
                        .to_string(),
                ),
                "gettxout" => (200, json!({"result": {"value": 1000}, "error": null, "id": id}).to_string()),
                _ => (
                    200,
                    json!({"result": {"chain": "main"}, "error": null, "id": id}).to_string(),
                ),
            }
        })
        .await;

        let client = RpcClient::new(
            url.clone(),
            RpcAuth::UserPass {
                username: "user".into(),
                password: "pass".into(),
            },
        );

        assert_eq!(client.getblockcount().await.unwrap(), 12345);
        assert_eq!(client.getblockhash(12345).await.unwrap(), "0000abcd");
        let info = client.getblockchaininfo().await.unwrap();
        assert_eq!(info["chain"], "main");
        let utxo = client.gettxout("aa", 0, true).await.unwrap();
        assert_eq!(utxo.unwrap()["value"], 1000);

        let err = client.sendrawtransaction("deadbeef").await.unwrap_err();
        assert!(matches!(
            err,
            RpcError::Rpc { code: -26, ref message } if message == "min relay fee not met"
        ));

        // Verify .cookie file auth
        let cookie_path = std::env::temp_dir().join(format!(
            "lotus_rpc_test_cookie_{}.cookie",
            std::process::id()
        ));
        std::fs::write(&cookie_path, "user:pass\n").unwrap();
        let cookie_client = RpcClient::new(url, RpcAuth::CookieFile(cookie_path.clone()));
        assert_eq!(cookie_client.getblockcount().await.unwrap(), 12345);
        let _ = std::fs::remove_file(cookie_path);
    }
}
