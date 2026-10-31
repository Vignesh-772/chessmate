//! Friends (owner's item 14) and the notification inbox (item 13).
//! Friends are added by their 6-character public id; a request becomes a
//! friendship when accepted. Every notification lands in the inbox and is
//! mirrored to the phone's push token when one is registered.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::CarromState;
use super::api::current_user;
use crate::api::{ApiError, ApiJson};
use crate::auth::jwt::AgeBracket;
use crate::store::StoreError;

pub const MAX_FRIENDS: i64 = 200;
const DAILY_REQUESTS: i64 = 30;

fn db(e: sqlx::Error) -> ApiError {
    ApiError::from(StoreError::from(e))
}

/// Puts a notification in the inbox. Push delivery (FCM) reads the inbox's new
/// rows; nothing here waits on a phone.
pub async fn notify(
    pool: &PgPool,
    user: Uuid,
    kind: &str,
    title: &str,
    body: &str,
    data: Value,
) -> Result<(), StoreError> {
    sqlx::query(
        "insert into notifications (user_id, kind, title, body, data) values ($1, $2, $3, $4, $5)",
    )
    .bind(user)
    .bind(kind)
    .bind(title)
    .bind(body)
    .bind(data)
    .execute(pool)
    .await?;
    super::push::send(pool, user, title, body).await;
    Ok(())
}

async fn are_friends(pool: &PgPool, a: Uuid, b: Uuid) -> Result<bool, ApiError> {
    let (yes,): (bool,) = sqlx::query_as(
        "select exists (select 1 from friendships where user_id = $1 and friend_id = $2)",
    )
    .bind(a)
    .bind(b)
    .fetch_one(pool)
    .await
    .map_err(db)?;
    Ok(yes)
}

type PersonRow = (Uuid, String, String, Option<String>, i64);
type RequestRow = (i64, String, String, Option<String>, DateTime<Utc>);
type NotificationRow = (
    i64,
    String,
    String,
    String,
    Value,
    Option<DateTime<Utc>>,
    DateTime<Utc>,
);

pub async fn list(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    // Trophies are counted from the tournaments each friend won.
    let friends: Vec<PersonRow> = sqlx::query_as(
        "select u.id, u.public_id, u.display_name, p.avatar, \
                (select count(*) from tournaments t where t.champion_id = u.id and t.status = 'finished') \
         from friendships f join users u on u.id = f.friend_id \
         left join profiles p on p.user_id = u.id where f.user_id = $1 order by u.display_name",
    )
    .bind(me)
    .fetch_all(&state.db)
    .await
    .map_err(db)?;
    let incoming: Vec<RequestRow> = sqlx::query_as(
        "select r.id, u.public_id, u.display_name, p.avatar, r.created_at from friend_requests r join users u on u.id = r.from_user \
         left join profiles p on p.user_id = u.id where r.to_user = $1 and r.status = 'pending' order by r.created_at desc",
    )
    .bind(me)
    .fetch_all(&state.db)
    .await
    .map_err(db)?;
    let outgoing: Vec<(i64, String, String)> = sqlx::query_as(
        "select r.id, u.public_id, u.display_name from friend_requests r join users u on u.id = r.to_user \
         where r.from_user = $1 and r.status = 'pending' order by r.created_at desc",
    )
    .bind(me)
    .fetch_all(&state.db)
    .await
    .map_err(db)?;
    let hub = state.live.hub.lock().await;
    Ok(Json(json!({
        "friends": friends.into_iter().map(|(id, public_id, name, avatar, trophies)| json!({
            "public_id": public_id, "name": name, "avatar": avatar,
            "online": hub.is_online(id), "playing": hub.is_playing(id),
            "tournament_trophies": trophies,
        })).collect::<Vec<_>>(),
        "requests_in": incoming.into_iter().map(|(id, public_id, name, avatar, at)| json!({
            "id": id, "public_id": public_id, "name": name, "avatar": avatar, "created_at": at,
        })).collect::<Vec<_>>(),
        "requests_out": outgoing.into_iter().map(|(id, public_id, name)| json!({"id": id, "public_id": public_id, "name": name})).collect::<Vec<_>>(),
    })))
}

#[derive(Debug, Deserialize)]
pub struct ToPlayer {
    pub public_id: String,
}

async fn befriend(pool: &PgPool, a: Uuid, b: Uuid) -> Result<(), ApiError> {
    sqlx::query("insert into friendships (user_id, friend_id) values ($1, $2), ($2, $1) on conflict do nothing")
        .bind(a)
        .bind(b)
        .execute(pool)
        .await
        .map_err(db)?;
    Ok(())
}

pub async fn request(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(to): ApiJson<ToPlayer>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let me = current_user(&state, &headers).await?;
    // Children's accounts do not make contact with strangers.
    if matches!(me.age_bracket, AgeBracket::Under13) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "social_locked",
            "friends are not available on this account",
        ));
    }
    let target = crate::store::user_by_public_id(&state.db, to.public_id.trim())
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "no_such_player",
                "no player has that code",
            )
        })?;
    if target.id == me.id {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "cannot_befriend_self",
            "that is your own code",
        ));
    }
    if matches!(target.age_bracket, AgeBracket::Under13) {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_player",
            "no player has that code",
        ));
    }
    if are_friends(&state.db, me.id, target.id).await? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_friends",
            "you are already friends",
        ));
    }
    // They asked first: this request accepts theirs.
    let theirs: Option<(i64,)> = sqlx::query_as(
        "update friend_requests set status = 'accepted' where from_user = $1 and to_user = $2 and status = 'pending' returning id",
    )
    .bind(target.id)
    .bind(me.id)
    .fetch_optional(&state.db)
    .await
    .map_err(db)?;
    if theirs.is_some() {
        befriend(&state.db, me.id, target.id).await?;
        notify(
            &state.db,
            target.id,
            "friend_accepted",
            "New friend",
            &format!("{} is now your friend", me.display_name),
            json!({"public_id": me.public_id}),
        )
        .await?;
        return Ok((StatusCode::OK, Json(json!({"friends": true}))));
    }
    let (count, sent_today): (i64, i64) = sqlx::query_as(
        "select (select count(*) from friendships where user_id = $1), \
                (select count(*) from friend_requests where from_user = $1 and created_at > now() - interval '24 hours')",
    )
    .bind(me.id)
    .fetch_one(&state.db)
    .await
    .map_err(db)?;
    if count >= MAX_FRIENDS {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "too_many_friends",
            "your friends list is full",
        ));
    }
    if sent_today >= DAILY_REQUESTS {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_requests",
            "that is a lot of requests for one day",
        ));
    }
    let id: Option<(i64,)> = sqlx::query_as(
        "insert into friend_requests (from_user, to_user) values ($1, $2) on conflict do nothing returning id",
    )
    .bind(me.id)
    .bind(target.id)
    .fetch_optional(&state.db)
    .await
    .map_err(db)?;
    let Some((id,)) = id else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_requested",
            "your request is waiting for them",
        ));
    };
    notify(
        &state.db,
        target.id,
        "friend_request",
        "Friend request",
        &format!("{} wants to be your friend", me.display_name),
        json!({"request_id": id, "public_id": me.public_id}),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({"id": id}))))
}

async fn answer(
    state: &CarromState,
    headers: &HeaderMap,
    id: i64,
    accept: bool,
) -> Result<StatusCode, ApiError> {
    let me = current_user(state, headers).await?;
    let row: Option<(Uuid,)> = sqlx::query_as(
        "update friend_requests set status = $3 where id = $1 and to_user = $2 and status = 'pending' returning from_user",
    )
    .bind(id)
    .bind(me.id)
    .bind(if accept { "accepted" } else { "declined" })
    .fetch_optional(&state.db)
    .await
    .map_err(db)?;
    let Some((from,)) = row else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_request",
            "that request is not waiting for you",
        ));
    };
    if accept {
        befriend(&state.db, me.id, from).await?;
        notify(
            &state.db,
            from,
            "friend_accepted",
            "New friend",
            &format!("{} accepted your request", me.display_name),
            json!({"public_id": me.public_id}),
        )
        .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn accept(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    answer(&state, &headers, id, true).await
}

pub async fn decline(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    answer(&state, &headers, id, false).await
}

pub async fn remove(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(public_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let Some(other) = crate::store::user_by_public_id(&state.db, &public_id).await? else {
        return Ok(StatusCode::NO_CONTENT);
    };
    sqlx::query("delete from friendships where (user_id = $1 and friend_id = $2) or (user_id = $2 and friend_id = $1)")
        .bind(me)
        .bind(other.id)
        .execute(&state.db)
        .await
        .map_err(db)?;
    Ok(StatusCode::NO_CONTENT)
}

/// A room member invites a friend: the friend gets a notification with the code.
pub async fn invite(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(room_id): Path<Uuid>,
    ApiJson(to): ApiJson<ToPlayer>,
) -> Result<StatusCode, ApiError> {
    let me = current_user(&state, &headers).await?;
    let friend = crate::store::user_by_public_id(&state.db, &to.public_id)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "no_such_player",
                "no player has that code",
            )
        })?;
    if !are_friends(&state.db, me.id, friend.id).await? {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "not_friends",
            "you can invite your friends",
        ));
    }
    let room: Option<(String, String)> = sqlx::query_as(
        "select code, kind from rooms where id = $1 and status = 'open' and $2 = any(members)",
    )
    .bind(room_id)
    .bind(me.id)
    .fetch_optional(&state.db)
    .await
    .map_err(db)?;
    let Some((code, kind)) = room else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_room",
            "you are not in that room",
        ));
    };
    notify(
        &state.db,
        friend.id,
        "room_invite",
        "Room invite",
        &format!("{} invited you to room {code}", me.display_name),
        // The app says "tournament" before following it; an older one is
        // refused at the join with words that tell it to update.
        json!({"room_id": room_id, "code": code, "kind": kind}),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct InboxQuery {
    pub limit: Option<i64>,
}

pub async fn inbox(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Query(q): Query<InboxQuery>,
) -> Result<Json<Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let rows: Vec<NotificationRow> = sqlx::query_as(
        "select id, kind, title, body, data, read_at, created_at from notifications where user_id = $1 order by created_at desc limit $2",
    )
    .bind(me)
    .bind(q.limit.unwrap_or(50).clamp(1, 100))
    .fetch_all(&state.db)
    .await
    .map_err(db)?;
    let unread = rows.iter().filter(|r| r.5.is_none()).count();
    Ok(Json(json!({
        "unread": unread,
        "notifications": rows.into_iter().map(|(id, kind, title, body, data, read, at)| json!({
            "id": id, "kind": kind, "title": title, "body": body, "data": data, "read": read.is_some(), "created_at": at,
        })).collect::<Vec<_>>(),
    })))
}

pub async fn mark_read(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    sqlx::query("update notifications set read_at = now() where user_id = $1 and read_at is null")
        .bind(me)
        .execute(&state.db)
        .await
        .map_err(db)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct PushToken {
    pub token: String,
    pub platform: Option<String>,
}

pub async fn register_push(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(t): ApiJson<PushToken>,
) -> Result<StatusCode, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let token = t.token.trim();
    if token.is_empty() || token.len() > 4096 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_token",
            "not a push token",
        ));
    }
    sqlx::query(
        "insert into push_tokens (token, user_id, platform) values ($1, $2, $3) \
         on conflict (token) do update set user_id = excluded.user_id, platform = excluded.platform, last_seen_at = now()",
    )
    .bind(token)
    .bind(me)
    .bind(t.platform.as_deref().unwrap_or("android"))
    .execute(&state.db)
    .await
    .map_err(db)?;
    Ok(StatusCode::NO_CONTENT)
}
