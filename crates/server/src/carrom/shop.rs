//! Spending coins and equipping. The daily bonus is progression's
//! (`progress_api::daily_claim`).

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::json;

use super::CarromState;
use super::api::{current_user, require_flag};
use super::catalog::{self, Slot};
use super::config::flag;
use super::live::notify_wallet;
use super::store;
use crate::api::{ApiError, ApiJson};

#[derive(Debug, Deserialize)]
pub struct BuyRequest {
    pub item_id: Option<String>,
    pub room_cards: Option<i64>,
    pub idempotency_key: String,
}

/// Buys one cosmetic or some room cards. Replaying a key returns the state as
/// it stands and charges nothing (api.md: money moves once per key).
pub async fn buy(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<BuyRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let config = require_flag(&state, flag::SHOP).await?;
    let cards = config.room_cards.sane();
    let client_key = request.idempotency_key.trim();
    if client_key.is_empty() || client_key.len() > 128 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_idempotency_key",
            "send a key of 1 to 128 characters",
        ));
    }
    // Scoped to the account, so one player's key can never collide with, and
    // replay, another player's purchase.
    let key = format!("shop:{me}:{client_key}");

    match (request.item_id.as_deref(), request.room_cards) {
        (Some(item_id), None) => {
            let item = catalog::item(item_id).ok_or_else(|| {
                ApiError::new(
                    StatusCode::NOT_FOUND,
                    "no_such_item",
                    "that item is not in the catalog",
                )
            })?;
            store::buy_item(&state.db, me, item, &key).await?;
        }
        (None, Some(count)) if (1..=cards.max_per_purchase).contains(&count) => {
            store::buy_room_cards(&state.db, me, count, cards.price_coins, &key).await?;
        }
        _ => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_purchase",
                format!(
                    "buy one item_id, or 1 to {} room_cards",
                    cards.max_per_purchase
                ),
            ));
        }
    }
    notify_wallet(&state, me).await;
    Ok(Json(json!({
        "wallet": state.wallet(me).await?,
        "inventory": store::inventory(&state.db, me).await?,
    })))
}

#[derive(Debug, Deserialize)]
pub struct EquipRequest {
    pub slot: String,
    pub item_id: String,
}

pub async fn equip(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<EquipRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let slot = Slot::parse(&request.slot).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_slot",
            "slot is striker, board or coins",
        )
    })?;
    // Shop items and everything progression grants.
    let item_slot = catalog::wearable_slot(&request.item_id).ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_item",
            "that item is not in the catalog",
        )
    })?;
    if item_slot != slot {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "wrong_slot",
            "that item does not go in that slot",
        ));
    }
    store::equip(&state.db, me, slot, &request.item_id).await?;
    Ok(Json(
        json!({ "equipped": store::equipped(&state.db, me).await? }),
    ))
}
