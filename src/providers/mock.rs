use super::{EsimProvider, Outcome, ProviderError, TopUpProvider};
use crate::{
    crypto::hash,
    model::{Category, Delivery, Offer, Target, country},
};
use async_trait::async_trait;
use sqlx::PgPool;
use std::collections::BTreeSet;
use uuid::Uuid;

pub struct MockProvider<const KIND: u8> {
    pool: PgPool,
}

pub type MockTopUpProvider = MockProvider<0>;
pub type MockUtilityProvider = MockProvider<1>;
pub type MockGiftCardProvider = MockProvider<2>;
pub type MockEsimProvider = MockProvider<3>;

impl<const KIND: u8> MockProvider<KIND> {
    pub fn new(pool: &PgPool) -> Self {
        Self { pool: pool.clone() }
    }

    pub fn catalog(target: &Target) -> Vec<Offer> {
        if country(&target.country).is_err() || target.category != Self::category() {
            return vec![];
        }
        let iso = target.country.as_str();
        let national = target.account.as_deref().unwrap_or_default();
        let mut options = vec![];
        let mut add =
            |sku: &str, label: &str, supplier: &str, usd: &str, validity: Option<&str>| {
                options.push(Offer {
                    id: format!("{iso}-{sku}"),
                    category: target.category,
                    provider: "mock".into(),
                    label: label.into(),
                    supplier: supplier.into(),
                    usd: usd.into(),
                    coverage: BTreeSet::from([iso.into()]),
                    validity: validity.map(str::to_owned),
                    sku: sku.into(),
                    denomination: usd.into(),
                    currency: "USD".into(),
                });
            };
        match target.category {
            Category::Airtime => {
                let carrier = match iso {
                    "ZW" if national.starts_with("+26377") || national.starts_with("+26378") => {
                        "Econet"
                    }
                    "ZW" if national.starts_with("+26371") => "NetOne",
                    "ZW" => "Telecel",
                    "KE" if national.starts_with("+25473") || national.starts_with("+25475") => {
                        "Airtel"
                    }
                    "KE" => "Safaricom",
                    "PH" if ["+63917", "+63905", "+63915", "+63916", "+63926", "+63927"]
                        .iter()
                        .any(|p| national.starts_with(p)) =>
                    {
                        "Globe"
                    }
                    "PH" => "Smart",
                    "AF" if national.starts_with("+9379") || national.starts_with("+9372") => {
                        "Roshan"
                    }
                    "AF" => "Afghan Wireless",
                    _ => return vec![],
                };
                add(
                    "data-500",
                    "500 MB mobile data",
                    carrier,
                    "1.00",
                    Some("7 days"),
                );
                add(
                    "data-1000",
                    "1 GB mobile data",
                    carrier,
                    "2.50",
                    Some("7 days"),
                );
                add("airtime-2", "$2 airtime for calls", carrier, "2.00", None);

                // One fixture number has a separately verified ported-carrier offer.
                if national == "+263771237770" {
                    add(
                        "netone-ported-data-500",
                        "500 MB mobile data",
                        "NetOne",
                        "1.00",
                        Some("7 days"),
                    );
                }
            }
            Category::Utility => {
                let biller = match iso {
                    "ZW" => "ZESA",
                    "KE" => "Kenya Power",
                    "PH" => "Meralco",
                    _ => return vec![],
                };
                add("utility-5", "$5 prepaid electricity", biller, "5.00", None);
                add(
                    "utility-10",
                    "$10 prepaid electricity",
                    biller,
                    "10.00",
                    None,
                );
            }
            Category::Giftcard => match iso {
                "US" => {
                    add("apple-10", "$10 Apple Gift Card", "Apple", "10.00", None);
                    add(
                        "play-10",
                        "$10 Google Play Gift Card",
                        "Google Play",
                        "10.00",
                        None,
                    );
                }
                "PH" => add("steam-5", "$5 Steam gift card", "Steam", "5.00", None),
                "KE" | "ZW" | "AF" => add(
                    "retail-5",
                    "$5 local retail voucher",
                    "Pilot retail store",
                    "5.00",
                    None,
                ),
                _ => return vec![],
            },
            Category::Esim => {
                if !matches!(iso, "AF" | "KE" | "PH" | "ZW" | "US" | "GB" | "JP") {
                    return vec![];
                }
                add(
                    "esim-1",
                    "1 GB travel data",
                    "Pilot eSIM",
                    "4.00",
                    Some("7 days"),
                );
                add(
                    "esim-3",
                    "3 GB travel data",
                    "Pilot eSIM",
                    "8.00",
                    Some("30 days"),
                );
            }
        }
        options
    }

    fn category() -> Category {
        match KIND {
            0 => Category::Airtime,
            1 => Category::Utility,
            2 => Category::Giftcard,
            3 => Category::Esim,
            _ => unreachable!(),
        }
    }

    fn completed(order: Uuid, refused: bool) -> Outcome {
        if refused {
            return Outcome::Refused;
        }
        let reference = order.to_string();
        let fingerprint = hex::encode(&hash(order.as_bytes())[..10]).to_ascii_uppercase();
        let delivery = match Self::category() {
            Category::Airtime => Delivery::Airtime,
            Category::Utility => {
                let digits: String = hash(order.as_bytes())
                    .into_iter()
                    .take(20)
                    .map(|byte| char::from(b'0' + byte % 10))
                    .collect();
                Delivery::Utility { token: digits }
            }
            Category::Giftcard => Delivery::Giftcard {
                code: format!("MOCK-{fingerprint}"),
            },
            Category::Esim => Delivery::Esim {
                lpa: format!("LPA:1$fixture.example.test$MOCK-{fingerprint}"),
            },
        };
        Outcome::Delivered {
            reference,
            delivery,
        }
    }
}

#[async_trait]
impl<const KIND: u8> TopUpProvider for MockProvider<KIND> {
    async fn offers(&self, target: &Target) -> Result<Vec<Offer>, ProviderError> {
        Ok(Self::catalog(target))
    }

    async fn submit(&self, order: Uuid, target: &Target, offer: &Offer) -> Outcome {
        if !Self::catalog(target).contains(offer) {
            return Outcome::Refused;
        }
        let refused = target
            .account
            .as_ref()
            .is_some_and(|account| account.ends_with("9999"));
        let result = sqlx::query(
            "INSERT INTO mock_vendor_orders (id, category, refused) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",
        ).bind(order).bind(Self::category().to_string()).bind(refused).execute(&self.pool).await;
        if result.is_err()
            || target
                .account
                .as_ref()
                .is_some_and(|account| account.ends_with("9998"))
        {
            return Outcome::Unknown;
        }
        self.reconcile(order, target, offer, None).await
    }

    async fn reconcile(
        &self,
        order: Uuid,
        _target: &Target,
        _offer: &Offer,
        _reference: Option<&str>,
    ) -> Outcome {
        match sqlx::query_scalar::<_, bool>(
            "SELECT refused FROM mock_vendor_orders WHERE id=$1 AND category=$2",
        )
        .bind(order)
        .bind(Self::category().to_string())
        .fetch_optional(&self.pool)
        .await
        {
            Ok(Some(refused)) => Self::completed(order, refused),
            _ => Outcome::Unknown,
        }
    }
}

impl EsimProvider for MockEsimProvider {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_catalog_has_local_carriers_and_restricted_products() {
        for (country, phone, carrier) in [
            ("ZW", "+263771234567", "Econet"),
            ("KE", "+254712345678", "Safaricom"),
            ("AF", "+93791234567", "Roshan"),
            ("PH", "+639171234567", "Globe"),
        ] {
            let target = Target {
                category: Category::Airtime,
                country: country.into(),
                account: Some(phone.into()),
            };
            assert_eq!(MockTopUpProvider::catalog(&target)[0].supplier, carrier);
        }
        for country in ["CU", "KP", "IR", "SY"] {
            let target = Target {
                category: Category::Esim,
                country: country.into(),
                account: None,
            };
            assert!(MockEsimProvider::catalog(&target).is_empty());
        }
    }

    #[test]
    fn every_mock_delivery_has_valid_typed_payload() {
        let order = Uuid::new_v4();
        for (kind, outcome) in [
            (
                Category::Airtime,
                MockTopUpProvider::completed(order, false),
            ),
            (
                Category::Utility,
                MockUtilityProvider::completed(order, false),
            ),
            (
                Category::Giftcard,
                MockGiftCardProvider::completed(order, false),
            ),
            (Category::Esim, MockEsimProvider::completed(order, false)),
        ] {
            let Outcome::Delivered { delivery, .. } = outcome else {
                panic!("missing delivery")
            };
            assert!(delivery.valid_for(kind));
        }
    }
}
