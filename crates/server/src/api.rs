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
use crate::config::{self, AppConfig, Gate, Platform};
use crate::store::{self, RefreshOutcome, StoreError};

/// The identity providers this deployment is configured for.
///
/// Google and Apple are optional so a development instance can run with no
/// credentials at all and still serve guests — the alternative is a server
/// nobody can start without secrets they do not have yet.
pub struct Verifiers {
    /// Behind an `Arc` so the background task that refreshes the issuer's
    /// signing keys can hold the same verifier this one reads through.
    pub google: Option<std::sync::Arc<OidcVerifier>>,
    pub apple: Option<std::sync::Arc<OidcVerifier>>,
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
    /// Shared secret for `PUT /v1/app-config`. None disables the endpoint
    /// outright — an unset secret must never mean "no check".
    pub admin_token: Option<String>,
    /// The served configuration, cached. Read through this rather than from
    /// the database directly: a flag check happens on nearly every request,
    /// and against Remote Config each one would be a billed fetch.
    pub config: std::sync::Arc<crate::config_source::ConfigService>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/app-config", get(app_config).put(put_config))
        .route("/v1/auth/exchange", post(exchange))
        .route("/v1/auth/refresh", post(refresh))
        .route("/v1/me", get(me).delete(delete_account))
        .route(
            "/v1/account/deletion-requests",
            post(request_account_deletion).layer(site_cors()),
        )
        .route("/v1/auth/link", post(link_account))
        .route("/v1/auth/email/link", post(link_email))
        .route("/v1/auth/email/sign-in", post(sign_in_with_email))
        .route("/v1/me/name", post(rename_account))
        .route("/v1/profile/me", get(my_profile))
        .route("/v1/profile/{id}", get(profile))
        .route("/v1/games/{id}", get(game_detail))
        .route("/v1/history", get(history))
        .route("/v1/rooms", post(create_room))
        .route("/v1/rooms/join", post(join_room))
        .route("/v1/rooms/{id}", axum::routing::delete(cancel_room))
        .route(
            "/v1/tournaments",
            get(list_tournaments).post(create_tournament),
        )
        .route("/v1/tournaments/{id}", get(tournament_detail))
        .route(
            "/v1/tournaments/join-by-code",
            post(join_tournament_by_code),
        )
        .route("/v1/tournaments/{id}/join", post(join_tournament))
        .route("/v1/tournaments/{id}/ready", post(set_ready))
        .route("/v1/tournaments/{id}/leave", post(leave_tournament))
        .route("/v1/leaderboard", get(leaderboard))
        .route(
            "/v1/local-games",
            get(list_local_games).post(sync_local_games),
        )
        .route("/v1/push/register", post(register_push))
        .route("/v1/push/forget", post(forget_push))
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
    let document = state.config.current().await;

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
    /// The short id a player can read out, share, or be looked up by.
    pub public_id: String,
    pub display_name: String,
    pub age_bracket: String,
    /// How this account started. Kept for the record; it is NOT the account's
    /// status, and nothing should present it as one — an account made on a
    /// device is every bit as real as one made any other way, and this stays
    /// true forever even after an email is linked.
    pub is_guest: bool,
    /// Everything this account can be reached by, other than the device it was
    /// made on. Empty means it lives on this phone and nowhere else, which is
    /// the thing worth telling somebody about.
    pub linked_providers: Vec<String>,
    /// Derived here rather than by the client, so an old build cannot decide
    /// for itself that a thirteen-year-old may use voice.
    pub may_use_voice: bool,
}

impl From<store::User> for UserView {
    fn from(user: store::User) -> Self {
        Self {
            id: user.id,
            public_id: user.public_id,
            display_name: user.display_name,
            linked_providers: Vec::new(),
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

    // A second provider under an address both issuers verified is the same
    // person, so it joins the account the first one made instead of starting
    // another. Only Google and Apple addresses take part: see migration 0011.
    let joined = match (&existing, &identity.verified_email) {
        (None, Some(email)) => match store::user_for_verified_email(&state.db, email).await? {
            Some(user) => {
                store::link_identity(&state.db, user.id, &identity.provider, &identity.subject)
                    .await?;
                Some(user)
            }
            None => None,
        },
        _ => None,
    };

    let user = match existing.or(joined) {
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

            // A generated name rather than "Player". A leaderboard and a game
            // history full of identical names is unreadable, and it makes the
            // account read as a placeholder rather than as yours.
            let name = request
                .display_name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .or_else(|| identity.display_name.clone())
                .unwrap_or_else(|| store::generated_display_name(&mut rand::rng()));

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

    if let Some(email) = &identity.verified_email {
        store::remember_verified_email(&state.db, &identity.provider, &identity.subject, email)
            .await?;
    }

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
            let view = view_of(&state, user).await?;
            Ok(Json(Session {
                access_token: access,
                refresh_token: token,
                expires_in: ACCESS_TOKEN_TTL.num_seconds(),
                user: view,
            }))
        }
    }
}

async fn issue_session(state: &AppState, user: store::User) -> Result<Json<Session>, ApiError> {
    // Signing in is how a deleted account comes back. Here rather than in each
    // sign-in handler because this is the one place all of them meet, and a
    // way back that only works down some of the routes is worse than none.
    //
    // Safe against a stale token: refresh tokens were destroyed by the
    // deletion, so reaching this line means the account was proved again.
    if store::cancel_deletion(&state.db, user.id).await? {
        tracing::info!(user = %user.id, "account restored inside the grace period");
    }

    let now = Utc::now();
    let access = state
        .jwt
        .issue_access(user.id, user.age_bracket, user.is_guest, now)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()))?;
    let refresh = RefreshToken::generate(now);
    store::store_refresh(&state.db, user.id, &refresh).await?;
    let view = view_of(state, user).await?;

    Ok(Json(Session {
        access_token: access,
        refresh_token: refresh.secret,
        expires_in: ACCESS_TOKEN_TTL.num_seconds(),
        user: view,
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
    require_flag(&state, crate::config::flag::VOICE).await?;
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

    let config = state.config.current().await;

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

/// Refuses when a feature is switched off.
///
/// This is what makes a flag a kill switch rather than a suggestion. The client
/// hides a disabled feature so nobody is offered a dead button, but an old
/// build has never heard of the flag and a hostile one does not care, so the
/// endpoint has to say no as well.
///
/// A config that cannot be read fails OPEN. The alternative is that a database
/// blip switches the whole product off, which is a far worse outage than
/// briefly serving a feature somebody meant to disable.
async fn require_flag(state: &AppState, name: &'static str) -> Result<(), ApiError> {
    if state.config.current().await.flag(name) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "feature_disabled",
        format!("{name} is switched off right now"),
    ))
}

/// A user with its linked providers filled in.
async fn view_of(state: &AppState, user: store::User) -> Result<UserView, ApiError> {
    let providers = store::linked_providers(&state.db, user.id).await?;
    let mut view: UserView = user.into();
    view.linked_providers = providers;
    Ok(view)
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<UserView>, ApiError> {
    let caller_id = caller(&state, &headers)?;
    let user = store::user(&state.db, caller_id).await?.ok_or_else(|| {
        ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "unknown account")
    })?;
    Ok(Json(view_of(&state, user).await?))
}

// ---- deleting an account ------------------------------------------------

/// Cross-origin access for the deletion form, and nothing else.
///
/// Every other route is called by the app, which is not a browser and asks no
/// permission. This one route is posted to by a web page on another origin, so
/// it alone needs the header — applied to the route rather than the router so
/// that widening it later has to be a deliberate act.
///
/// `SITE_ORIGIN` exists so a local copy of the site can be pointed at a local
/// server. Unset, only the deployed site is allowed; a wildcard is never used,
/// because "any origin may post to this" is not true of a form that files a
/// deletion request.
fn site_cors() -> tower_http::cors::CorsLayer {
    let origins: Vec<axum::http::HeaderValue> = std::env::var("SITE_ORIGIN")
        .unwrap_or_else(|_| "https://chessmate.vickyapp.in".into())
        .split(',')
        .filter_map(|o| o.trim().parse().ok())
        .collect();

    tower_http::cors::CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([axum::http::Method::POST, axum::http::Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE])
}

/// Deletes the caller's account, immediately and for good.
///
/// The bearer token is the proof of identity, which is why this path can do the
/// thing rather than file a request about it. Every table referencing the user
/// cascades, so one statement erases the account, its sign-in identities, push
/// tokens, ratings, games, blocks and reports.
///
/// Deleting is idempotent from the caller's side: a token for an account that
/// is already gone gets 204, not an error. The account not existing is the
/// outcome that was asked for.
async fn delete_account(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let me = caller(&state, &headers)?;
    store::request_deletion(&state.db, me).await?;

    // Every refresh token is gone, so the account is unreachable on every
    // device it was signed in on. The access token stays valid until it
    // expires — it is signed rather than looked up, so nothing here can revoke
    // it — but it cannot be renewed, and the client drops it on the floor the
    // moment this returns.
    //
    // The row survives for 24 hours (`store::DELETION_GRACE`) and the sweeper
    // in `main.rs` erases it after that. Signing in before then cancels the
    // request, which is the entire reason for the delay: the thing people want
    // straight after deleting an account by accident is it back, and there was
    // nothing to give them.
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct DeletionRequest {
    pub email: String,
    #[serde(default)]
    pub account_ref: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct DeletionRequestView {
    pub request_id: Uuid,
}

/// Files a deletion request from the website.
///
/// Unauthenticated on purpose: Play requires a way to ask for deletion without
/// installing the app, and somebody who has lost access to their account is
/// exactly who needs it. That is also why this cannot delete anything — nothing
/// here proves whose account is meant, so it records the ask and a person
/// matches it to an account before acting.
async fn request_account_deletion(
    State(state): State<AppState>,
    Json(body): Json<DeletionRequest>,
) -> Result<Json<DeletionRequestView>, ApiError> {
    let email = body.email.trim().to_lowercase();

    // Deliberately shallow. The address only has to be repliable, and a strict
    // pattern rejects valid addresses; the cost of accepting a bad one is a
    // bounce, not a security problem.
    let plausible = email.len() <= 254
        && email.split('@').count() == 2
        && email.split('@').all(|part| !part.is_empty())
        && email
            .rsplit('@')
            .next()
            .is_some_and(|host| host.contains('.'));
    if !plausible {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_email",
            "that does not look like an address we could reply to",
        ));
    }

    let reason = match body.reason.trim() {
        r @ ("stopping" | "privacy" | "duplicate" | "problem" | "other") => r,
        _ => "unspecified",
    };

    let account_ref: String = body.account_ref.trim().chars().take(500).collect();
    if account_ref.chars().any(char::is_control) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_account_ref",
            "that contains characters we cannot store",
        ));
    }

    let id = store::record_deletion_request(&state.db, &email, &account_ref, reason).await?;
    Ok(Json(DeletionRequestView { request_id: id }))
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
    /// Rated games only — those the server adjudicated.
    pub wins: i64,
    pub draws: i64,
    pub losses: i64,
    /// Games played away from the server. Counted separately because they are
    /// client-reported and unrated, and folding them into the rated record
    /// would make that record mean nothing.
    pub offline_wins: i64,
    pub offline_draws: i64,
    pub offline_losses: i64,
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
    let (offline_wins, offline_draws, offline_losses) =
        store::offline_record(&state.db, id).await?;
    let recent = store::recent_games(&state.db, id, 20).await?;

    Ok(ProfileView {
        user: view_of(state, user).await?,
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
        offline_wins,
        offline_draws,
        offline_losses,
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

// ---- private rooms ------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct CreateRoom {
    pub time_control: String,
    /// Private games are unrated by default: a code you hand to a friend is
    /// exactly the shape of a rating farm, and the safe default costs a
    /// friendly game nothing.
    #[serde(default)]
    pub rated: bool,
}

#[derive(Debug, Serialize)]
pub struct RoomView {
    pub id: Uuid,
    pub code: String,
    pub host_id: Uuid,
    pub host_name: String,
    pub time_control: String,
    pub rated: bool,
    pub status: String,
    /// True once both players are in and the game has been started for them.
    pub started: bool,
}

impl RoomView {
    fn from(room: store::Room, started: bool) -> Self {
        Self {
            id: room.id,
            code: room.code,
            host_id: room.host_id,
            host_name: room.host_name,
            time_control: room.time_control,
            rated: room.rated,
            status: room.status,
            started,
        }
    }
}

async fn create_room(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateRoom>,
) -> Result<Json<RoomView>, ApiError> {
    let host = caller(&state, &headers)?;
    require_flag(&state, crate::config::flag::ROOMS).await?;
    if crate::game::room::parse_time_control(&body.time_control).is_none() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_time_control",
            "that is not a time control",
        ));
    }
    let room = store::create_room(&state.db, host, &body.time_control, body.rated).await?;
    Ok(Json(RoomView::from(room, false)))
}

#[derive(Debug, Deserialize)]
pub struct JoinRoom {
    pub code: String,
}

async fn join_room(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<JoinRoom>,
) -> Result<Json<RoomView>, ApiError> {
    let guest = caller(&state, &headers)?;
    require_flag(&state, crate::config::flag::ROOMS).await?;
    let room = store::claim_room(&state.db, body.code.trim(), guest)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "no_such_room",
                "that code is not open — check it, or ask for a new one",
            )
        })?;

    if !state.live.connections.is_connected(room.host_id).await {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "host_away",
            "whoever made this room is not online any more",
        ));
    }

    // Either of them may be stuck in a game they have plainly left — app
    // closed, no socket — which would otherwise refuse this room for the rest
    // of the abandonment grace.
    release_stalled_game(&state, room.host_id).await;
    release_stalled_game(&state, guest).await;

    // Colour is a coin flip, not host-takes-white: an invitation that always
    // hands the sender the first move is an invitation worth declining.
    let (white, black) = if rand::random::<bool>() {
        (room.host_id, guest)
    } else {
        (guest, room.host_id)
    };

    let started = {
        let mut hub = state.live.hub.lock().await;
        hub.start_game(
            white,
            black,
            &room.time_control,
            crate::game::hub::now_ms(),
            crate::game::hub::GameMeta::friendly(room.rated),
        )
    };
    if started.is_empty() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_playing",
            "one of you is already in a game",
        ));
    }
    if let Some(game_id) = started.first().and_then(|o| match &o.message {
        crate::game::hub::Event::MatchFound { game_id, .. } => Some(*game_id),
        _ => None,
    }) {
        // Best effort: the game is already running, and failing to note which
        // room produced it is not a reason to refuse it.
        let _ = store::room_started(&state.db, room.id, game_id).await;
    }
    crate::ws::dispatch(&state, started).await;

    Ok(Json(RoomView::from(room, true)))
}

/// Ends this player's current game if either side of it has gone.
///
/// The grace period exists so a tunnel does not cost somebody a game. It must
/// not also mean that the player who *stayed* is locked out of starting
/// anything for a minute because their opponent closed the app — which is the
/// case that actually reaches people, and reads as "you are already in a game"
/// in front of somebody staring at an empty board.
///
/// A game with a missing player is over; this only declines to wait out the
/// grace before saying so. Somebody sitting in a live game with a present
/// opponent is left exactly where they are, which is what stops this becoming
/// a way to walk out of a game you are losing.
async fn release_stalled_game(state: &AppState, player: Uuid) {
    let participants = {
        let hub = state.live.hub.lock().await;
        hub.game_of(player)
            .and_then(|game_id| hub.room(game_id))
            .map(|room| (room.white, room.black))
    };
    let Some((white, black)) = participants else {
        return;
    };

    let mut absent = Vec::new();
    for side in [white, black] {
        if !state.live.connections.is_connected(side).await {
            absent.push(side);
        }
    }
    if absent.is_empty() {
        return;
    }

    let mut freed = Vec::new();
    {
        let mut hub = state.live.hub.lock().await;
        for side in absent {
            freed.extend(hub.forfeit(side));
        }
    }
    if !freed.is_empty() {
        crate::ws::dispatch(state, freed).await;
    }
}

async fn cancel_room(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let host = caller(&state, &headers)?;
    if store::cancel_room(&state.db, id, host).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_such_room",
            "no open room of yours with that id",
        ))
    }
}

// ---- arena tournaments --------------------------------------------------

#[derive(Debug, Serialize)]
pub struct TournamentView {
    pub id: Uuid,
    /// The short code somebody shares to get others in.
    pub code: String,
    pub name: String,
    pub time_control: String,
    pub status: String,
    pub starts_at: String,
    pub duration_minutes: i32,
    pub rated: bool,
    pub players: i64,
    /// Whether the asking player is in this arena, and how they are doing —
    /// carried on the row so the list does not need a request per arena to
    /// answer "am I in this one".
    pub joined: bool,
    pub your_score: Option<i32>,
    pub your_rank: Option<i64>,
    pub your_games: Option<i32>,
    /// Whether the caller has said they want another game right now.
    pub your_ready: bool,
}

impl From<store::Tournament> for TournamentView {
    fn from(t: store::Tournament) -> Self {
        Self {
            id: t.id,
            code: t.code,
            name: t.name,
            time_control: t.time_control,
            status: t.status,
            starts_at: t.starts_at.to_rfc3339(),
            duration_minutes: t.duration_minutes,
            rated: t.rated,
            players: t.players,
            joined: t.joined,
            your_score: t.your_score,
            your_rank: t.your_rank,
            your_games: t.your_games,
            your_ready: t.your_ready,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct StandingView {
    pub user_id: Uuid,
    pub display_name: String,
    pub score: i32,
    pub games_played: i32,
    pub wins: i32,
    pub draws: i32,
    pub losses: i32,
    /// A player on a hot streak scores double for the next win. Shown so the
    /// scoring is legible rather than mysterious.
    pub on_streak: bool,
}

#[derive(Debug, Serialize)]
pub struct TournamentDetail {
    #[serde(flatten)]
    pub tournament: TournamentView,
    pub standings: Vec<StandingView>,
    pub joined: bool,
}

async fn list_tournaments(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<TournamentView>>, ApiError> {
    let caller_id = caller(&state, &headers)?;
    require_flag(&state, crate::config::flag::TOURNAMENTS).await?;
    let list = store::tournaments(&state.db, caller_id).await?;
    Ok(Json(list.into_iter().map(Into::into).collect()))
}

#[derive(Debug, Deserialize)]
pub struct CreateTournament {
    pub name: String,
    pub time_control: String,
    /// Minutes from now. Relative rather than absolute so a client with a wrong
    /// clock cannot schedule an arena into last week.
    #[serde(default)]
    pub starts_in_minutes: i64,
    #[serde(default = "default_duration")]
    pub duration_minutes: i32,
}

fn default_duration() -> i32 {
    60
}

async fn create_tournament(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateTournament>,
) -> Result<Json<TournamentView>, ApiError> {
    let creator = caller(&state, &headers)?;
    require_flag(&state, crate::config::flag::TOURNAMENTS).await?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_name",
            "an arena needs a name of 60 characters or fewer",
        ));
    }
    if crate::game::room::parse_time_control(&body.time_control).is_none() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_time_control",
            "that is not a time control",
        ));
    }
    let duration = body.duration_minutes.clamp(10, 24 * 60);
    let starts_at = Utc::now() + chrono::Duration::minutes(body.starts_in_minutes.clamp(0, 10_080));

    let id = store::create_tournament(
        &state.db,
        name,
        &body.time_control,
        creator,
        starts_at,
        duration,
        true,
    )
    .await?;
    // Whoever makes an arena is in it.
    store::join_tournament(&state.db, id, creator).await?;

    let created = store::tournament(&state.db, id, creator)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "not_created",
                "the arena was not created",
            )
        })?;
    Ok(Json(created.into()))
}

async fn tournament_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<TournamentDetail>, ApiError> {
    let caller_id = caller(&state, &headers)?;
    let tournament = store::tournament(&state.db, id, caller_id)
        .await?
        .ok_or_else(|| {
            ApiError::new(StatusCode::NOT_FOUND, "no_such_tournament", "unknown arena")
        })?;
    let standings = store::standings(&state.db, id).await?;
    let joined = standings.iter().any(|s| s.user_id == caller_id);
    Ok(Json(TournamentDetail {
        tournament: tournament.into(),
        standings: standings
            .into_iter()
            .map(|s| StandingView {
                user_id: s.user_id,
                display_name: s.display_name,
                score: s.score,
                games_played: s.games_played,
                wins: s.wins,
                draws: s.draws,
                losses: s.losses,
                on_streak: s.streak >= 3,
            })
            .collect(),
        joined,
    }))
}

async fn join_tournament(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let user = caller(&state, &headers)?;
    require_flag(&state, crate::config::flag::TOURNAMENTS).await?;
    if store::join_tournament(&state.db, id, user).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_open",
            "that arena is not accepting players",
        ))
    }
}

async fn leave_tournament(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let user = caller(&state, &headers)?;
    store::leave_tournament(&state.db, id, user).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- leaderboard ---------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct LeaderboardRowView {
    pub rank: i64,
    pub user_id: Uuid,
    pub public_id: String,
    pub display_name: String,
    pub rating: i32,
    pub games_played: i32,
    /// True for the caller's own row, so the client can mark it without
    /// comparing ids in three different widgets.
    pub is_you: bool,
}

#[derive(Debug, Serialize)]
pub struct LeaderboardView {
    pub speed: String,
    pub entries: Vec<LeaderboardRowView>,
    /// The caller's own rank, even when they are too far down to be listed.
    /// Null while their rating is still provisional.
    pub your_rank: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct LeaderboardQuery {
    #[serde(default)]
    pub speed: Option<String>,
}

async fn leaderboard(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<LeaderboardQuery>,
) -> Result<Json<LeaderboardView>, ApiError> {
    let caller_id = caller(&state, &headers)?;
    require_flag(&state, crate::config::flag::LEADERBOARD).await?;
    // An unknown pool is a client typo, not a reason to fail: blitz is the one
    // most games are played at.
    let speed = query
        .speed
        .as_deref()
        .filter(|s| matches!(*s, "bullet" | "blitz" | "rapid" | "classical"))
        .unwrap_or("blitz");

    let entries = store::leaderboard(&state.db, speed, 100).await?;
    let your_rank = store::rank_of(&state.db, caller_id, speed).await?;

    Ok(Json(LeaderboardView {
        speed: speed.to_owned(),
        entries: entries
            .into_iter()
            .map(|e| LeaderboardRowView {
                rank: e.rank,
                is_you: e.user_id == caller_id,
                user_id: e.user_id,
                public_id: e.public_id,
                display_name: e.display_name,
                rating: e.rating,
                games_played: e.games_played,
            })
            .collect(),
        your_rank,
    }))
}

// ---- games played offline ------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct LocalGameInput {
    pub id: Uuid,
    pub opponent: String,
    pub level: Option<i32>,
    pub outcome: String,
    #[serde(default)]
    pub termination: String,
    #[serde(default)]
    pub moves: String,
    #[serde(default)]
    pub ply_count: i32,
    #[serde(default)]
    pub played_white: bool,
    pub played_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct SyncLocalGames {
    pub games: Vec<LocalGameInput>,
}

#[derive(Debug, Serialize)]
pub struct SyncResult {
    pub stored: u64,
}

async fn sync_local_games(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SyncLocalGames>,
) -> Result<Json<SyncResult>, ApiError> {
    let user = caller(&state, &headers)?;
    require_flag(&state, crate::config::flag::GAME_SYNC).await?;
    // A bound on the batch: this endpoint takes client-authored rows, so an
    // unbounded body is an invitation to fill the table from one request.
    if body.games.len() > 200 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "too_many",
            "send at most 200 games at a time",
        ));
    }
    let games: Vec<store::LocalGame> = body
        .games
        .into_iter()
        .filter(|g| matches!(g.outcome.as_str(), "win" | "loss" | "draw"))
        .map(|g| store::LocalGame {
            id: g.id,
            opponent: g.opponent,
            level: g.level,
            outcome: g.outcome,
            termination: g.termination,
            moves: g.moves,
            ply_count: g.ply_count,
            played_white: g.played_white,
            played_at: g.played_at,
        })
        .collect();

    let stored = store::sync_local_games(&state.db, user, &games).await?;
    Ok(Json(SyncResult { stored }))
}

#[derive(Debug, Serialize)]
pub struct LocalGameView {
    pub id: Uuid,
    pub opponent: String,
    pub level: Option<i32>,
    pub outcome: String,
    pub termination: String,
    pub moves: String,
    pub ply_count: i32,
    pub played_white: bool,
    pub played_at: String,
}

async fn list_local_games(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<LocalGameView>>, ApiError> {
    let user = caller(&state, &headers)?;
    let games = store::local_games(&state.db, user, 100).await?;
    Ok(Json(
        games
            .into_iter()
            .map(|g| LocalGameView {
                id: g.id,
                opponent: g.opponent,
                level: g.level,
                outcome: g.outcome,
                termination: g.termination,
                moves: g.moves,
                ply_count: g.ply_count,
                played_white: g.played_white,
                played_at: g.played_at.to_rfc3339(),
            })
            .collect(),
    ))
}

// ---- push ----------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct RegisterPush {
    pub token: String,
    pub platform: String,
}

async fn register_push(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RegisterPush>,
) -> Result<StatusCode, ApiError> {
    let user = caller(&state, &headers)?;
    require_flag(&state, crate::config::flag::PUSH).await?;
    let platform = match body.platform.as_str() {
        p @ ("android" | "ios") => p,
        _ => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_platform",
                "platform must be android or ios",
            ));
        }
    };
    if body.token.is_empty() || body.token.len() > 512 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_token",
            "that is not a push token",
        ));
    }
    store::register_push_token(&state.db, user, &body.token, platform).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct ForgetPush {
    pub token: String,
}

async fn forget_push(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ForgetPush>,
) -> Result<StatusCode, ApiError> {
    caller(&state, &headers)?;
    store::forget_push_token(&state.db, &body.token).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- administration -------------------------------------------------------

/// Replaces the served configuration.
///
/// Guarded by a shared secret from `ADMIN_TOKEN` rather than by an account
/// role, because there is no admin role yet and inventing one to protect a
/// single endpoint would be the wrong shape. With the variable unset the
/// endpoint is not merely unauthenticated but absent: an unset secret must
/// never mean "no check".
///
/// The whole document is replaced rather than patched. A partial update to a
/// document that carries kill switches is how you turn off a feature and
/// accidentally reset the minimum supported build.
async fn put_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(document): Json<AppConfig>,
) -> Result<Json<AppConfig>, ApiError> {
    let Some(expected) = state.admin_token.as_deref() else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_enabled",
            "configuration is not writable on this server",
        ));
    };
    let offered = headers
        .get("x-admin-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    // Constant-time compare: this is a bearer secret and a timing oracle on it
    // is a real, if slow, way in.
    let ok = offered.len() == expected.len()
        && offered
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if !ok {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "bad_admin_token",
            "wrong admin token",
        ));
    }

    let saved = store::save_config(&state.db, &document).await?;
    // Otherwise the write is invisible here for up to a cache TTL, which looks
    // exactly like it did not take.
    state.config.invalidate().await;
    tracing::info!(version = saved.config_version, "configuration replaced");
    Ok(Json(saved))
}

// ---- account ---------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct LinkAccount {
    /// "google" | "apple" | "play_games"
    pub provider: String,
    /// The identity token from that provider's SDK.
    pub token: String,
}

/// Attaches a platform identity to the signed-in account.
///
/// The account already exists — everybody gets a real one on first launch, not
/// a placeholder that becomes real later. Linking is about reaching it from a
/// second device, so nothing here creates or replaces an account, and a token
/// that already belongs to somebody else is refused rather than moved: taking
/// a rating history away from whoever had it is not a thing to do quietly.
async fn link_account(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LinkAccount>,
) -> Result<Json<UserView>, ApiError> {
    let me = caller(&state, &headers)?;

    let identity = state
        .verifiers
        .verify(&body.provider, &body.token)
        .map_err(|e| match e {
            // The provider is real but this deployment has no credentials for
            // it. Say that, rather than implying the token was bad.
            VerifyError::UnknownProvider(name) => ApiError::new(
                StatusCode::NOT_IMPLEMENTED,
                "provider_not_configured",
                format!("{name} sign-in is not set up on this server yet"),
            ),
            other => ApiError::new(
                StatusCode::UNAUTHORIZED,
                "bad_identity_token",
                other.to_string(),
            ),
        })?;

    store::link_identity(&state.db, me, &identity.provider, &identity.subject).await?;
    if let Some(email) = &identity.verified_email {
        store::remember_verified_email(&state.db, &identity.provider, &identity.subject, email)
            .await?;
    }

    let user = store::user(&state.db, me).await?.ok_or_else(|| {
        ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "unknown account")
    })?;
    Ok(Json(view_of(&state, user).await?))
}

#[derive(Debug, Deserialize)]
pub struct RenameAccount {
    pub display_name: String,
}

/// Changes the name shown on the leaderboard and in game histories.
async fn rename_account(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RenameAccount>,
) -> Result<Json<UserView>, ApiError> {
    let me = caller(&state, &headers)?;
    let name = body.display_name.trim();

    // Bounds rather than a policy: this is shown next to other people's names,
    // and a 400-character one would break every list it appears in.
    if name.chars().count() < 2 || name.chars().count() > 24 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_name",
            "a name is between 2 and 24 characters",
        ));
    }
    if name.chars().any(char::is_control) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_name",
            "that name contains characters that will not display",
        ));
    }

    store::rename_user(&state.db, me, name).await?;
    let user = store::user(&state.db, me).await?.ok_or_else(|| {
        ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "unknown account")
    })?;
    Ok(Json(view_of(&state, user).await?))
}

// ---- email sign-in ---------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct EmailCredentials {
    pub email: String,
    pub password: String,
}

/// The shortest password we will store.
///
/// A length floor and nothing else. Composition rules ("one capital, one
/// symbol") measurably push people towards `Password1!` and are no longer
/// recommended by anybody who has measured it; length is the property that
/// actually helps.
const MIN_PASSWORD: usize = 8;

fn check_credentials(body: &EmailCredentials) -> Result<(), ApiError> {
    if !store::looks_like_email(&store::normalise_email(&body.email)) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_email",
            "that does not look like an email address",
        ));
    }
    if body.password.chars().count() < MIN_PASSWORD {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "weak_password",
            format!("use at least {MIN_PASSWORD} characters"),
        ));
    }
    Ok(())
}

/// Attaches an email and password to the account already signed in.
///
/// This does not create an account — there already is one, made on first
/// launch with a generated name, and it is holding the player's rating and
/// games. Linking is about being able to reach that account from a second
/// phone, which is the only thing it has ever been missing.
async fn link_email(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<EmailCredentials>,
) -> Result<Json<UserView>, ApiError> {
    let me = caller(&state, &headers)?;
    check_credentials(&body)?;

    store::link_email(&state.db, me, &body.email, &body.password)
        .await
        .map_err(|e| match e {
            store::EmailError::Taken => ApiError::new(
                StatusCode::CONFLICT,
                "email_taken",
                "that email is already linked to another account — sign in with \
                 it instead",
            ),
            store::EmailError::Store(inner) => inner.into(),
        })?;

    let user = store::user(&state.db, me).await?.ok_or_else(|| {
        ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "unknown account")
    })?;
    Ok(Json(view_of(&state, user).await?))
}

/// Signs in to an existing account from a new device.
///
/// A wrong password and an unknown address give the same answer on purpose:
/// telling them apart lets anybody test whether an address has an account
/// here, and the person actually typing cannot act on the difference anyway.
async fn sign_in_with_email(
    State(state): State<AppState>,
    Json(body): Json<EmailCredentials>,
) -> Result<Json<Session>, ApiError> {
    let user = store::user_for_email(&state.db, &body.email, &body.password)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "bad_credentials",
                "that email and password do not match an account",
            )
        })?;
    issue_session(&state, user).await
}

// ---- history ---------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct HistoryEntryView {
    pub id: Uuid,
    /// "online" | "computer" | "hot_seat" — what the client tags the row with.
    pub kind: String,
    pub opponent: String,
    pub outcome: String,
    pub termination: String,
    pub time_control: Option<String>,
    pub level: Option<i32>,
    pub rating_delta: Option<i32>,
    pub played_white: bool,
    pub ply_count: i32,
    /// UCI, so a row can be opened for review without a second request.
    pub moves: String,
    pub played_at: String,
}

async fn history(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<HistoryEntryView>>, ApiError> {
    let me = caller(&state, &headers)?;
    let games = store::history(&state.db, me, 200).await?;
    Ok(Json(
        games
            .into_iter()
            .map(|g| HistoryEntryView {
                id: g.id,
                kind: g.kind,
                opponent: g.opponent,
                outcome: g.outcome,
                termination: g.termination,
                time_control: g.time_control,
                level: g.level,
                rating_delta: g.rating_delta,
                played_white: g.played_white,
                ply_count: g.ply_count,
                moves: g.moves,
                played_at: g.played_at.to_rfc3339(),
            })
            .collect(),
    ))
}

// ---- arena codes and readiness --------------------------------------------

#[derive(Debug, Deserialize)]
pub struct JoinByCode {
    pub code: String,
}

/// Joins an arena by the code somebody shared.
///
/// A list of public arenas is the wrong front door for a game people play with
/// people they know; the code is what anybody actually uses.
async fn join_tournament_by_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<JoinByCode>,
) -> Result<Json<TournamentView>, ApiError> {
    let user = caller(&state, &headers)?;
    require_flag(&state, crate::config::flag::TOURNAMENTS).await?;

    let id = store::tournament_for_code(&state.db, &body.code, user)
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "no_such_arena",
                "that code does not match an arena that is still open",
            )
        })?;

    if !store::join_tournament(&state.db, id, user).await? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_open",
            "that arena is not accepting players",
        ));
    }

    let arena = store::tournament(&state.db, id, user)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no_such_arena", "unknown arena"))?;
    Ok(Json(arena.into()))
}

#[derive(Debug, Deserialize)]
pub struct SetReady {
    pub ready: bool,
}

/// Says whether this player wants to be paired right now.
///
/// The arena still pairs continuously; this is what it pairs from. Finishing a
/// game clears it, so nobody is dropped into another game before they have
/// seen how the last one went.
async fn set_ready(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<SetReady>,
) -> Result<Json<TournamentView>, ApiError> {
    let user = caller(&state, &headers)?;
    require_flag(&state, crate::config::flag::TOURNAMENTS).await?;

    store::set_ready(&state.db, id, user, body.ready).await?;
    let arena = store::tournament(&state.db, id, user)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no_such_arena", "unknown arena"))?;
    Ok(Json(arena.into()))
}
