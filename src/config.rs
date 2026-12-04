use std::{env, path::PathBuf, time::Duration};
use url::Url;

pub const EXPLORER_PRICE: &str = "https://explorer.givelotus.org/v1/explorer/price";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ChainMode {
    Mock,
    Regtest,
    Testnet,
}

pub struct Config {
    pub database: String,
    pub brand: String,
    pub public_origin: Url,
    pub vase_origin: Url,
    pub vase_web_intents: bool,
    pub vase_native_intents: bool,
    pub price_url: Url,
    pub usd_override: Option<String>,
    pub markup: [i32; 4],
    pub chain_mode: ChainMode,
    pub checkout_key: [u8; 32],
    pub mock_key: Option<String>,
    pub asset_dir: PathBuf,
    pub port: u16,
    pub confirmations: i32,
}

fn env_value(name: &str) -> Result<Option<String>, String> {
    match env::var(name) {
        Ok(value) if value.trim().is_empty() => Err(format!("{name} cannot be empty.")),
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(format!("{name} must be UTF-8.")),
    }
}

fn option(name: &str, default: &str) -> Result<String, String> {
    Ok(env_value(name)?.unwrap_or_else(|| default.to_owned()))
}

fn required(name: &str) -> Result<String, String> {
    env_value(name)?.ok_or_else(|| format!("Set {name}."))
}

fn web_url(raw: &str, origin: bool) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|_| "Invalid configured URL.")?;
    let localhost = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if (url.scheme() != "https" && !(url.scheme() == "http" && localhost))
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (origin && url.path() != "/")
    {
        return Err("Use an HTTPS URL or an explicit loopback HTTP test URL.".into());
    }
    Ok(url)
}

fn markup(name: &str) -> Result<Option<i32>, String> {
    env_value(name)?
        .map(|value| {
            value
                .parse::<i32>()
                .ok()
                .filter(|n| (0..=10_000).contains(n))
                .ok_or_else(|| format!("{name} must be an integer between 0 and 10000."))
        })
        .transpose()
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let chain_mode = match option("CHAIN_MODE", "mock")?.as_str() {
            "mock" => ChainMode::Mock,
            "regtest" => ChainMode::Regtest,
            "testnet" => ChainMode::Testnet,
            _ => return Err("Use mock, regtest, or testnet for CHAIN_MODE.".into()),
        };
        let provider = option("TOPUP_PROVIDER", "mock")?;
        if provider != "mock" {
            return Err(
                "Paid providers require an admitted current Lotus production chain.".into(),
            );
        }
        let brand = option("BRAND_NAME", "Top Up")?;
        if brand.chars().count() > 48 || brand.chars().any(char::is_control) {
            return Err("BRAND_NAME must be at most 48 characters.".into());
        }
        let generic = markup("MARKUP_BPS")?;
        let categories = [
            ("MARKUP_BPS_AIRTIME", 0),
            ("MARKUP_BPS_UTILITY", 0),
            ("MARKUP_BPS_GIFTCARD", 0),
            ("MARKUP_BPS_ESIM", 2500),
        ];
        let mut markups = [0; 4];
        for (index, (name, default)) in categories.into_iter().enumerate() {
            markups[index] = markup(name)?.or(generic).unwrap_or(default);
        }
        let checkout_key = hex::decode(required("CHECKOUT_KEY")?)
            .ok()
            .and_then(|key| <[u8; 32]>::try_from(key).ok())
            .ok_or("CHECKOUT_KEY must contain 32 hex-encoded bytes.")?;
        let mock_key = env::var("MOCK_CHAIN_KEY")
            .ok()
            .filter(|key| !key.is_empty());
        if mock_key.as_ref().is_some_and(|key| key.len() < 16)
            || (chain_mode != ChainMode::Mock && mock_key.is_some())
        {
            return Err(
                "MOCK_CHAIN_KEY needs at least 16 characters and is only available in mock mode."
                    .into(),
            );
        }
        let usd_override = env_value("XPI_USD_OVERRIDE")?;
        if let Some(value) = &usd_override {
            crate::oracle::positive_decimal(value).map_err(|_| "Invalid XPI_USD_OVERRIDE.")?;
        }
        let default_vase = if chain_mode == ChainMode::Testnet {
            "https://wallet.lotus.net"
        } else {
            "http://127.0.0.1:4181"
        };
        let vase_origin = web_url(&option("VASE_WEB_URL", default_vase)?, true)?;
        let default_intents = if vase_origin.host_str() == Some("wallet.lotus.net") {
            "false"
        } else {
            "true"
        };
        let vase_web_intents = option("VASE_WEB_INTENTS", default_intents)?
            .parse::<bool>()
            .map_err(|_| "VASE_WEB_INTENTS must be true or false.")?;
        let default_native_intents = if chain_mode == ChainMode::Testnet {
            "false"
        } else {
            "true"
        };
        let vase_native_intents = option("VASE_NATIVE_INTENTS", default_native_intents)?
            .parse::<bool>()
            .map_err(|_| "VASE_NATIVE_INTENTS must be true or false.")?;
        Ok(Self {
            database: required("DATABASE_URL")?,
            brand,
            public_origin: web_url(
                &option("PUBLIC_ROOT_DOMAIN", "http://localhost:4173")?,
                true,
            )?,
            vase_origin,
            vase_web_intents,
            vase_native_intents,
            price_url: web_url(&option("PRICE_ORACLE_URL", EXPLORER_PRICE)?, false)?,
            usd_override,
            markup: markups,
            chain_mode,
            checkout_key,
            mock_key,
            asset_dir: PathBuf::from(option("ASSET_DIR", "frontend/dist")?),
            port: option("PORT", "4173")?
                .parse()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("Invalid PORT.")?,
            confirmations: option("CONFIRMATIONS", "2")?
                .parse()
                .ok()
                .filter(|n| (1..=100).contains(n))
                .ok_or("CONFIRMATIONS must be between 1 and 100.")?,
        })
    }
}

pub fn http_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
}
