//! `POST /ads/ticket` and AdMob's `GET /ads/ssv` callback.

use axum::Json;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::json;

use super::CarromState;
use super::api::{current_user, require_flag};
use super::config::flag;
use super::live::notify_wallet;
use super::store::{self, AdReward, Redeemed};
use crate::api::{ApiError, ApiJson};

/// How long a ticket waits for its ad. Long enough for a slow ad and a slow
/// callback; short enough that unused tickets stop counting against the cap.
const TICKET_TTL: Duration = Duration::hours(1);

#[derive(Debug, Deserialize)]
pub struct TicketRequest {
    pub reward: AdReward,
}

pub async fn ticket(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<TicketRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let config = require_flag(&state, flag::REWARDED_ADS).await?;
    let now = Utc::now();
    let expires_at = now + TICKET_TTL;
    let ticket = store::issue_ad_ticket(
        &state.db,
        me,
        request.reward,
        config.economy.ad_daily_cap,
        store::day_start(now),
        expires_at,
    )
    .await?;
    Ok(Json(json!({ "ticket": ticket, "expires_at": expires_at })))
}

/// AdMob's server-to-server callback.
///
/// Anything that verified is answered 200, credited or not. AdMob retries
/// non-2xx answers, and a duplicate or an unknown ticket will not improve
/// on retry. Only a callback that fails verification is refused outright.
/// What it says is read from the content its signature covers, never from
/// the URL a second time.
pub async fn ssv(
    State(state): State<CarromState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<serde_json::Value>, ApiError> {
    let raw = raw.unwrap_or_default();
    let params = match state.ads.verify_fetching(&raw).await {
        Ok(params) => params,
        Err(error) => {
            tracing::warn!(%error, "refused an AdMob callback");
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "bad_signature",
                error.to_string(),
            ));
        }
    };
    let (Some(ticket), Some(transaction_id)) = (params.custom_data, params.transaction_id) else {
        // The AdMob console's "verify URL" check sends no custom data.
        return Ok(Json(json!({ "credited": false, "reason": "no_ticket" })));
    };
    let economy = state.config.current().await.economy;
    let outcome = store::redeem_ad(
        &state.db,
        &transaction_id,
        &ticket,
        params.ad_unit.as_deref(),
        &economy,
    )
    .await?;
    Ok(Json(match outcome {
        Redeemed::Credited { user } => {
            // The client is not waiting on this request; it learns of the
            // reward on its socket, or by polling the wallet.
            notify_wallet(&state, user).await;
            json!({ "credited": true })
        }
        Redeemed::Duplicate => json!({ "credited": false, "reason": "duplicate" }),
        Redeemed::UnknownTicket => {
            tracing::warn!(%transaction_id, "AdMob callback for a ticket we never issued");
            json!({ "credited": false, "reason": "unknown_ticket" })
        }
    }))
}
