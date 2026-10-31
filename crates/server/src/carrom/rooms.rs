//! Private rooms over REST. The database holds who is in a room; the hub
//! mirrors it as a lobby and pushes `room_update` to everyone in it. A room
//! is friendly or a tournament's (carrom-guys docs/api.md, "Tournament
//! rooms").

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use carrom_core::Mode;
use carrom_core::bracket::{MAX_ENTRANTS, MIN_ENTRANTS};
use carrom_core::wire::RoomKind;
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::CarromState;
use super::api::{caller, caller_features, caller_rules, require_flag, rules_mismatch};
use super::config::flag;
use super::hub::{Profile, RoomClosed, RoomSnapshot};
use super::live::{now_ms, run};
use super::store::{self, Join, Leave, NewRoom, Room, room_kind_name, room_kind_named};
use super::tournaments;
use super::versions::Rules;
use crate::api::{ApiError, ApiJson};

#[derive(Debug, Deserialize)]
pub struct CreateRoom {
    pub seats: u8,
    pub mode: Mode,
    /// `friendly` (absent) or `tournament`.
    pub kind: Option<String>,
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
        kind: room.kind,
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
                    tournament_trophies: tournaments::trophies(&state.db, id).await.unwrap_or(0),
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
    // A tournament room shows its last tournament, which a lobby rebuilt
    // after a restart knows only from the database.
    let last = match room.kind {
        RoomKind::Tournament => tournaments::last_view(&state.db, room.id)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(%error, room = %room.id, "could not read a room's last tournament");
                None
            }),
        RoomKind::Friendly => None,
    };
    run(state, |hub| {
        hub.sync_room_with(snapshot, profiles, last, now_ms())
    })
    .await;
}

/// Rebuilds, from the database, every open tournament room of `user`'s that
/// the hub does not hold: after a restart a member reconnecting finds the
/// room and its last tournament as they stand, not nothing. Friendly rooms
/// still wait for the next change to them (docs/carrom.md, "Known gaps").
pub(super) async fn restore_tournament_rooms(state: &CarromState, user: Uuid) {
    let Ok(ids) = store::open_rooms_of(&state.db, user).await else {
        return;
    };
    for id in ids {
        if state.live.hub.lock().await.has_lobby(id) {
            continue;
        }
        if let Ok(Some(room)) = store::room(&state.db, id).await
            && room.kind == RoomKind::Tournament
        {
            sync(state, &room).await;
        }
    }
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
    let Some(kind) = room_kind_named(request.kind.as_deref()) else {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_kind",
            "a room is friendly or a tournament",
        ));
    };
    if kind == RoomKind::Tournament {
        require_flag(&state, flag::TOURNAMENTS).await?;
    }
    // The room plays the version of the app that opens it.
    let rules = caller_rules(&headers, &uri)?;
    // A tournament's matches are 1 against 1, which every version and mode
    // deals; its seats are how many may enter.
    if kind == RoomKind::Tournament && !(MIN_ENTRANTS..=MAX_ENTRANTS).contains(&request.seats) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_seats",
            "a tournament has 3 to 8 players",
        ));
    }
    // Seats and mode must be playable together on that version: 3 seats are
    // Freestyle only, and rules 1 has no three-player game at all.
    if kind == RoomKind::Friendly && !rules.supports(request.mode, request.seats) {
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
        &NewRoom {
            host,
            seats: request.seats,
            mode: &mode,
            rules: rules.number(),
            kind,
            expires_at,
        },
    )
    .await?;
    sync(&state, &room).await;
    Ok(Json(json!({
        "room_id": room.id, "code": room.code, "expires_at": room.expires_at,
        "kind": room_kind_name(room.kind),
    })))
}

/// A tournament room's own refusals of a join, in the contract's order
/// (api.md, "REST"): an app without its screens first, whatever else is
/// wrong, because an update fixes everything else too; then the flag; then
/// a tournament already under way.
async fn why_not_join_tournament(
    state: &CarromState,
    headers: &HeaderMap,
    uri: &Uri,
    room: &Room,
    me: Uuid,
) -> Result<(), ApiError> {
    if !caller_features(headers, uri).tournaments {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "room_needs_update",
            "This is a tournament room. Update Carrom Guys to join it.",
        ));
    }
    require_flag(state, flag::TOURNAMENTS).await?;
    if !room.members.contains(&me) && state.live.hub.lock().await.tournament_running(room.id) {
        return Err(tournament_started());
    }
    Ok(())
}

fn tournament_started() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "tournament_started",
        "That tournament has already started.",
    )
}

pub async fn join(
    State(state): State<CarromState>,
    headers: HeaderMap,
    uri: Uri,
    ApiJson(request): ApiJson<JoinRoom>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let me = caller(&state, &headers)?;
    require_flag(&state, flag::ROOMS).await?;
    let code = request.code.trim();
    if let Some(room) = store::open_room_by_code(&state.db, code).await?
        && room.kind == RoomKind::Tournament
    {
        why_not_join_tournament(&state, &headers, &uri, &room, me).await?;
    }
    let rules = caller_rules(&headers, &uri)?;
    if state.live.hub.lock().await.is_playing(me) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_playing",
            "finish or resign your game first",
        ));
    }
    let (room, was_in) = match store::join_room(&state.db, code, me, rules.number()).await? {
        Join::Joined(room) => (room, false),
        Join::AlreadyIn(room) => (room, true),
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
    let (in_play, cup_running) = {
        let hub = state.live.hub.lock().await;
        (hub.room_in_play(room.id), hub.tournament_running(room.id))
    };
    if in_play {
        // Take the seat back: a game in progress has no room for a newcomer.
        let _ = store::leave_room(&state.db, room.id, me).await;
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_playing",
            "that room's game has already started",
        ));
    }
    if cup_running && !was_in {
        // It started between the check and the seat: nobody joins once it
        // has. An entrant joining again by code is simply still in.
        let _ = store::leave_room(&state.db, room.id, me).await;
        return Err(tournament_started());
    }
    leave_others(&state, me, Some(room.id)).await?;
    sync(&state, &room).await;
    Ok(Json(json!({
        "room_id": room.id, "code": room.code, "kind": room_kind_name(room.kind),
    })))
}

/// Leaves the room; the last one out closes it. A tournament room is always
/// left, even mid-match: that withdraws the player from its tournament.
pub async fn leave(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let me = caller(&state, &headers)?;
    // Only a friendly room's own game holds its players in it (`room_in_play`
    // is never true of a tournament room).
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
