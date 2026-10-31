//! "Report a problem" (`POST /support/reports`). Stored for the admin
//! dashboard; nothing here is shown to other players.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

use super::CarromState;
use super::api::current_user;
use crate::api::{ApiError, ApiJson};

/// Reports one account may file in 24 hours: enough for a real problem, not a flood.
pub const DAILY_LIMIT: i64 = 10;
const CATEGORIES: [&str; 4] = ["bug", "account", "player", "other"];

#[derive(Debug, Deserialize)]
pub struct ReportRequest {
    pub category: String,
    pub message: String,
    pub app_version: Option<String>,
    pub device: Option<String>,
    pub log: Option<String>,
}

fn clip(text: Option<String>, max: usize) -> Option<String> {
    text.map(|t| t.chars().take(max).collect::<String>())
        .filter(|t| !t.trim().is_empty())
}

pub async fn report(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<ReportRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let me = current_user(&state, &headers).await?.id;
    if !CATEGORIES.contains(&request.category.as_str()) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_category",
            "category is bug, account, player or other",
        ));
    }
    let message = request.message.trim();
    if message.is_empty() || message.chars().count() > 2000 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_message",
            "say what happened, in up to 2000 characters",
        ));
    }
    let (recent,): (i64,) = sqlx::query_as(
        "select count(*) from support_reports where user_id = $1 and created_at > now() - interval '24 hours'",
    )
    .bind(me)
    .fetch_one(&state.db)
    .await
    .map_err(crate::store::StoreError::from)?;
    if recent >= DAILY_LIMIT {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_reports",
            "you have sent a lot of reports today; we are reading them",
        ));
    }
    // The newest 16 KB of the log, measured in bytes as the column's check is.
    let log = request.log.filter(|l| !l.trim().is_empty()).map(|l| {
        let mut start = l.len().saturating_sub(16_384);
        while !l.is_char_boundary(start) {
            start += 1;
        }
        l[start..].to_string()
    });
    let (id,): (i64,) = sqlx::query_as(
        "insert into support_reports (user_id, category, message, app_version, device, log_tail) \
         values ($1, $2, $3, $4, $5, $6) returning id",
    )
    .bind(me)
    .bind(&request.category)
    .bind(message)
    .bind(clip(request.app_version, 40))
    .bind(clip(request.device, 120))
    .bind(log)
    .fetch_one(&state.db)
    .await
    .map_err(crate::store::StoreError::from)?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}
