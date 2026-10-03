//! `POST /store/play/verify`: check with the store, grant once per order,
//! then consume.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::CarromState;
use super::api::{current_user, require_flag};
use super::catalog;
use super::config::flag;
use super::iap::StoreVerifyError;
use super::live::notify_wallet;
use super::store;
use crate::api::{ApiError, ApiJson};

#[derive(Debug, Deserialize)]
pub struct VerifyRequest {
    pub product_id: String,
    pub purchase_token: String,
    #[serde(default)]
    pub order_id: String,
}

pub async fn play_verify(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<VerifyRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    require_flag(&state, flag::IAP).await?;
    let product = catalog::iap_product(&request.product_id).ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_product",
            "that product is not sold here",
        )
    })?;

    let verifier = &state.store_verifier;
    let verified = verifier
        .verify(
            &request.product_id,
            &request.purchase_token,
            &request.order_id,
        )
        .await
        .map_err(|e| {
            let (status, code) = match e {
                StoreVerifyError::Invalid => (StatusCode::BAD_REQUEST, "purchase_invalid"),
                StoreVerifyError::NotPurchased => {
                    (StatusCode::PAYMENT_REQUIRED, "purchase_not_paid")
                }
                StoreVerifyError::Mismatch => (StatusCode::BAD_REQUEST, "purchase_mismatch"),
                StoreVerifyError::Unavailable(_) => {
                    (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable")
                }
            };
            ApiError::new(status, code, e.to_string())
        })?;

    // Granted before consuming: a grant that happened and a consume that did
    // not is retried by the next verify of the same token; the reverse would
    // be a paid purchase with nothing to show for it.
    let token_hash = Sha256::digest(request.purchase_token.as_bytes()).to_vec();
    let purchase = store::grant_purchase(
        &state.db,
        me,
        verifier.store(),
        &verified.order_id,
        &request.product_id,
        &token_hash,
        &product.grants,
    )
    .await?;
    if !purchase.consumed {
        match verifier
            .consume(&request.product_id, &request.purchase_token)
            .await
        {
            Ok(()) => store::mark_consumed(&state.db, verifier.store(), &verified.order_id).await?,
            Err(error) => {
                tracing::warn!(%error, order = %verified.order_id, "granted but not consumed; the next verify retries")
            }
        }
    }
    if purchase.fresh {
        notify_wallet(&state, me).await;
    }
    Ok(Json(json!({
        "wallet": store::wallet(&state.db, me).await?,
        "inventory": store::inventory(&state.db, me).await?,
        "granted": purchase.granted,
    })))
}
