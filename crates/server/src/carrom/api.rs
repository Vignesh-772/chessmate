//! Carrom's HTTP surface, served under `/carrom/v1`. The contract is
//! `docs/api.md` in the carrom repository.

use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::CarromState;
use super::catalog;
use super::config::{CarromConfig, Gate};
use super::play_games::{self, PlayGamesError};
use super::store::{self, EconomyError};
use super::versions::{Rules, Unsupported};
use crate::accounts::{Accounts, Credentials, SignedIn};
use crate::api::{ApiError, ApiJson, token_rejection};
use crate::auth::jwt::{ACCESS_TOKEN_TTL, AgeBracket};
use crate::config::Platform;

pub fn router(state: CarromState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/app-config", get(app_config).put(put_config))
        .route("/auth/exchange", post(exchange))
        .route("/auth/refresh", post(refresh))
        .route("/auth/link", post(link))
        .route(
            "/me",
            get(me).delete(delete_me).patch(super::profile::update),
        )
        .route("/catalog", get(get_catalog))
        .route("/wallet", get(wallet))
        .route("/shop/buy", post(super::shop::buy))
        .route("/shop/equip", post(super::shop::equip))
        .route("/daily/claim", post(super::progress_api::daily_claim))
        .route("/progress", get(super::progress_api::get_progress))
        .route("/chest/free/open", post(super::progress_api::open_chest))
        .route("/missions/claim", post(super::progress_api::claim_mission))
        .route("/journey/verify", post(super::progress_api::verify_stage))
        .route(
            "/journey/checkpoint",
            post(super::progress_api::claim_checkpoint),
        )
        .route("/games/report", post(super::progress_api::report_game))
        .route("/career/result", post(super::progress_api::career_result))
        .route("/support/reports", post(super::support::report))
        .route("/admin", get(super::admin::redirect))
        .merge(super::admin::routes(&state.admin_origins))
        .route("/store/play/verify", post(super::purchases::play_verify))
        .route("/ads/ticket", post(super::ad_rewards::ticket))
        .route("/ads/ssv", get(super::ad_rewards::ssv))
        .route("/rooms", post(super::rooms::create))
        .route("/rooms/join", post(super::rooms::join))
        .route("/rooms/{id}/host", post(super::rooms::set_host))
        .route("/rooms/{id}/invite", post(super::social::invite))
        .route("/rooms/{id}/voice", post(super::voice::token))
        .route("/friends", get(super::social::list))
        .route("/friends/requests", post(super::social::request))
        .route("/friends/requests/{id}/accept", post(super::social::accept))
        .route(
            "/friends/requests/{id}/decline",
            post(super::social::decline),
        )
        .route("/friends/{public_id}", delete(super::social::remove))
        .route("/notifications", get(super::social::inbox))
        .route("/notifications/read", post(super::social::mark_read))
        .route("/push/register", post(super::social::register_push))
        .route("/rooms/{id}", delete(super::rooms::leave))
        .route("/ws", get(super::ws::handler))
        .layer(middleware::from_fn_with_state(state.clone(), version_gate))
        .with_state(state)
}

impl From<EconomyError> for ApiError {
    fn from(error: EconomyError) -> Self {
        let (status, code) = match &error {
            EconomyError::Insufficient => (StatusCode::PAYMENT_REQUIRED, "insufficient_funds"),
            EconomyError::AlreadyOwned => (StatusCode::CONFLICT, "already_owned"),
            EconomyError::NotOwned => (StatusCode::CONFLICT, "not_owned"),
            EconomyError::OrderOwnedByOther => (StatusCode::CONFLICT, "order_owned_by_other"),
            EconomyError::CapReached => (StatusCode::TOO_MANY_REQUESTS, "ad_cap_reached"),
            EconomyError::Store(_) => {
                let EconomyError::Store(inner) = error else {
                    unreachable!()
                };
                return inner.into();
            }
        };
        ApiError::new(status, code, error.to_string())
    }
}

// ---- version gate ---------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct ClientBuild {
    platform: Option<String>,
    build: Option<u32>,
}

/// Refuses builds below the floor on every route, and everything but the
/// config, health and AdMob's callback during maintenance.
///
/// The build may come as query parameters or headers (api.md), because a
/// Unity `UnityWebRequest` sets headers far more easily than it rewrites URLs.
/// A request carrying neither is let through: probes, and AdMob, send nothing.
async fn version_gate(State(state): State<CarromState>, request: Request, next: Next) -> Response {
    // Everything read from the request is owned before the first await: the
    // body is not Sync, so a borrow of the request held across one would make
    // this future unusable as middleware.
    let (platform, build, exempt, socket) = {
        let query = Query::<ClientBuild>::try_from_uri(request.uri())
            .map(|q| q.0)
            .unwrap_or_default();
        let header_value = |name: &str| {
            request
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let platform = query.platform.or_else(|| header_value("x-client-platform"));
        let build = query
            .build
            .or_else(|| header_value("x-client-build").and_then(|b| b.parse().ok()));
        let path = request.uri().path();
        let exempt = ["/app-config", "/health", "/ads/ssv"]
            .iter()
            .any(|p| path.ends_with(p));
        (platform, build, exempt, path.ends_with("/ws"))
    };
    // The socket gates itself: it must upgrade and then close with 4001, which
    // a client can act on. A plain 426 here reaches a WebSocket client as a
    // failed handshake — indistinguishable from a network error — so an old
    // build would retry forever instead of asking the player to update.
    if socket {
        return next.run(request).await;
    }

    if let (Some(platform), Some(build)) = (platform.as_deref().and_then(Platform::parse), build) {
        match state.config.current().await.gate(platform, build) {
            Gate::UpdateRequired => {
                return ApiError::new(
                    StatusCode::UPGRADE_REQUIRED,
                    "update_required",
                    "this version is no longer supported",
                )
                .into_response();
            }
            Gate::Maintenance if !exempt => {
                return ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "maintenance",
                    "back shortly",
                )
                .into_response();
            }
            _ => {}
        }
    }
    next.run(request).await
}

// ---- helpers --------------------------------------------------------------

/// The rules version the caller's app plays (api.md, "Rules versions"): the
/// `rules` query parameter or the `x-client-rules` header, absent meaning 1.
/// Read only where a version decides something: creating and joining rooms.
///
/// # Errors
/// `400 bad_rules` for something that is not a number, and `409
/// rules_mismatch` for a version this server does not play.
pub(crate) fn caller_rules(headers: &HeaderMap, uri: &Uri) -> Result<Rules, ApiError> {
    #[derive(Default, Deserialize)]
    struct Asked {
        rules: Option<String>,
    }
    let asked = Query::<Asked>::try_from_uri(uri)
        .map(|q| q.0.rules)
        .unwrap_or_default()
        .or_else(|| {
            headers
                .get("x-client-rules")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        });
    let number = match asked {
        None => None,
        Some(text) => Some(text.trim().parse::<u32>().map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_rules",
                "rules is the rules version the app plays, a whole number",
            )
        })?),
    };
    Rules::named(number).map_err(unsupported_rules)
}

/// api.md's `409 rules_mismatch`: the version the request needed and the one
/// the server read. Its message must read right on its own, because builds
/// from before versions show it as it comes.
pub(crate) fn rules_mismatch(required: u32, yours: u32, message: &str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "rules_mismatch", message)
        .with("required", required)
        .with("yours", yours)
}

/// `409 rules_mismatch` for a version this server does not play.
pub(crate) fn unsupported_rules(unsupported: Unsupported) -> ApiError {
    let message = if unsupported.app_is_behind() {
        "This version of Carrom Guys is no longer played online. Update the app to play."
    } else {
        "Online play is being updated. Try again in a little while."
    };
    rules_mismatch(unsupported.required, unsupported.yours, message)
}

/// The caller's user id, or why we will not serve them. Tokens for another
/// app are `401 wrong_app` (ADR 0011).
pub(crate) fn caller(state: &CarromState, headers: &HeaderMap) -> Result<Uuid, ApiError> {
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
        .map(|c| c.sub)
        .map_err(|e| token_rejection(&e))
}

/// A kill switch, enforced by the endpoint it guards.
pub(crate) async fn require_flag(
    state: &CarromState,
    name: &str,
) -> Result<CarromConfig, ApiError> {
    let config = state.config.current().await;
    if config.flag(name) {
        Ok(config)
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "feature_disabled",
            format!("{name} is switched off right now"),
        ))
    }
}

fn accounts(state: &CarromState) -> Accounts<'_> {
    Accounts {
        db: &state.db,
        jwt: &state.jwt,
        verifiers: &state.verifiers,
    }
}

// ---- health and config ------------------------------------------------------

/// Carrom's own database, reported apart from `/health` so a carrom outage
/// never takes chess out of the load balancer (ADR 0011).
async fn health(State(state): State<CarromState>) -> Response {
    match sqlx::query("select 1").execute(&state.db).await {
        Ok(_) => Json(json!({
            "status": "ok",
            "postgres": {"state": "up"},
            "rules": Rules::numbers(),
        }))
        .into_response(),
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "status": "degraded",
                "postgres": {"state": "down", "error": e.to_string()},
                "rules": Rules::numbers(),
            })),
        )
            .into_response(),
    }
}

async fn app_config(State(state): State<CarromState>, headers: HeaderMap) -> Response {
    let document = state.config.current().await;
    // The rules versions this binary plays (api.md, "Config"): added when
    // served, never stored, and part of the ETag, so an app holding the
    // document from a server that played other versions fetches it again.
    let mut body = serde_json::to_value(&document).unwrap_or_else(|_| json!({}));
    if let Some(fields) = body.as_object_mut() {
        fields.insert("rules".to_owned(), json!(Rules::numbers()));
    }
    let etag = format!(
        "\"{}-rules-{}\"",
        document.etag().trim_matches('"'),
        Rules::numbers()
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(".")
    );
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return StatusCode::NOT_MODIFIED.into_response();
    }
    ([(header::ETAG, etag)], Json(body)).into_response()
}

/// Checks the `x-admin-token` header against `ADMIN_TOKEN`, in constant time
/// (a timing oracle on a bearer secret is a slow way in). Without a configured
/// token, admin routes do not exist.
pub(crate) fn require_admin(state: &CarromState, headers: &HeaderMap) -> Result<(), ApiError> {
    let Some(expected) = state.admin_token.as_deref() else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "not_enabled",
            "administration is not enabled on this server",
        ));
    };
    let offered = headers
        .get("x-admin-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let same = offered.len() == expected.len()
        && offered
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if same {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "bad_admin_token",
            "wrong admin token",
        ))
    }
}

/// Replaces the whole document, behind `ADMIN_TOKEN`, as chess's does.
async fn put_config(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(document): ApiJson<CarromConfig>,
) -> Result<Json<CarromConfig>, ApiError> {
    require_admin(&state, &headers)?;
    Ok(Json(state.config.save(&document).await?))
}

// ---- accounts ---------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct UserView {
    pub id: Uuid,
    pub public_id: String,
    pub name: String,
    pub age_bracket: &'static str,
    pub guest: bool,
}

impl From<crate::store::User> for UserView {
    fn from(user: crate::store::User) -> Self {
        Self {
            id: user.id,
            public_id: user.public_id,
            name: user.display_name,
            age_bracket: user.age_bracket.as_str(),
            guest: user.is_guest,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Session {
    pub access_token: String,
    pub refresh_token: String,
    /// Not in api.md; additive, so the client can refresh ahead of expiry.
    pub expires_in: i64,
    pub user: UserView,
}

#[derive(Debug, Deserialize)]
pub struct ExchangeRequest {
    pub provider: String,
    pub token: String,
    pub age_bracket: Option<String>,
    pub display_name: Option<String>,
    /// Salted SHA-256 of the phone's device identifier (device binding).
    pub device_fingerprint: Option<String>,
}

async fn session(state: &CarromState, signed_in: SignedIn) -> Result<Json<Session>, ApiError> {
    // Every account gets its wallet and starter kit on the way through
    // sign-in. Idempotent, so it costs one round trip and fixes any account
    // that somehow missed it.
    store::ensure_account(&state.db, signed_in.user.id).await?;
    Ok(Json(Session {
        access_token: signed_in.access_token,
        refresh_token: signed_in.refresh_token,
        expires_in: ACCESS_TOKEN_TTL.num_seconds(),
        user: signed_in.user.into(),
    }))
}

async fn exchange(
    State(state): State<CarromState>,
    ApiJson(request): ApiJson<ExchangeRequest>,
) -> Result<Json<Session>, ApiError> {
    let signed_in = if request.provider == play_games::PROVIDER {
        exchange_play_games(&state, &request).await?
    } else {
        accounts(&state)
            .exchange(Credentials {
                provider: &request.provider,
                token: &request.token,
                age_bracket: request.age_bracket.as_deref(),
                display_name: request.display_name.as_deref(),
            })
            .await?
    };
    if let Some(fingerprint) = request.device_fingerprint.as_deref() {
        store::record_device(&state.db, signed_in.user.id, fingerprint).await?;
    }
    session(&state, signed_in).await
}

/// Play Games sign-in: the code is checked with Google first, then the shared
/// account rules run on the identity it names (contract §4).
///
/// Google redeems a code once, and a first sign-in spends it before learning
/// the account is new. So a sign-in that stops at `age_bracket_required`
/// keeps the identity for the retry that answers the age gate with the same
/// code; any other retry needs a fresh code.
async fn exchange_play_games(
    state: &CarromState,
    request: &ExchangeRequest,
) -> Result<SignedIn, ApiError> {
    let play = state
        .play_games
        .as_deref()
        .ok_or_else(|| play_games_not_configured(Endpoint::Exchange))?;
    let identity = match play.take_awaiting_age(&request.token) {
        Some(identity) => identity,
        None => play
            .verify(&request.token)
            .await
            .map_err(|e| play_games_error(e, Endpoint::Exchange))?,
    };
    // Named after the Play Games profile only when the app sent no name, the
    // name passes carrom's own rules, and the account is not a child's:
    // children keep the name the game gives them, as PATCH /me enforces.
    let child =
        request.age_bracket.as_deref().and_then(AgeBracket::parse) == Some(AgeBracket::Under13);
    let mut account = identity.clone();
    account.display_name = account
        .display_name
        .filter(|_| !child)
        .and_then(|name| super::profile::check_name(&name).ok());
    let signed_in = accounts(state)
        .exchange_verified(
            account,
            request.age_bracket.as_deref(),
            request.display_name.as_deref(),
        )
        .await;
    if let Err(error) = &signed_in
        && error.code() == "age_bracket_required"
    {
        play.await_age(&request.token, identity);
    }
    signed_in
}

/// Which endpoint a Play Games failure is answered on. Each answers in the
/// codes it already uses for Google, so the app reads one vocabulary per
/// endpoint whatever the provider.
#[derive(Clone, Copy)]
enum Endpoint {
    Exchange,
    Link,
}

fn play_games_not_configured(endpoint: Endpoint) -> ApiError {
    match endpoint {
        Endpoint::Exchange => ApiError::new(
            StatusCode::BAD_REQUEST,
            "unknown_provider",
            format!("no verifier for `{}`", play_games::PROVIDER),
        ),
        Endpoint::Link => ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "provider_not_configured",
            format!(
                "{} sign-in is not set up on this server yet",
                play_games::PROVIDER
            ),
        ),
    }
}

/// The codes are the ones each endpoint already uses for Google; the message
/// is the error's fixed sentence, never Google's answer (that is logged).
fn play_games_error(error: PlayGamesError, endpoint: Endpoint) -> ApiError {
    match (error, endpoint) {
        (PlayGamesError::Refused, Endpoint::Exchange) => {
            ApiError::new(StatusCode::UNAUTHORIZED, "bad_identity", error.to_string())
        }
        (PlayGamesError::Refused, Endpoint::Link) => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "bad_identity_token",
            error.to_string(),
        ),
        // Not the player's fault and not a bad code: say so, so the app
        // offers a retry rather than telling them their account is wrong. A
        // server Google refuses and a Google that is down read the same to a
        // player; the log tells them apart.
        (PlayGamesError::Misconfigured | PlayGamesError::Unavailable, _) => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "provider_unavailable",
            error.to_string(),
        ),
    }
}

#[derive(Debug, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

async fn refresh(
    State(state): State<CarromState>,
    ApiJson(request): ApiJson<RefreshRequest>,
) -> Result<Json<Session>, ApiError> {
    let signed_in = accounts(&state).refresh(&request.refresh_token).await?;
    session(&state, signed_in).await
}

#[derive(Debug, Deserialize)]
pub struct LinkRequest {
    pub provider: String,
    pub token: String,
}

async fn link(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<LinkRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let me = caller(&state, &headers)?;
    let user = if request.provider == play_games::PROVIDER {
        let play = state
            .play_games
            .as_deref()
            .ok_or_else(|| play_games_not_configured(Endpoint::Link))?;
        let identity = play
            .verify(&request.token)
            .await
            .map_err(|e| play_games_error(e, Endpoint::Link))?;
        accounts(&state).link_verified(me, &identity).await?
    } else {
        accounts(&state)
            .link(me, &request.provider, &request.token)
            .await?
    };
    Ok(Json(json!({ "user": UserView::from(user) })))
}

pub(crate) async fn current_user(
    state: &CarromState,
    headers: &HeaderMap,
) -> Result<crate::store::User, ApiError> {
    let id = caller(state, headers)?;
    crate::store::user(&state.db, id)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "unknown account"))
}

async fn me(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let user = current_user(&state, &headers).await?;
    let id = user.id;
    Ok(Json(json!({
        "user": UserView::from(user),
        "wallet": state.wallet(id).await?,
        "inventory": store::inventory(&state.db, id).await?,
        "equipped": store::equipped(&state.db, id).await?,
        "avatar": super::profile::avatar(&state.db, id).await?,
    })))
}

/// 24 hours' grace, then the sweeper erases it; signing in again inside the
/// window restores it. The same code as chess's, on carrom's database.
async fn delete_me(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let me = caller(&state, &headers)?;
    crate::store::request_deletion(&state.db, me).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- economy reads ------------------------------------------------------------

/// The price served is the one `/shop/buy` charges: the configured price,
/// clamped the same way.
async fn get_catalog(State(state): State<CarromState>) -> Json<serde_json::Value> {
    let price = state.config.current().await.room_cards.sane().price_coins;
    Json(json!({
        "items": catalog::ITEMS,
        "room_card_price_coins": price,
        "iap_products": catalog::iap_products(),
    }))
}

async fn wallet(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let wallet = state.wallet(me).await?;
    // The wallet's own fields, as `/me` shows them: `next_card_at` is absent,
    // not null, while no refill runs.
    let mut body = json!(wallet);
    body["recent"] = json!(store::recent_ledger(&state.db, me, 20).await?);
    Ok(Json(body))
}
