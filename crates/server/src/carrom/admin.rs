//! The admin dashboard (owner's item 10): `GET /carrom/admin` serves one page;
//! everything it shows comes from `/carrom/v1/admin/*`, behind `ADMIN_TOKEN`
//! (header `x-admin-token`). Every change is written to `admin_actions`.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::CarromState;
use super::api::require_admin;
use super::live::{notify_wallet, run};
use super::store::{self, EconomyError, Posted};
use crate::api::{ApiError, ApiJson};
use crate::store::StoreError;

const PAGE: &str = include_str!("admin.html");

pub async fn page() -> impl IntoResponse {
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_FRAME_OPTIONS, "DENY"),
        ],
        Html(PAGE),
    )
}

fn db(e: sqlx::Error) -> ApiError {
    ApiError::from(StoreError::from(e))
}

async fn audit(
    state: &CarromState,
    action: &str,
    target: &str,
    detail: Value,
) -> Result<(), ApiError> {
    sqlx::query("insert into admin_actions (action, target, detail) values ($1, $2, $3)")
        .bind(action)
        .bind(target)
        .bind(detail)
        .execute(&state.db)
        .await
        .map_err(db)?;
    Ok(())
}

pub async fn overview(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_admin(&state, &headers)?;
    let (users, today, guests): (i64, i64, i64) = sqlx::query_as(
        "select count(*), count(*) filter (where created_at > now() - interval '24 hours'), count(*) filter (where is_guest) from users",
    )
    .fetch_one(&state.db)
    .await
    .map_err(db)?;
    let (coins, cards): (Option<i64>, Option<i64>) =
        sqlx::query_as("select sum(coins)::bigint, sum(room_cards)::bigint from wallets")
            .fetch_one(&state.db)
            .await
            .map_err(db)?;
    let (rooms,): (i64,) = sqlx::query_as("select count(*) from rooms where status = 'open'")
        .fetch_one(&state.db)
        .await
        .map_err(db)?;
    let (reports,): (i64,) =
        sqlx::query_as("select count(*) from support_reports where status = 'open'")
            .fetch_one(&state.db)
            .await
            .map_err(db)?;
    let (matches_today,): (i64,) =
        sqlx::query_as("select count(*) from matches where ended_at > now() - interval '24 hours'")
            .fetch_one(&state.db)
            .await
            .map_err(db)?;
    let hub = state.live.hub.lock().await;
    Ok(Json(json!({
        "users": users, "users_today": today, "guests": guests,
        "online_now": hub.online_count(), "live_matches": hub.live_matches().len(),
        "open_rooms": rooms, "open_reports": reports, "matches_today": matches_today,
        "coins_held": coins.unwrap_or(0), "room_cards_held": cards.unwrap_or(0),
    })))
}

#[derive(Debug, Deserialize)]
pub struct Search {
    pub q: Option<String>,
    pub limit: Option<i64>,
}

type UserRow = (
    Uuid,
    String,
    String,
    DateTime<Utc>,
    bool,
    String,
    i64,
    i64,
    i64,
    i64,
    i64,
);

pub async fn users(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Query(search): Query<Search>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&state, &headers)?;
    let q = search.q.unwrap_or_default().trim().to_string();
    let rows: Vec<UserRow> = sqlx::query_as(
        "select u.id, u.public_id, u.display_name, u.created_at, u.is_guest, u.age_bracket, \
                coalesce(w.coins, 0), coalesce(w.room_cards, 0), coalesce(p.xp_total, 0), \
                coalesce(p.games, 0), coalesce(p.wins, 0) \
         from users u left join wallets w on w.user_id = u.id left join progress p on p.user_id = u.id \
         where $1 = '' or u.public_id ilike $1 || '%' or u.display_name ilike '%' || $1 || '%' or u.id::text = $1 \
         order by u.created_at desc limit $2",
    )
    .bind(&q)
    .bind(search.limit.unwrap_or(50).clamp(1, 200))
    .fetch_all(&state.db)
    .await
    .map_err(db)?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, public_id, name, created, guest, age, coins, cards, xp, games, wins)| {
            json!({"id": id, "public_id": public_id, "name": name, "created_at": created, "guest": guest,
                   "age_bracket": age, "coins": coins, "room_cards": cards, "xp": xp, "games": games, "wins": wins})
        })
        .collect();
    Ok(Json(json!({ "users": list })))
}

pub async fn user(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&state, &headers)?;
    let progress = super::progress::snapshot(&state.db, id, Utc::now()).await?;
    let wallet = store::wallet(&state.db, id).await?;
    let ledger = store::recent_ledger(&state.db, id, 30).await?;
    let reports: Vec<(i64, String, String, String, DateTime<Utc>)> = sqlx::query_as(
        "select id, category, message, status, created_at from support_reports where user_id = $1 order by created_at desc limit 20",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await
    .map_err(db)?;
    let shared = store::device_siblings(&state.db, id).await?;
    Ok(Json(json!({
        "progress": progress, "wallet": wallet, "ledger": ledger, "shares_device_with": shared,
        "reports": reports.into_iter().map(|(rid, c, m, s, at)| json!({"id": rid, "category": c, "message": m, "status": s, "created_at": at})).collect::<Vec<_>>(),
    })))
}

#[derive(Debug, Deserialize)]
pub struct GrantRequest {
    #[serde(default)]
    pub coins: i64,
    #[serde(default)]
    pub room_cards: i64,
    pub reason: String,
    /// Sent by the page per click, so a double-submit pays once.
    pub idempotency_key: String,
}

pub async fn grant(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    ApiJson(request): ApiJson<GrantRequest>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&state, &headers)?;
    if (request.coins == 0 && request.room_cards == 0)
        || request.coins.abs() > 1_000_000
        || request.room_cards.abs() > 1_000
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_amount",
            "give between 1 and 1,000,000 coins or 1 and 1,000 room cards",
        ));
    }
    let reason = request.reason.trim();
    if reason.is_empty() || request.idempotency_key.len() > 80 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_reason",
            "say why, for the record",
        ));
    }
    let key = format!("admin:{}", request.idempotency_key);
    match store::admin_grant(
        &state.db,
        id,
        request.coins,
        request.room_cards,
        &key,
        reason,
    )
    .await
    {
        Ok(Posted::Applied) => {
            audit(
                &state,
                "grant",
                &id.to_string(),
                json!({"coins": request.coins, "room_cards": request.room_cards, "reason": reason}),
            )
            .await?;
            notify_wallet(&state, id).await;
        }
        Ok(Posted::Replayed) => {}
        Err(EconomyError::Insufficient) => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "insufficient",
                "that would take the balance below zero",
            ));
        }
        Err(EconomyError::Store(e)) => return Err(e.into()),
        Err(other) => {
            return Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                other.to_string(),
            ));
        }
    }
    Ok(Json(
        json!({ "wallet": store::wallet(&state.db, id).await? }),
    ))
}

type RoomRowView = (Uuid, String, Uuid, i16, String, Vec<Uuid>, DateTime<Utc>);

pub async fn rooms(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_admin(&state, &headers)?;
    let rows: Vec<RoomRowView> = sqlx::query_as(
        "select id, code, host_id, seats, mode, members, created_at from rooms where status = 'open' order by created_at desc limit 200",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db)?;
    let hub = state.live.hub.lock().await;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, code, host, seats, mode, members, created)| {
            json!({"id": id, "code": code, "host": host, "seats": seats, "mode": mode,
                   "members": members.len(), "in_play": hub.room_in_play(id), "created_at": created})
        })
        .collect();
    Ok(Json(json!({ "rooms": list })))
}

pub async fn close_room(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    require_admin(&state, &headers)?;
    let closed =
        sqlx::query("update rooms set status = 'closed' where id = $1 and status = 'open'")
            .bind(id)
            .execute(&state.db)
            .await
            .map_err(db)?;
    if closed.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_room",
            "that room is not open",
        ));
    }
    run(&state, |hub| hub.close_room(id)).await;
    audit(&state, "close_room", &id.to_string(), json!({})).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn matches(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_admin(&state, &headers)?;
    let live = state.live.hub.lock().await.live_matches();
    Ok(Json(json!({ "matches": live })))
}

#[derive(Debug, Deserialize)]
pub struct ReportFilter {
    pub status: Option<String>,
}

type ReportRow = (
    i64,
    Uuid,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    DateTime<Utc>,
);

pub async fn reports(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Query(filter): Query<ReportFilter>,
) -> Result<Json<Value>, ApiError> {
    require_admin(&state, &headers)?;
    let status = filter.status.unwrap_or_else(|| "open".into());
    let rows: Vec<ReportRow> = sqlx::query_as(
        "select r.id, r.user_id, u.public_id, r.category, r.message, r.app_version, r.device, r.log_tail, r.status, r.created_at \
         from support_reports r join users u on u.id = r.user_id where r.status = $1 order by r.created_at desc limit 200",
    )
    .bind(&status)
    .fetch_all(&state.db)
    .await
    .map_err(db)?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, user, public_id, category, message, version, device, log, st, at)| {
            json!({"id": id, "user": user, "public_id": public_id, "category": category, "message": message,
                   "app_version": version, "device": device, "log": log, "status": st, "created_at": at})
        })
        .collect();
    Ok(Json(json!({ "reports": list })))
}

pub async fn close_report(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    require_admin(&state, &headers)?;
    let done = sqlx::query(
        "update support_reports set status = 'closed' where id = $1 and status = 'open'",
    )
    .bind(id)
    .execute(&state.db)
    .await
    .map_err(db)?;
    if done.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_report",
            "that report is not open",
        ));
    }
    audit(&state, "close_report", &id.to_string(), json!({})).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn actions(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_admin(&state, &headers)?;
    let rows: Vec<(i64, String, String, Value, DateTime<Utc>)> = sqlx::query_as(
        "select id, action, target, detail, created_at from admin_actions order by created_at desc limit 100",
    )
    .fetch_all(&state.db)
    .await
    .map_err(db)?;
    Ok(Json(json!({
        "actions": rows.into_iter().map(|(id, a, t, d, at)| json!({"id": id, "action": a, "target": t, "detail": d, "created_at": at})).collect::<Vec<_>>()
    })))
}
