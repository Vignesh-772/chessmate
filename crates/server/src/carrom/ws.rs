//! `GET /carrom/v1/ws`: authenticate, then shuttle frames between one socket
//! and the hub. Every rule is the hub's; this file only owns what a socket
//! has and the hub must not: the idle timer and the flood limit.

use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::Response;
use carrom_core::wire::{ClientMsg, close_code};
use futures_util::{SinkExt as _, StreamExt as _};
use serde::Deserialize;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::CarromState;
use super::config::{Gate, flag};
use super::hub::{Features, Profile};
pub use super::live::Live;
use super::live::{Frame, now_ms, run};
use super::versions::Rules;
use super::{rooms, tournaments};
use crate::config::Platform;

/// A socket that has said nothing for this long is closed. The client pings
/// every 15 s, so this is three missed pings: a dead phone, not a slow one.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(45);

/// Messages a connection may send per second, sustained, and in a burst. Aim
/// frames alone are ten a second; this leaves room for everything else and
/// none for a flood.
const RATE_PER_SECOND: f64 = 20.0;
const RATE_BURST: f64 = 40.0;
/// Dropped messages tolerated before the socket is closed as abusive.
const DROPS_BEFORE_CLOSE: u32 = 200;

#[derive(Debug, Deserialize)]
pub struct Connect {
    pub token: String,
    pub platform: Option<String>,
    pub build: Option<u32>,
    /// The rules version the app plays. Absent from every build before
    /// versions, which play rules 1 (api.md, "Rules versions").
    pub rules: Option<u32>,
    /// What the app can show beyond every build, comma-separated (api.md,
    /// "Realtime"). Absent from every build before tournament rooms.
    pub features: Option<String>,
}

pub async fn handler(
    ws: WebSocketUpgrade,
    State(state): State<CarromState>,
    Query(connect): Query<Connect>,
) -> Response {
    // The version gate applies to the socket as much as to REST: a build too
    // old for the protocol must not reach the game loop at all.
    if let (Some(platform), Some(build)) = (
        connect.platform.as_deref().and_then(Platform::parse),
        connect.build,
    ) && state.config.current().await.gate(platform, build) == Gate::UpdateRequired
    {
        return refuse(ws, close_code::UPDATE_REQUIRED, "update required");
    }
    // After the build floor, so a build that fails both is told to update.
    // Its own close code, not 4001: the build may be current and this server
    // the one behind, which the reason's numbers tell apart.
    let rules = match Rules::named(connect.rules) {
        Ok(rules) => rules,
        Err(unsupported) => {
            return refuse(
                ws,
                close_code::RULES_UNSUPPORTED,
                unsupported.close_reason(),
            );
        }
    };
    let claims = match state.jwt.verify_access(&connect.token) {
        Ok(claims) => claims,
        Err(crate::auth::jwt::TokenError::WrongApp { .. }) => {
            return refuse(ws, close_code::SESSION_EXPIRED, "wrong_app");
        }
        Err(_) => return refuse(ws, close_code::SESSION_EXPIRED, "sign in again"),
    };
    let user = claims.sub;
    let Ok(Some(account)) = crate::store::user(&state.db, user).await else {
        // Deleted, or inside its deletion grace: the session is over.
        return refuse(ws, close_code::SESSION_EXPIRED, "sign in again");
    };
    if restricted(&state, user).await {
        return refuse(ws, close_code::RESTRICTED, "restricted");
    }
    let striker_skin = super::store::equipped(&state.db, user)
        .await
        .ok()
        .and_then(|e| e.striker);
    let profile = Profile {
        public_id: account.public_id,
        name: account.display_name,
        striker_skin,
        tournament_trophies: tournaments::trophies(&state.db, user).await.unwrap_or(0),
    };
    let features = Features::named(connect.features.as_deref());
    ws.on_upgrade(move |socket| serve(socket, state, user, profile, rules, features))
}

async fn restricted(state: &CarromState, user: Uuid) -> bool {
    let row: Result<Option<(bool,)>, sqlx::Error> =
        sqlx::query_as("select coalesce(restricted_until > now(), false) from users where id = $1")
            .bind(user)
            .fetch_optional(&state.db)
            .await;
    matches!(row, Ok(Some((true,))))
}

fn refuse(ws: WebSocketUpgrade, code: u16, reason: impl Into<String>) -> Response {
    let reason = reason.into();
    ws.on_upgrade(move |mut socket| async move {
        let _ = socket
            .send(Message::Close(Some(CloseFrame {
                code,
                reason: reason.into(),
            })))
            .await;
    })
}

/// A token bucket per connection.
struct Bucket {
    tokens: f64,
    at_ms: u64,
    dropped: u32,
}

impl Bucket {
    fn allow(&mut self, now: u64) -> bool {
        let elapsed = now.saturating_sub(self.at_ms) as f64 / 1000.0;
        self.at_ms = now;
        self.tokens = (self.tokens + elapsed * RATE_PER_SECOND).min(RATE_BURST);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            self.dropped += 1;
            false
        }
    }
}

async fn serve(
    socket: WebSocket,
    state: CarromState,
    user: Uuid,
    profile: Profile,
    rules: Rules,
    features: Features,
) {
    let (mut sink, mut stream) = socket.split();
    let conn = state.live.next_conn();
    let (tx, mut rx) = mpsc::unbounded_channel::<Frame>();
    state.live.sockets.add(conn, tx).await;

    let writer = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            let message = match frame {
                Frame::Text(text) => Message::Text(text.into()),
                Frame::Close(code, reason) => {
                    let _ = sink
                        .send(Message::Close(Some(CloseFrame {
                            code,
                            reason: reason.into(),
                        })))
                        .await;
                    break;
                }
            };
            if sink.send(message).await.is_err() {
                break;
            }
        }
    });

    // A tournament room the hub lost to a restart is rebuilt from the
    // database first, so the member finds it as it stands: abandoned, with
    // its results (api.md, "The card, the record and restarts").
    rooms::restore_tournament_rooms(&state, user).await;
    // Registered before the hub hears of it, so the state_resume it answers
    // with has somewhere to go.
    run(&state, |hub| {
        hub.connect(user, conn, profile, rules, features, now_ms())
    })
    .await;

    let mut bucket = Bucket {
        tokens: RATE_BURST,
        at_ms: now_ms(),
        dropped: 0,
    };
    loop {
        let next = tokio::time::timeout(IDLE_TIMEOUT, stream.next()).await;
        let message = match next {
            Ok(Some(Ok(message))) => message,
            // Silent too long: say so, then drop it.
            Err(_) => {
                state.live.close(conn, 1001, "idle").await;
                break;
            }
            Ok(Some(Err(_)) | None) => break,
        };
        let text = match message {
            Message::Text(text) => text,
            Message::Close(_) => break,
            // Transport pings count as signs of life; nothing else to do.
            _ => continue,
        };
        if !bucket.allow(now_ms()) {
            if bucket.dropped >= DROPS_BEFORE_CLOSE {
                state.live.close(conn, 1008, "rate_limited").await;
                break;
            }
            continue;
        }
        // Unknown message types are ignored, not fatal: a newer client must not
        // be disconnected by an older server.
        let Ok(msg) = serde_json::from_str::<ClientMsg>(&text) else {
            continue;
        };
        // A start is judged on the flag as served now, not as the caretaker
        // last copied it.
        let open = match msg {
            ClientMsg::RoomStart { .. } => {
                Some(state.config.current().await.flag(flag::TOURNAMENTS))
            }
            _ => None,
        };
        run(&state, |hub| {
            if let Some(open) = open {
                hub.set_tournaments_open(open);
            }
            hub.handle(user, conn, msg, now_ms())
        })
        .await;
    }

    state.live.sockets.remove(conn).await;
    run(&state, |hub| hub.disconnect(user, conn, now_ms())).await;
    // Give the writer a moment to flush a close frame, then stop it.
    let _ = tokio::time::timeout(Duration::from_millis(200), writer).await;
}
