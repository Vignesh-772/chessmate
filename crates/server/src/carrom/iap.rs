//! Checking a store purchase with the store before granting anything.
//!
//! The client says what it bought; only the store can say whether it did.
//! `STORE_MODE=fake` accepts tokens starting `test-` for local runs and tests;
//! `STORE_MODE=play` asks Google.

use std::future::Future;
use std::pin::Pin;

use serde::Deserialize;

use crate::config_source::ServiceAccount;
use crate::google_auth::{GoogleAuthError, ServiceAccountTokens};

pub type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A purchase the store has confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    /// The store's order id: the key a grant is made once against.
    pub order_id: String,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreVerifyError {
    #[error("the store does not recognise this purchase")]
    Invalid,
    #[error("the purchase is pending or cancelled, not paid")]
    NotPurchased,
    #[error("the purchase is for a different product or order")]
    Mismatch,
    #[error("could not reach the store: {0}")]
    Unavailable(String),
}

impl From<GoogleAuthError> for StoreVerifyError {
    fn from(e: GoogleAuthError) -> Self {
        StoreVerifyError::Unavailable(e.to_string())
    }
}

impl From<reqwest::Error> for StoreVerifyError {
    fn from(e: reqwest::Error) -> Self {
        StoreVerifyError::Unavailable(e.to_string())
    }
}

pub trait StoreVerifier: Send + Sync {
    /// The `store` column value purchases from this verifier are recorded under.
    fn store(&self) -> &'static str;

    fn verify<'a>(
        &'a self,
        product_id: &'a str,
        token: &'a str,
        order_id: &'a str,
    ) -> Pending<'a, Result<Verified, StoreVerifyError>>;

    /// Tells the store the purchase has been delivered, so it can be bought
    /// again (consumables) and is not refunded as undelivered.
    fn consume<'a>(
        &'a self,
        product_id: &'a str,
        token: &'a str,
    ) -> Pending<'a, Result<(), StoreVerifyError>>;
}

/// Local and test builds: `test-*` tokens are paid, anything else is not.
pub struct FakeStore;

impl StoreVerifier for FakeStore {
    fn store(&self) -> &'static str {
        "fake"
    }

    fn verify<'a>(
        &'a self,
        _product: &'a str,
        token: &'a str,
        order_id: &'a str,
    ) -> Pending<'a, Result<Verified, StoreVerifyError>> {
        Box::pin(async move {
            if !token.starts_with("test-") {
                return Err(StoreVerifyError::Invalid);
            }
            Ok(Verified {
                order_id: order_id.to_owned(),
            })
        })
    }

    fn consume<'a>(
        &'a self,
        _product: &'a str,
        _token: &'a str,
    ) -> Pending<'a, Result<(), StoreVerifyError>> {
        Box::pin(async { Ok(()) })
    }
}

/// Google Play, through the Android Publisher API's
/// `purchases.products.get` and `purchases.products.consume`.
///
/// Compiles and follows the documented API; it has not been run against
/// Google, because that needs the app's service account and a real purchase.
pub struct PlayStore {
    package: String,
    tokens: ServiceAccountTokens,
    http: reqwest::Client,
}

const ANDROID_PUBLISHER_SCOPE: &str = "https://www.googleapis.com/auth/androidpublisher";

/// The fields of a `ProductPurchase` this server reads.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProductPurchase {
    /// 0 purchased, 1 cancelled, 2 pending.
    purchase_state: Option<i32>,
    order_id: Option<String>,
}

impl PlayStore {
    /// # Errors
    /// If the service account JSON cannot be parsed.
    pub fn new(package: String, service_account_json: &str) -> Result<Self, serde_json::Error> {
        let account: ServiceAccount = serde_json::from_str(service_account_json)?;
        let http = reqwest::Client::new();
        Ok(Self {
            package,
            tokens: ServiceAccountTokens::new(account, ANDROID_PUBLISHER_SCOPE, http.clone()),
            http,
        })
    }

    fn url(&self, product_id: &str, token: &str) -> String {
        format!(
            "https://androidpublisher.googleapis.com/androidpublisher/v3/applications/{}/purchases/products/{}/tokens/{}",
            self.package, product_id, token
        )
    }
}

impl StoreVerifier for PlayStore {
    fn store(&self) -> &'static str {
        "play"
    }

    fn verify<'a>(
        &'a self,
        product_id: &'a str,
        token: &'a str,
        order_id: &'a str,
    ) -> Pending<'a, Result<Verified, StoreVerifyError>> {
        Box::pin(async move {
            let access = self.tokens.get().await?;
            let response = self
                .http
                .get(self.url(product_id, token))
                .bearer_auth(access)
                .send()
                .await?;
            match response.status().as_u16() {
                200 => {}
                400 | 404 | 410 => return Err(StoreVerifyError::Invalid),
                other => {
                    return Err(StoreVerifyError::Unavailable(format!(
                        "play returned {other}"
                    )));
                }
            }
            let purchase: ProductPurchase = response.json().await?;
            if purchase.purchase_state != Some(0) {
                return Err(StoreVerifyError::NotPurchased);
            }
            // The order id is Google's, not the client's. A client naming
            // someone else's order must not be able to claim it.
            let google_order = purchase.order_id.ok_or(StoreVerifyError::Invalid)?;
            if !order_id.is_empty() && google_order != order_id {
                return Err(StoreVerifyError::Mismatch);
            }
            Ok(Verified {
                order_id: google_order,
            })
        })
    }

    fn consume<'a>(
        &'a self,
        product_id: &'a str,
        token: &'a str,
    ) -> Pending<'a, Result<(), StoreVerifyError>> {
        Box::pin(async move {
            let access = self.tokens.get().await?;
            let url = format!("{}:consume", self.url(product_id, token));
            let response = self.http.post(url).bearer_auth(access).send().await?;
            if response.status().is_success() {
                Ok(())
            } else {
                Err(StoreVerifyError::Unavailable(format!(
                    "consume returned {}",
                    response.status()
                )))
            }
        })
    }
}
