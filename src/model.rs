use chrono::{DateTime, Utc};
use lotus_core::address::{Address, Network};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt};
use thiserror::Error;

pub const REGTEST_PROFILE: &str = "lotus-v2-regtest-0464de78";
pub const MAX_ATOMS: i64 = 1 << 62;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Airtime,
    Utility,
    Giftcard,
    Esim,
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Airtime => "airtime",
            Self::Utility => "utility",
            Self::Giftcard => "giftcard",
            Self::Esim => "esim",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum InvalidTarget {
    #[error("Enter a valid international phone number beginning with +.")]
    Phone,
    #[error("Choose a valid destination country.")]
    Country,
    #[error("The phone number does not match the selected country.")]
    CountryMismatch,
    #[error("This destination is unavailable.")]
    Blocked,
    #[error("Enter a valid meter or account number.")]
    Meter,
    #[error("Enter a current Lotus regtest receive address.")]
    RefundAddress,
}

pub fn country(value: &str) -> Result<String, InvalidTarget> {
    let iso = value.trim().to_ascii_uppercase();
    if matches!(iso.as_str(), "CU" | "KP" | "IR" | "SY") {
        return Err(InvalidTarget::Blocked);
    }
    if iso.len() != 2 || iso.parse::<phonenumber::country::Id>().is_err() {
        return Err(InvalidTarget::Country);
    }
    Ok(iso)
}

pub fn normalize_phone(input: &str) -> Result<(String, String), InvalidTarget> {
    if input.len() > 40
        || !input.trim_start().starts_with('+')
        || !input
            .bytes()
            .all(|b| b.is_ascii_digit() || b"+ ()-".contains(&b))
        || input.bytes().filter(|b| *b == b'+').count() != 1
    {
        return Err(InvalidTarget::Phone);
    }
    let compact: String = input
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '+')
        .collect();
    if ["+53", "+850", "+98", "+963"]
        .iter()
        .any(|prefix| compact.starts_with(prefix))
    {
        return Err(InvalidTarget::Blocked);
    }
    let phone = phonenumber::parse(None, compact).map_err(|_| InvalidTarget::Phone)?;
    if !phonenumber::is_valid(&phone) {
        return Err(InvalidTarget::Phone);
    }
    let id = phone.country().id().ok_or(InvalidTarget::Country)?;
    let iso = country(id.as_ref())?;
    Ok((
        phone.format().mode(phonenumber::Mode::E164).to_string(),
        iso,
    ))
}

pub fn canonical_refund(input: &str) -> Result<String, InvalidTarget> {
    if input.len() > 80 {
        return Err(InvalidTarget::RefundAddress);
    }
    let address = Address::decode(input.trim()).map_err(|_| InvalidTarget::RefundAddress)?;
    if address.network != Network::Regtest {
        return Err(InvalidTarget::RefundAddress);
    }
    Ok(address.encode())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetInput {
    pub category: Category,
    pub country: Option<String>,
    pub phone: Option<String>,
    pub meter: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub category: Category,
    pub country: String,
    pub account: Option<String>,
}

impl TargetInput {
    pub fn normalize(self) -> Result<Target, InvalidTarget> {
        let (country, account) = match self.category {
            Category::Airtime => {
                let asserted = self.country.as_deref().map(country).transpose()?;
                let (phone, iso) = normalize_phone(self.phone.as_deref().unwrap_or_default())?;
                if asserted.as_ref().is_some_and(|value| value != &iso) {
                    return Err(InvalidTarget::CountryMismatch);
                }
                (iso, Some(phone))
            }
            Category::Utility => {
                let account = self.meter.unwrap_or_default().trim().to_owned();
                if !(5..=30).contains(&account.len())
                    || !account.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err(InvalidTarget::Meter);
                }
                (
                    country(self.country.as_deref().unwrap_or_default())?,
                    Some(account),
                )
            }
            Category::Giftcard | Category::Esim => {
                (country(self.country.as_deref().unwrap_or_default())?, None)
            }
        };
        Ok(Target {
            category: self.category,
            country,
            account,
        })
    }
}

impl Target {
    pub fn masked(&self) -> String {
        match &self.account {
            Some(account) => format!("{} •••• {}", self.country, &account[account.len() - 4..]),
            None => self.country.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub id: String,
    pub category: Category,
    pub provider: String,
    pub label: String,
    pub supplier: String,
    pub usd: String,
    pub coverage: BTreeSet<String>,
    pub validity: Option<String>,
    pub sku: String,
    pub denomination: String,
    pub currency: String,
}

impl Offer {
    pub fn permits(&self, target: &Target) -> bool {
        self.category == target.category
            && country(&target.country).is_ok()
            && self.coverage.contains(&target.country)
            && self
                .coverage
                .iter()
                .all(|item| country(item).is_ok_and(|code| code == *item))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Delivery {
    Airtime,
    Utility { token: String },
    Giftcard { code: String },
    Esim { lpa: String },
}

impl Delivery {
    pub fn valid_for(&self, category: Category) -> bool {
        match (category, self) {
            (Category::Airtime, Self::Airtime) => true,
            (Category::Utility, Self::Utility { token }) => {
                (8..=48).contains(&token.len())
                    && token.bytes().all(|b| b.is_ascii_digit() || b == b'-')
                    && token.bytes().filter(u8::is_ascii_digit).count() >= 8
            }
            (Category::Giftcard, Self::Giftcard { code }) => {
                (4..=128).contains(&code.len())
                    && code.trim() == code
                    && code.bytes().filter(u8::is_ascii_alphanumeric).count() >= 4
                    && code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b" -_".contains(&b))
            }
            (Category::Esim, Self::Esim { lpa }) => {
                let mut pieces = lpa.split('$');
                let (version, host, code, more) =
                    (pieces.next(), pieces.next(), pieces.next(), pieces.next());
                version == Some("LPA:1")
                    && more.is_none()
                    && host.is_some_and(|host| {
                        host.contains('.')
                            && host.parse::<std::net::IpAddr>().is_err()
                            && !host.to_ascii_lowercase().ends_with(".localhost")
                            && host.len() <= 253
                            && host.split('.').all(|part| {
                                !part.is_empty()
                                    && part.len() <= 63
                                    && !part.starts_with('-')
                                    && !part.ends_with('-')
                                    && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                            })
                    })
                    && code.is_some_and(|code| {
                        (4..=256).contains(&code.len())
                            && code
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                    })
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentOutput {
    pub txid: String,
    pub vout: i32,
    pub atoms: i64,
    pub confirmations: i32,
    pub canonical: bool,
}

impl PaymentOutput {
    pub fn valid(&self) -> bool {
        self.txid.len() == 64
            && self
                .txid
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && self.vout >= 0
            && (1..=MAX_ATOMS).contains(&self.atoms)
            && self.confirmations >= 0
    }
}

pub fn xpi(atoms: i64) -> String {
    let whole = atoms / 1_000_000;
    let fraction = format!("{:06}", atoms % 1_000_000);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{fraction}")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Receipt {
    pub status: String,
    pub category: Category,
    pub product: String,
    pub supplier: String,
    pub target: String,
    pub expected: String,
    pub seen: String,
    pub confirmed: String,
    pub remaining: String,
    pub refunded: String,
    pub pending_refund: String,
    pub expires_at: DateTime<Utc>,
    pub expires_in_seconds: i64,
    pub payment_address: Option<String>,
    pub refund_address: Option<String>,
    pub delivery: Option<Delivery>,
    pub return_path: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_international_and_blocked_country_numbers() {
        for (number, iso) in [
            ("+263 771 234 567", "ZW"),
            ("+254712345678", "KE"),
            ("+639171234567", "PH"),
            ("+93791234567", "AF"),
        ] {
            assert_eq!(normalize_phone(number).unwrap().1, iso);
        }
        for number in [
            "+53 5 2345678",
            "+8501912345678",
            "+989121234567",
            "+963944123456",
        ] {
            assert_eq!(normalize_phone(number), Err(InvalidTarget::Blocked));
        }
        for number in [
            "263771234567",
            "++263771234567",
            "+263771234567 ext 4",
            "+50",
            "+２６３",
        ] {
            assert!(normalize_phone(number).is_err());
        }
    }

    #[test]
    fn exact_amount_formatting() {
        assert_eq!(xpi(1), "0.000001");
        assert_eq!(xpi(1_000_010), "1.00001");
        assert_eq!(xpi(1_000_000), "1");
        assert_eq!(xpi(MAX_ATOMS), "4611686018427.387904");
    }
}
