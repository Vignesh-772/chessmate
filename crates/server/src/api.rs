//! The HTTP surface.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::jwt::{ACCESS_TOKEN_TTL, AgeBracket, Jwt, RefreshToken};
use crate::auth::verifier::{DeviceVerifier, OidcVerifier, VerifiedIdentity, VerifyError};
use crate::config::{self, Gate, Platform};
use crate::store::{self, RefreshOutcome, StoreError};

/// The identity providers this deployment is configured for.
///
/// Google and Apple are optional so a development instance can run with no
/// credentials at all and still serve guests — the alternative is a server
/// nobody can start without secrets they do not have yet.
pub struct Verifiers {
    pub google: Option<OidcVerifier>,
    pub apple: Option<OidcVerifier>,
    pub device: DeviceVerifier,
}

impl Verifiers {
    pub fn verify(&self, provider: &str, token: &str) -> Result<VerifiedIdentity, VerifyError> {
        match provider {
            "google" => self
                .google
                .as_ref()
                .ok_or_else(|| VerifyError::UnknownProvider(provider.to_owned()))?
                .verify(token),
            "apple" => self
                .apple
                .as_ref()
                .ok_or_else(|| VerifyError::UnknownProvider(provider.to_owned()))?
                .verify(token),
            "device" => self.device.verify(token),
            other => Err(VerifyError::UnknownProvider(other.to_owned())),
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub cache: redis::Client,
    pub jwt: Jwt,
    pub verifiers: std::sync::Arc<Verifiers>,
    /// Live games and connections.
    pub live: crate::ws::Live,
    /// Absent when no LiveKit credentials are configured, which is the normal
    /// state for a development instance.
    pub livekit: std::sync::Arc<Option<crate::voice::LiveKit>>,
    pub livekit_url: String,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/app-config", get(app_config))
        .route("/v1/auth/exchange", post(exchange))
        .route("/v1/auth/refresh", post(refresh))
        .route("/v1/me", get(me))
        .route("/v1/profile/me", get(my_profile))
        .route("/v1/profile/{id}", get(profile))
        .route("/v1/games/{id}", get(game_detail))
        .route("/v1/ws", get(crate::ws::handler))
        .route("/v1/moderation/block", post(block))
        .route("/v1/moderation/report", post(report))
        .route("/v1/voice/token", post(voice_token))
        .with_state(state)
}

// ---- errors -------------------------------------------------------------

pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({ "error": self.code, "message": self.message })),
        )
            .into_response()
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::IdentityTaken { .. } => {
                ApiError::new(StatusCode::CONFLICT, "identity_taken", error.to_string())
            }
            other => {
                tracing::error!(%other, "store failure");
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "something went wrong on our side",
                )
            }
        }
    }
}

// ---- health -------------------------------------------------------------

#[derive(Serialize)]
struct Health {
    status: &'static str,
    version: &'static str,
    postgres: Dependency,
    valkey: Dependency,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum Dependency {
    Up { latency_ms: u128 },
    Down { error: String },
}

impl Dependency {
    fn is_up(&self) -> bool {
        matches!(self, Dependency::Up { .. })
    }
}

async fn health(State(state): State<AppState>) -> (StatusCode, Json<Health>) {
    let postgres = time_it(sqlx::query("select 1").execute(&state.db)).await;
    let valkey = time_it(async {
        let mut conn = state.cache.get_multiplexed_async_connection().await?;
        redis::cmd("PING").query_async::<String>(&mut conn).await
    })
    .await;

    let ok = postgres.is_up() && valkey.is_up();
    let code = if ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        code,
        Json(Health {
            status: if ok { "ok" } else { "degraded" },
            version: env!("CARGO_PKG_VERSION"),
            postgres,
            valkey,
        }),
    )
}

async fn time_it<T, E: std::fmt::Display>(fut: impl Future<Output = Result<T, E>>) -> Dependency {
    let started = std::time::Instant::now();
    match fut.await {
        Ok(_) => Dependency::Up {
            latency_ms: started.elapsed().as_millis(),
        },
        Err(e) => Dependency::Down {
            error: e.to_string(),
        },
    }
}

// ---- config -------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ConfigQuery {
    pub platform: Option<String>,
    pub build: Option<u32>,
}

/// Serves the config document, and refuses builds below the floor.
///
/// The refusal is the point. The client shows a blocking update screen from the
/// same numbers, but a forked or stale client can ignore that; a 426 it cannot.
async fn app_config(
    State(state): State<AppState>,
    Query(query): Query<ConfigQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let document = store::load_config(&state.db).await?;

    if let (Some(platform), Some(build)) = (
        query.platform.as_deref().and_then(Platform::parse),
        query.build,
    ) {
        match config::gate(&document, platform, build) {
            Gate::UpdateRequired => {
                return Ok(ApiError::new(
                    StatusCode::UPGRADE_REQUIRED,
                    "update_required",
                    "this version is no longer supported",
                )
                .into_response());
            }
            Gate::Maintenance => {
                return Ok(ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "maintenance",
                    document
                        .maintenance
                        .message
                        .clone()
                        .unwrap_or_else(|| "back shortly".to_owned()),
                )
                .into_response());
            }
            Gate::Allowed => {}
        }
    }

    let etag = document.etag();
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }

    Ok(([(header::ETAG, etag)], Json(document)).into_response())
}

// ---- auth ---------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ExchangeRequest {
    pub provider: String,
    pub token: String,
    /// Required the first time we see this identity, ignored afterwards.
    pub age_bracket: Option<String>,
    pub display_name: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Session {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub user: UserView,
}

#[derive(Debug, Serialize)]
pub struct UserView {
    pub id: Uuid,
    pub display_name: String,
    pub age_bracket: String,
    pub is_guest: bool,
    /// Derived here rather than by the client, so an old build cannot decide
    /// for itself that a thirteen-year-old may use voice.
    pub may_use_voice: bool,
}

impl From<store::User> for UserView {
    fn from(user: store::User) -> Self {
        Self {
            id: user.id,
            display_name: user.display_name,
            age_bracket: user.age_bracket.as_str().to_owned(),
            is_guest: user.is_guest,
            may_use_voice: user.age_bracket.may_use_voice(),
        }
    }
}

async fn exchange(
    State(state): State<AppState>,
    Json(request): Json<ExchangeRequest>,
) -> Result<Json<Session>, ApiError> {
    let identity = state
        .verifiers
        .verify(&request.provider, &request.token)
        .map_err(|e| match e {
            VerifyError::UnknownProvider(p) => ApiError::new(
                StatusCode::BAD_REQUEST,
                "unknown_provider",
                format!("no verifier for `{p}`"),
            ),
            other => ApiError::new(StatusCode::UNAUTHORIZED, "bad_identity", other.to_string()),
        })?;

    let existing =
        store::user_for_identity(&state.db, &identity.provider, &identity.subject).await?;

    let user = match existing {
        Some(user) => user,
        None => {
            // First sight of this identity: the age gate must be answered now.
            // Defaulting it would be choosing on a child's behalf.
            let bracket = request
                .age_bracket
                .as_deref()
                .and_then(AgeBracket::parse)
                .ok_or_else(|| {
                    ApiError::new(
                        StatusCode::BAD_REQUEST,
                        "age_bracket_required",
                        "a new account must state its age bracket",
                    )
                })?;

            let name = request
                .display_name
                .clone()
                .or_else(|| identity.display_name.clone())
                .unwrap_or_else(|| "Player".to_owned());

            store::create_user_with_identity(
                &state.db,
                &name,
                bracket,
                &identity.provider,
                &identity.subject,
            )
            .await?
        }
    };

    issue_session(&state, user).await
}

#[derive(Debug, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

async fn refresh(
    State(state): State<AppState>,
    Json(request): Json<RefreshRequest>,
) -> Result<Json<Session>, ApiError> {
    let now = Utc::now();
    match store::rotate_refresh(&state.db, &request.refresh_token, now).await? {
        RefreshOutcome::Rejected => Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_refresh_token",
            "sign in again",
        )),
        RefreshOutcome::Reused { user_id } => {
            tracing::warn!(%user_id, "refresh token reuse: revoked the whole chain");
            Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "refresh_token_reused",
                "this session was ended for safety; sign in again",
            ))
        }
        RefreshOutcome::Rotated { user_id, token } => {
            let user = store::user(&state.db, user_id).await?.ok_or_else(|| {
                ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "sign in again")
            })?;
            let access = state
                .jwt
                .issue_access(user.id, user.age_bracket, user.is_guest, now)
                .map_err(|e| {
                    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string())
                })?;
            Ok(Json(Session {
                access_token: access,
                refresh_token: token,
                expires_in: ACCESS_TOKEN_TTL.num_seconds(),
                user: user.into(),
            }))
        }
    }
}

async fn issue_session(state: &AppState, user: store::User) -> Result<Json<Session>, ApiError> {
    let now = Utc::now();
    let access = state
        .jwt
        .issue_access(user.id, user.age_bracket, user.is_guest, now)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()))?;
    let refresh = RefreshToken::generate(now);
    store::store_refresh(&state.db, user.id, &refresh).await?;

    Ok(Json(Session {
        access_token: access,
        refresh_token: refresh.secret,
        expires_in: ACCESS_TOKEN_TTL.num_seconds(),
        user: user.into(),
    }))
}

#[derive(Debug, Deserialize)]
pub struct BlockRequest {
    pub player: Uuid,
    /// False to undo it.
    #[serde(default = "default_true")]
    pub blocked: bool,
}

fn default_true() -> bool {
    true
}

async fn block(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<BlockRequest>,
) -> Result<StatusCode, ApiError> {
    let me = authenticate(&state, &headers)?;
    if request.blocked {
        store::block(&state.db, me, request.player).await?;
    } else {
        store::unblock(&state.db, me, request.player).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct ReportRequest {
    pub player: Uuid,
    pub reason: String,
    pub game_id: Option<Uuid>,
    /// Blocking is almost always what somebody wants alongside reporting, and
    /// making them do it twice is a poor moment to be pedantic.
    #[serde(default = "default_true")]
    pub also_block: bool,
}

async fn report(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ReportRequest>,
) -> Result<StatusCode, ApiError> {
    let me = authenticate(&state, &headers)?;
    store::report(
        &state.db,
        me,
        request.player,
        request.game_id,
        &request.reason,
    )
    .await
    .map_err(|e| match e {
        StoreError::Corrupt(message) => {
            ApiError::new(StatusCode::BAD_REQUEST, "bad_report", message)
        }
        other => other.into(),
    })?;

    if request.also_block {
        store::block(&state.db, me, request.player).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct VoiceTokenRequest {
    pub game_id: Uuid,
}

#[derive(Debug, Serialize)]
pub struct VoiceTokenResponse {
    pub url: String,
    pub token: String,
    pub room: String,
    /// Whether the microphone should start live. Under-18 accounts may talk but
    /// do not start switched on, and that decision is made here so an old build
    /// cannot make it differently.
    pub starts_enabled: bool,
}

/// Mints a join token for the voice room of one game.
///
/// Every rule that matters is applied here rather than in the client: the
/// client is open source, so anything it decides for itself is a suggestion.
async fn voice_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<VoiceTokenRequest>,
) -> Result<Json<VoiceTokenResponse>, ApiError> {
    let me = authenticate(&state, &headers)?;
    let user = store::user(&state.db, me).await?.ok_or_else(|| {
        ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "unknown account")
    })?;

    let Some(livekit) = state.livekit.as_ref() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "voice_not_configured",
            "voice is not set up on this server",
        ));
    };

    let config = store::load_config(&state.db).await.unwrap_or_default();

    let token = livekit
        .token(
            &request.game_id.to_string(),
            &user.id.to_string(),
            &user.display_name,
            user.age_bracket,
            config.flag("voice"),
        )
        .map_err(|e| match e {
            crate::voice::VoiceError::Disabled => ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "voice_disabled",
                "voice is switched off right now",
            ),
            crate::voice::VoiceError::NotPermitted => ApiError::new(
                StatusCode::FORBIDDEN,
                "voice_not_permitted",
                "this account cannot use voice chat",
            ),
            crate::voice::VoiceError::Minting => ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "could not mint a voice token",
            ),
        })?;

    Ok(Json(VoiceTokenResponse {
        url: state.livekit_url.clone(),
        token,
        room: crate::voice::room_name(&request.game_id.to_string()),
        starts_enabled: crate::voice::defaults_on(user.age_bracket),
    }))
}

/// Pulls the caller's user id out of the bearer token.
fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<Uuid, ApiError> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(|| {
            ApiError::new(StatusCode::UNAUTHORIZED, "missing_token", "no bearer token")
        })?;
    state
        .jwt
        .verify_access(token)
        .map(|claims| claims.sub)
        .map_err(|e| ApiError::new(StatusCode::UNAUTHORIZED, "invalid_token", e.to_string()))
}

/// The caller's user id, or the reason we will not serve them.
///
/// One implementation, used by every authenticated endpoint: a second inline
/// copy of this is a second chance to accept a token nobody checked.
fn caller(state: &AppState, headers: &HeaderMap) -> Result<Uuid, ApiError> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(|| {
            ApiError::new(StatusCode::UNAUTHORIZED, "missing_token", "no bearer token")
        })?;
    let claims = state
        .jwt
        .verify_access(token)
        .map_err(|e| ApiError::new(StatusCode::UNAUTHORIZED, "invalid_token", e.to_string()))?;
    Ok(claims.sub)
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<UserView>, ApiError> {
    let caller_id = caller(&state, &headers)?;
    let user = store::user(&state.db, caller_id).await?.ok_or_else(|| {
        ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "unknown account")
    })?;
    Ok(Json(user.into()))
}

// ---- profiles -----------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct RatingView {
    pub speed: String,
    pub rating: i32,
    /// Shown with a `?` so the number does not imply precision it has not
    /// earned yet.
    pub provisional: bool,
    pub games_played: i32,
}

#[derive(Debug, Serialize)]
pub struct GameSummaryView {
    pub id: Uuid,
    pub opponent_id: Uuid,
    pub opponent_name: String,
    pub played_white: bool,
    pub time_control: String,
    pub outcome: String,
    pub termination: String,
    pub rating_delta: Option<i32>,
    pub ply_count: i32,
    pub finished_at: String,
}

#[derive(Debug, Serialize)]
pub struct ProfileView {
    pub user: UserView,
    pub ratings: Vec<RatingView>,
    pub wins: i64,
    pub draws: i64,
    pub losses: i64,
    /// Reserved: points and coins are not awarded yet, and the client draws
    /// them from here so that turning them on is a server change rather than a
    /// release.
    pub points: i64,
    pub coins: i64,
    pub recent_games: Vec<GameSummaryView>,
}

async fn my_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<ProfileView>, ApiError> {
    let caller_id = caller(&state, &headers)?;
    build_profile(&state, caller_id).await.map(Json)
}

async fn profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<ProfileView>, ApiError> {
    // Authentication is required even to view somebody else's profile: an open
    // endpoint here is a way to enumerate every account on the server.
    caller(&state, &headers)?;
    build_profile(&state, id).await.map(Json)
}

async fn build_profile(state: &AppState, id: Uuid) -> Result<ProfileView, ApiError> {
    let user = store::user(&state.db, id)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no_such_user", "unknown account"))?;
    let ratings = store::ratings_of(&state.db, id).await?;
    let (wins, draws, losses) = store::record_of(&state.db, id).await?;
    let recent = store::recent_games(&state.db, id, 20).await?;

    Ok(ProfileView {
        user: user.into(),
        ratings: ratings
            .into_iter()
            .map(|r| RatingView {
                speed: r.speed,
                rating: r.rating,
                provisional: r.provisional,
                games_played: r.games_played,
            })
            .collect(),
        wins,
        draws,
        losses,
        points: 0,
        coins: 0,
        recent_games: recent
            .into_iter()
            .map(|g| GameSummaryView {
                id: g.id,
                opponent_id: g.opponent_id,
                opponent_name: g.opponent_name,
                played_white: g.played_white,
                time_control: g.time_control,
                outcome: g.outcome,
                termination: g.termination,
                rating_delta: g.rating_delta,
                ply_count: g.ply_count,
                finished_at: g.finished_at.to_rfc3339(),
            })
            .collect(),
    })
}

#[derive(Debug, Serialize)]
pub struct GameDetailView {
    pub id: Uuid,
    /// UCI, in order. The client replays these to rebuild the game for review.
    pub moves: Vec<String>,
    pub result: String,
    pub termination: String,
}

async fn game_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<GameDetailView>, ApiError> {
    caller(&state, &headers)?;
    let (moves, result, termination) = store::game_moves(&state.db, id)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no_such_game", "unknown game"))?;
    Ok(Json(GameDetailView {
        id,
        moves,
        result,
        termination,
    }))
}
