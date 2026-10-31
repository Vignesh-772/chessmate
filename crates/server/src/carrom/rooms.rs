//! Private rooms over REST. The database holds who is in a room; the hub
//! mirrors it as a lobby and pushes `room_update` to everyone in it.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use carrom_core::Mode;
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::CarromState;
use super::api::{caller, caller_rules, require_flag, rules_mismatch};
use super::config::flag;
use super::hub::{Profile, RoomClosed, RoomSnapshot};
use super::live::run;
use super::store::{self, Join, Leave, Room};
use super::versions::Rules;
use crate::api::{ApiError, ApiJson};

#[derive(Debug, Deserialize)]
pub struct CreateRoom {
    pub seats: u8,
    pub mode: Mode,
}

#[derive(Debug, Deserialize)]
pub struct JoinRoom {
    pub code: String,
}

/// The hub's copy of a room, or `None` for one it cannot play: a mode
/// carrom-core does not know, or a rules version this server no longer plays.
pub(super) fn snapshot(room: &Room) -> Option<RoomSnapshot> {
    Some(RoomSnapshot {
        id: room.id,
        code: room.code.clone(),
        host: room.host_id,
        seats: room.seats,
        mode: serde_json::from_value(json!(room.mode)).ok()?,
        members: room.members.clone(),
        rules: Rules::named(Some(room.rules)).ok()?,
    })
}

pub(super) async fn profiles(state: &CarromState, members: &[Uuid]) -> Vec<(Uuid, Profile)> {
    let mut out = Vec::new();
    for &id in members {
        if let Ok(Some(user)) = crate::store::user(&state.db, id).await {
            let striker_skin = store::equipped(&state.db, id)
                .await
                .ok()
                .and_then(|e| e.striker);
            out.push((
                id,
                Profile {
                    public_id: user.public_id,
                    name: user.display_name,
                    striker_skin,
                },
            ));
        }
    }
    out
}

/// Tells the hub what the database now says about a room.
async fn mirror(state: &CarromState, outcome: Leave) {
    match outcome {
        Leave::Closed(room) => run(state, |hub| hub.close_room(room.id, RoomClosed::Emptied)).await,
        Leave::Left(room) => sync(state, &room).await,
        Leave::NotMember => {}
    }
}

async fn sync(state: &CarromState, room: &Room) {
    let Some(snapshot) = snapshot(room) else {
        tracing::error!(room = %room.id, mode = %room.mode, rules = room.rules, "room has a mode or rules version this server does not play");
        return;
    };
    let profiles = profiles(state, &room.members).await;
    run(state, |hub| hub.sync_room(snapshot, profiles)).await;
}

/// Leaves every other open room: a player is in one lobby at a time.
async fn leave_others(state: &CarromState, user: Uuid, keep: Option<Uuid>) -> Result<(), ApiError> {
    for room_id in store::open_rooms_of(&state.db, user).await? {
        if Some(room_id) != keep {
            let outcome = store::leave_room(&state.db, room_id, user).await?;
            mirror(state, outcome).await;
        }
    }
    Ok(())
}

pub async fn create(
    State(state): State<CarromState>,
    headers: HeaderMap,
    uri: Uri,
    ApiJson(request): ApiJson<CreateRoom>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let host = caller(&state, &headers)?;
    let config = require_flag(&state, flag::ROOMS).await?;
    // The room plays the version of the app that opens it.
    let rules = caller_rules(&headers, &uri)?;
    // Seats and mode must be playable together on that version: 3 seats are
    // Freestyle only, and rules 1 has no three-player game at all.
    if !rules.supports(request.mode, request.seats) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_seats",
            if rules.supports(Mode::Freestyle, 3) {
                "a room has 2 or 4 seats, or 3 for Freestyle"
            } else {
                "a room has 2 or 4 seats"
            },
        ));
    }
    // Creating a room is free; each match uses one of the host's room cards
    // when it starts (the owner's rule of 3 October 2026).
    leave_others(&state, host, None).await?;
    let mode = serde_json::to_value(request.mode)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "freestyle".to_owned());
    // Only the first expiry: every game that starts or ends in the room
    // pushes it another `rooms.idle_minutes` on, and one in play never ends.
    let expires_at = Utc::now() + config.room_ttl();
    let room = store::create_room(
        &state.db,
        host,
        request.seats,
        &mode,
        rules.number(),
        expires_at,
    )
    .await?;
    sync(&state, &room).await;
    Ok(Json(
        json!({ "room_id": room.id, "code": room.code, "expires_at": room.expires_at }),
    ))
}

pub async fn join(
    State(state): State<CarromState>,
    headers: HeaderMap,
    uri: Uri,
    ApiJson(request): ApiJson<JoinRoom>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let me = caller(&state, &headers)?;
    require_flag(&state, flag::ROOMS).await?;
    let rules = caller_rules(&headers, &uri)?;
    if state.live.hub.lock().await.is_playing(me) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_playing",
            "finish or resign your game first",
        ));
    }
    let room = match store::join_room(&state.db, request.code.trim(), me, rules.number()).await? {
        Join::Joined(room) | Join::AlreadyIn(room) => room,
        Join::OtherRules(room) => {
            // Players on different versions never share a game, so the seat
            // is not taken: the numbers say who has to update.
            let message = if rules.number() < room.rules {
                "This room is on a newer version of Carrom Guys. Update the app to join it."
            } else {
                "This room is on an older version of Carrom Guys. Ask the host to update the app."
            };
            return Err(rules_mismatch(room.rules, rules.number(), message));
        }
        Join::Full => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "room_full",
                "every seat in that room is taken",
            ));
        }
        Join::NotFound => {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "no_such_room",
                "that code is not open; check it or ask for a new one",
            ));
        }
    };
    if state.live.hub.lock().await.room_in_play(room.id) {
        // Take the seat back: a game in progress has no room for a newcomer.
        let _ = store::leave_room(&state.db, room.id, me).await;
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_playing",
            "that room's game has already started",
        ));
    }
    leave_others(&state, me, Some(room.id)).await?;
    sync(&state, &room).await;
    Ok(Json(json!({ "room_id": room.id, "code": room.code })))
}

/// The host closes the room; anyone else leaves it.
pub async fn leave(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let me = caller(&state, &headers)?;
    if state.live.hub.lock().await.room_in_play(id) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_playing",
            "resign the game before leaving the room",
        ));
    }
    match store::leave_room(&state.db, id, me).await? {
        Leave::NotMember => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_room",
            "you are not in that room",
        )),
        outcome => {
            mirror(&state, outcome).await;
            Ok(StatusCode::NO_CONTENT)
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct HostRequest {
    /// The member who becomes host.
    pub public_id: String,
}

/// The host hands the room to another member (owner's rule: the host can swap).
pub async fn set_host(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    ApiJson(request): ApiJson<HostRequest>,
) -> Result<StatusCode, ApiError> {
    let me = caller(&state, &headers)?;
    let target = crate::store::user_by_public_id(&state.db, &request.public_id)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "no_such_player",
                "that player is not in the room",
            )
        })?;
    match store::set_room_host(&state.db, id, me, target.id).await? {
        Some(room) => {
            sync(&state, &room).await;
            Ok(StatusCode::NO_CONTENT)
        }
        None => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "not_host",
            "only the host can hand the room to someone in it",
        )),
    }
}
