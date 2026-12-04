pub mod esim;
pub mod mock;
pub mod reloadly;

use crate::model::{Category, Delivery, Offer, Target};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
#[error("The provider is temporarily unavailable.")]
pub struct ProviderError;

#[derive(Debug)]
pub enum Outcome {
    Pending {
        reference: String,
        artifact_pending: bool,
    },
    Delivered {
        reference: String,
        delivery: Delivery,
    },
    Refused,
    Unknown,
}

#[async_trait]
pub trait TopUpProvider: Send + Sync {
    async fn offers(&self, target: &Target) -> Result<Vec<Offer>, ProviderError>;
    async fn submit(&self, order: Uuid, target: &Target, offer: &Offer) -> Outcome;
    async fn reconcile(
        &self,
        order: Uuid,
        target: &Target,
        offer: &Offer,
        reference: Option<&str>,
    ) -> Outcome;
}

/// A travel data provider offering eSIM profiles and activation details.
pub trait EsimProvider: TopUpProvider {}

pub struct Providers {
    airtime: Arc<dyn TopUpProvider>,
    utility: Arc<dyn TopUpProvider>,
    giftcard: Arc<dyn TopUpProvider>,
    esim: Arc<dyn EsimProvider>,
}

impl Providers {
    pub fn new(
        airtime: Arc<dyn TopUpProvider>,
        utility: Arc<dyn TopUpProvider>,
        giftcard: Arc<dyn TopUpProvider>,
        esim: Arc<dyn EsimProvider>,
    ) -> Self {
        Self {
            airtime,
            utility,
            giftcard,
            esim,
        }
    }

    pub fn get(&self, category: Category) -> &dyn TopUpProvider {
        match category {
            Category::Airtime => &*self.airtime,
            Category::Utility => &*self.utility,
            Category::Giftcard => &*self.giftcard,
            Category::Esim => &*self.esim,
        }
    }

    pub fn mock(pool: &sqlx::PgPool) -> Self {
        Self::new(
            Arc::new(mock::MockTopUpProvider::new(pool)),
            Arc::new(mock::MockUtilityProvider::new(pool)),
            Arc::new(mock::MockGiftCardProvider::new(pool)),
            Arc::new(mock::MockEsimProvider::new(pool)),
        )
    }
}
