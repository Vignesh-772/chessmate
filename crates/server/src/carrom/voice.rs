//! Voice in friendly rooms (owner's items 3–4 of 3 October 2026).
//!
//! As with chess (ADR 0008), audio never touches this server: LiveKit carries
//! it, and all this does is mint a short-lived token for one member of one
//! room. Carrom shares ChessMate's LiveKit project, so its rooms are named
//! `carrom-room-…` and can never be joined with a chess token, or the reverse.
//!
//! Membership is checked here, not trusted to the app: only someone the
//! database has in that room, while it is open, gets a token for it. The age
//! rule is the shared one, so an under-13 account gets no voice at all.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use super::CarromState;
use super::api::{caller, require_flag};
use super::config::flag;
use super::store;
use crate::api::ApiError;
use crate::voice::{LiveKit, VoiceError};

/// The LiveKit project voice runs on.
pub struct Voice {
    livekit: LiveKit,
    url: String,
}

impl Voice {
    #[must_use]
    pub fn new(url: impl Into<String>, api_key: &str, api_secret: &str) -> Self {
        Self {
            livekit: LiveKit::new(api_key, api_secret),
            url: url.into(),
        }
    }

    /// From `CARROM_LIVEKIT_URL`, `CARROM_LIVEKIT_API_KEY` and
    /// `CARROM_LIVEKIT_API_SECRET`. Carrom's own names, although they hold
    /// ChessMate's project today: this binary also boots chess, which reads the
    /// unprefixed ones, and the two apps must be movable apart.
    ///
    /// Any of the three missing means no voice: a token LiveKit would reject
    /// is a worse failure than saying plainly that voice is not set up.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let get = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        match (
            get("CARROM_LIVEKIT_URL"),
            get("CARROM_LIVEKIT_API_KEY"),
            get("CARROM_LIVEKIT_API_SECRET"),
        ) {
            (Some(url), Some(key), Some(secret)) => Some(Self::new(url, &key, &secret)),
            _ => {
                tracing::warn!("CARROM_LIVEKIT_* not set — carrom voice is disabled");
                None
            }
        }
    }
}

/// The LiveKit room of one carrom room.
#[must_use]
pub fn room_name(room: Uuid) -> String {
    format!("carrom-room-{room}")
}

/// `POST /rooms/{id}/voice`: a token to join that room's voice.
///
/// The identity is the member's `public_id`, which is how the room's members
/// already know each other (`room_update`), so the app can put a speaking ring
/// on the right portrait without another lookup.
pub async fn token(
    State(state): State<CarromState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let me = caller(&state, &headers)?;
    require_flag(&state, flag::VOICE).await?;
    let Some(voice) = state.voice.as_deref() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "voice_not_configured",
            "voice is not set up on this server",
        ));
    };
    let in_room = store::room(&state.db, id)
        .await?
        .is_some_and(|room| room.open && room.members.contains(&me));
    if !in_room {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_room",
            "you are not in that room",
        ));
    }
    let user = crate::store::user(&state.db, me).await?.ok_or_else(|| {
        ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "unknown account")
    })?;
    let room = room_name(id);
    let token = voice
        .livekit
        .room_token(
            &room,
            &user.public_id,
            &user.display_name,
            user.age_bracket,
            true,
        )
        .map_err(|error| match error {
            VoiceError::NotPermitted => ApiError::new(
                StatusCode::FORBIDDEN,
                "voice_not_permitted",
                "this account cannot use voice chat",
            ),
            VoiceError::Disabled | VoiceError::Minting => ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "could not mint a voice token",
            ),
        })?;
    Ok(Json(
        json!({ "url": voice.url, "token": token, "room": room }),
    ))
}
