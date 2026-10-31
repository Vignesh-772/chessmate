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
use super::account::{self, Event};
use super::apple::{self, AppleError};
use super::catalog;
use super::config::{CarromConfig, Gate};
use super::hub::Features;
use super::link_codes;
use super::play_games::{self, PlayGamesError};
use super::store::{self, EconomyError};
use super::versions::{Rules, Unsupported};
use crate::accounts::{Accounts, EmailJoining, SignedIn, exchange_rejection, link_rejection};
use crate::api::{ApiError, ApiJson, token_rejection};
use crate::auth::jwt::{ACCESS_TOKEN_TTL, AgeBracket};
use crate::auth::verifier::{VerifiedIdentity, VerifyError};
use crate::config::Platform;

pub fn router(state: CarromState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/app-config", get(app_config).put(put_config))
        .route("/auth/exchange", post(exchange))
        .route("/auth/refresh", post(refresh))
        .route("/auth/link", post(link))
        .route(
            "/auth/link-code",
            post(link_codes::create)
                .get(link_codes::status)
                .delete(link_codes::cancel_route),
        )
        .route("/auth/link-code/check", post(link_codes::check))
        .route("/auth/link-code/redeem", post(link_codes::redeem))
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

/// What the caller's app can show beyond every build (api.md, "Features"):
/// the `features` query parameter or the `x-client-features` header, a
/// comma-separated list, absent meaning none. Unknown names are ignored.
pub(crate) fn caller_features(headers: &HeaderMap, uri: &Uri) -> Features {
    #[derive(Default, Deserialize)]
    struct Asked {
        features: Option<String>,
    }
    let asked = Query::<Asked>::try_from_uri(uri)
        .map(|q| q.0.features)
        .unwrap_or_default()
        .or_else(|| {
            headers
                .get("x-client-features")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        });
    Features::named(asked.as_deref())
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

/// The caller's account when the request carries a Bearer, for routes that
/// take one but do not need it (link codes). No header is None; a header
/// that is expired, bad or names an account waiting to be deleted is `401`,
/// as on every Bearer route.
pub(crate) async fn optional_user(
    state: &CarromState,
    headers: &HeaderMap,
) -> Result<Option<crate::store::User>, ApiError> {
    if headers.get(header::AUTHORIZATION).is_none() {
        return Ok(None);
    }
    current_user(state, headers).await.map(Some)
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
        // Linked, never merged (carrom-guys ADR 0008): only a link-code
        // redeem moves an identity, so a verified address joins nothing.
        email_joining: EmailJoining::Never,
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

/// The providers `/auth/exchange` takes on this server, ascending (api.md,
/// `auth_providers`): `device` always, and each other once its credentials
/// are set. The app offers Sign in with Apple only when `apple` is here.
#[must_use]
pub fn auth_providers(state: &CarromState) -> Vec<&'static str> {
    let mut providers = vec!["device"];
    if state.play_games.is_some() {
        providers.push(play_games::PROVIDER);
    }
    if state.apple.is_some() {
        providers.push(apple::PROVIDER);
    }
    if state.verifiers.google.is_some() {
        providers.push("google");
    }
    providers.sort_unstable();
    providers
}

async fn app_config(State(state): State<CarromState>, headers: HeaderMap) -> Response {
    let document = state.config.current().await;
    // The rules versions this binary plays and the providers it signs in
    // with (api.md, "Config"): added when served, never stored, and part of
    // the ETag, so an app holding the document from a server that played
    // other versions, or had other credentials, fetches it again.
    let providers = auth_providers(&state);
    let mut body = serde_json::to_value(&document).unwrap_or_else(|_| json!({}));
    if let Some(fields) = body.as_object_mut() {
        fields.insert("rules".to_owned(), json!(Rules::numbers()));
        fields.insert("auth_providers".to_owned(), json!(providers));
    }
    let etag = format!(
        "\"{}-rules-{}-auth-{}\"",
        document.etag().trim_matches('"'),
        Rules::numbers()
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join("."),
        providers.join(".")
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
    /// Apple only: the raw nonce whose SHA-256 is in the token.
    pub nonce: Option<String>,
    /// Apple only: the credential's authorization code, traded for the
    /// refresh token a deletion revokes.
    pub authorization_code: Option<String>,
    /// Whether an account waiting to be deleted comes back. Absent means
    /// false for `device` and true for the rest, which is what builds from
    /// before the field expect: a guest's launch never restores, a sign-in
    /// the player pressed does.
    pub restore: Option<bool>,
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
    let restore = request.restore.unwrap_or(request.provider != "device");
    let signed_in = match request.provider.as_str() {
        play_games::PROVIDER => exchange_play_games(&state, &request, restore).await?,
        apple::PROVIDER => exchange_apple(&state, &request, restore).await?,
        provider => {
            let identity = state
                .verifiers
                .verify(provider, &request.token)
                .map_err(exchange_rejection)?;
            accounts(&state)
                .exchange_restoring(
                    identity,
                    request.age_bracket.as_deref(),
                    request.display_name.as_deref(),
                    restore,
                )
                .await?
        }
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
    restore: bool,
) -> Result<SignedIn, ApiError> {
    let play = state
        .play_games
        .as_deref()
        .ok_or_else(|| play_games_not_configured(Endpoint::Exchange))?;
    let verified = match play.take_awaiting_age(&request.token) {
        Some(verified) => verified,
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
    let mut player = verified.player.clone();
    player.display_name = player
        .display_name
        .filter(|_| !child)
        .and_then(|name| super::profile::check_name(&name).ok());
    let signed_in = accounts(state)
        .exchange_restoring(
            player,
            request.age_bracket.as_deref(),
            request.display_name.as_deref(),
            restore,
        )
        .await;
    match &signed_in {
        Ok(signed_in) => {
            account::record_google(&state.db, signed_in.user.id, verified.google.as_ref()).await;
        }
        Err(error) if error.code() == "age_bracket_required" => {
            play.await_age(&request.token, verified);
        }
        Err(_) => {}
    }
    signed_in
}

/// Sign in with Apple: the token is verified with this request's nonce, every
/// refusal that leaves the nonce good for a retry (the age gate, a deletion
/// not restored) is answered before it is spent, and only then is the
/// session issued. Apple's authorization code is traded afterwards, for the
/// refresh token a deletion revokes.
async fn exchange_apple(
    state: &CarromState,
    request: &ExchangeRequest,
    restore: bool,
) -> Result<SignedIn, ApiError> {
    let apple = state.apple.as_deref().ok_or_else(|| {
        exchange_rejection(VerifyError::UnknownProvider(apple::PROVIDER.to_owned()))
    })?;
    let nonced = apple
        .verify(&request.token, request.nonce.as_deref())
        .await
        .map_err(|e| apple_error(e, Endpoint::Exchange))?;
    let nonce = request.nonce.as_deref().unwrap_or_default();
    if apple::nonce_spent(&state.db, nonce).await? {
        return Err(apple_error(AppleError::Refused, Endpoint::Exchange));
    }
    let accounts = accounts(state);
    accounts
        .admit(&nonced.identity, request.age_bracket.as_deref(), restore)
        .await?;
    if !apple::spend_nonce(&state.db, nonce, nonced.expires_at).await? {
        return Err(apple_error(AppleError::Refused, Endpoint::Exchange));
    }
    let signed_in = accounts
        .exchange_restoring(
            nonced.identity.clone(),
            request.age_bracket.as_deref(),
            request.display_name.as_deref(),
            restore,
        )
        .await?;
    apple::keep_authorization(
        &state.db,
        apple,
        signed_in.user.id,
        &nonced,
        request.authorization_code.as_deref(),
    )
    .await;
    Ok(signed_in)
}

/// The codes each endpoint already uses for a refused token and for a
/// provider it cannot reach.
fn apple_error(error: AppleError, endpoint: Endpoint) -> ApiError {
    match (error, endpoint) {
        (AppleError::Refused, Endpoint::Exchange) => {
            ApiError::new(StatusCode::UNAUTHORIZED, "bad_identity", error.to_string())
        }
        (AppleError::Refused, Endpoint::Link) => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "bad_identity_token",
            error.to_string(),
        ),
        (AppleError::Unavailable, _) => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "provider_unavailable",
            error.to_string(),
        ),
    }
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
    /// Apple only, as on `/auth/exchange`.
    pub nonce: Option<String>,
    pub authorization_code: Option<String>,
}

async fn link(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<LinkRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // The account first, so a token for an account waiting to be deleted
    // attaches nothing to it.
    let me = current_user(&state, &headers).await?.id;
    let user = match request.provider.as_str() {
        play_games::PROVIDER => {
            let play = state
                .play_games
                .as_deref()
                .ok_or_else(|| play_games_not_configured(Endpoint::Link))?;
            let verified = play
                .verify(&request.token)
                .await
                .map_err(|e| play_games_error(e, Endpoint::Link))?;
            let user = link_identity(&state, me, &verified.player).await?;
            account::record_google(&state.db, me, verified.google.as_ref()).await;
            user
        }
        apple::PROVIDER => link_apple(&state, me, &request).await?,
        provider => {
            let identity = state
                .verifiers
                .verify(provider, &request.token)
                .map_err(link_rejection)?;
            link_identity(&state, me, &identity).await?
        }
    };
    Ok(Json(json!({ "user": UserView::from(user) })))
}

/// Attaches a verified identity through the shared rules (never moved:
/// `identity_taken`), and writes `identity_linked` when it is new here.
async fn link_identity(
    state: &CarromState,
    me: Uuid,
    identity: &VerifiedIdentity,
) -> Result<crate::store::User, ApiError> {
    let before =
        crate::store::user_for_identity(&state.db, &identity.provider, &identity.subject).await?;
    let user = accounts(state).link_verified(me, identity).await?;
    if before.is_none() {
        account::record(
            &state.db,
            me,
            Event::new("identity_linked").provider(&identity.provider),
        )
        .await?;
        tracing::info!(user = %me, provider = %identity.provider, "identity linked");
    }
    Ok(user)
}

/// Links an Apple ID: verified with its nonce; `identity_taken` answered
/// before the nonce is spent, so the switch to that account can send the
/// same token; the code traded once it is ours.
async fn link_apple(
    state: &CarromState,
    me: Uuid,
    request: &LinkRequest,
) -> Result<crate::store::User, ApiError> {
    let apple = state
        .apple
        .as_deref()
        .ok_or_else(|| link_rejection(VerifyError::UnknownProvider(apple::PROVIDER.to_owned())))?;
    let nonced = apple
        .verify(&request.token, request.nonce.as_deref())
        .await
        .map_err(|e| apple_error(e, Endpoint::Link))?;
    let nonce = request.nonce.as_deref().unwrap_or_default();
    if apple::nonce_spent(&state.db, nonce).await? {
        return Err(apple_error(AppleError::Refused, Endpoint::Link));
    }
    let holder = crate::store::user_for_identity(
        &state.db,
        &nonced.identity.provider,
        &nonced.identity.subject,
    )
    .await?;
    if holder.is_some_and(|h| h.id != me) {
        return Err(crate::store::StoreError::IdentityTaken {
            provider: apple::PROVIDER.to_owned(),
        }
        .into());
    }
    if !apple::spend_nonce(&state.db, nonce, nonced.expires_at).await? {
        return Err(apple_error(AppleError::Refused, Endpoint::Link));
    }
    let user = link_identity(state, me, &nonced.identity).await?;
    apple::keep_authorization(
        &state.db,
        apple,
        me,
        &nonced,
        request.authorization_code.as_deref(),
    )
    .await;
    Ok(user)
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
    let mut conn = state
        .db
        .acquire()
        .await
        .map_err(crate::store::StoreError::from)?;
    let identities = account::identities(&mut conn, id).await?;
    let has_progress = account::has_progress(&mut conn, id).await?;
    drop(conn);
    Ok(Json(json!({
        "user": UserView::from(user),
        "wallet": state.wallet(id).await?,
        "inventory": store::inventory(&state.db, id).await?,
        "equipped": store::equipped(&state.db, id).await?,
        "avatar": super::profile::avatar(&state.db, id).await?,
        "identities": identities,
        "has_progress": has_progress,
        "tournament_trophies": super::tournaments::trophies(&state.db, id).await?,
    })))
}

/// 24 hours' grace, then the sweeper erases it; a sign-in with `restore`
/// inside the window brings it back. The same code as chess's, on carrom's
/// database, and then what linking adds (api.md, "Deleting an account"): the
/// live link code is cancelled, so no phone joins an account on its way out,
/// and Apple's tokens are revoked, as Apple requires.
async fn delete_me(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let me = caller(&state, &headers)?;
    crate::store::request_deletion(&state.db, me).await?;
    link_codes::cancel(&state.db, me, "account deleted").await?;
    if let Some(apple) = state.apple.as_deref() {
        // A failure is logged and retried by the hourly sweep; the deletion
        // stands either way.
        apple::revoke_all(&state.db, apple, me).await;
    }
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
