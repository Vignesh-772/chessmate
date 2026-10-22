//! Link codes (carrom-guys ADR 0008, docs/api.md "Link codes"): a signed-in
//! phone shows six characters, and another phone, Android or iPhone, types
//! them to sign in to the same account.
//!
//! A code is a short secret, so most of this file is about guessing it:
//!
//! - It is never stored. The server keeps an HMAC of its first three
//!   characters, which finds it, and of all six, which proves it, keyed from
//!   `JWT_SECRET_CARROM`.
//! - It lives ten minutes and works once, and an account has one at a time.
//! - A wrong guess whose first three characters name a live code counts
//!   against that code, and the fifth locks it.
//! - Each caller (device fingerprint, signed-in account, address) gets five
//!   wrong guesses in 15 minutes (twenty an hour for an address), and the
//!   whole server 300 an hour. Those counts live in this process's memory:
//!   the server is one process, and a restart clearing them costs little
//!   against a ten-minute code.
//!
//! A redeem never merges two accounts. It signs the phone in to the code's
//! account and attaches the phone's own identities where nothing is lost
//! (`account::attach`).

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{ConnectInfo, FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::PgPool;
use uuid::Uuid;

use super::CarromState;
use super::account::{self, Attached, Event};
use super::api::{Session, UserView, current_user, optional_user, require_flag};
use super::apple::{self, AppleError};
use super::config::flag;
use super::play_games::{self, PlayGamesError};
use crate::api::{ApiError, ApiJson};
use crate::auth::jwt::{ACCESS_TOKEN_TTL, RefreshToken};
use crate::auth::verifier::{DeviceVerifier, NoncedIdentity, VerifiedIdentity, VerifyError};
use crate::config::Platform;
use crate::store::{self, CODE_ALPHABET, StoreError, User};

/// Characters in a code.
pub const LENGTH: usize = 6;
/// How long a code lives, in seconds (api.md's `expires_in`).
pub const LIFETIME_SECONDS: i64 = 600;
/// Codes an account may make in an hour.
pub const PER_HOUR: i64 = 5;
/// Wrong guesses that lock a code.
pub const LOCK_AFTER: i32 = 5;
/// Tries at drawing a code whose first three characters no live code has.
const DRAWS: usize = 8;

/// Wrong guesses a device fingerprint or a signed-in account may make.
const CALLER_TRIES: usize = 5;
const CALLER_WINDOW: Duration = Duration::from_secs(15 * 60);
/// Wrong guesses one address may make.
const ADDRESS_TRIES: usize = 20;
const ADDRESS_WINDOW: Duration = Duration::from_secs(60 * 60);
/// Wrong guesses the whole server takes before it stops answering codes.
pub const SERVER_TRIES: u32 = 300;
const SERVER_WINDOW: Duration = Duration::from_secs(60 * 60);
/// A ceiling on callers remembered, so a flood of made-up fingerprints
/// cannot grow the map without bound.
const MAX_TRACKED: usize = 100_000;

type HmacSha256 = Hmac<Sha256>;

/// The key the code hashes are made with, and the wrong-guess counts.
pub struct LinkCodes {
    key: Vec<u8>,
    limits: Mutex<Limits>,
}

impl LinkCodes {
    /// Keyed from the app's token secret: rotating it voids every live code.
    #[must_use]
    pub fn new(secret: &[u8]) -> Self {
        Self {
            key: hmac(secret, b"carrom link codes v1"),
            limits: Mutex::new(Limits::default()),
        }
    }

    fn prefix_hash(&self, code: &str) -> Vec<u8> {
        hmac(&self.key, format!("prefix:{}", &code[..3]).as_bytes())
    }

    fn code_hash(&self, code: &str) -> Vec<u8> {
        hmac(&self.key, format!("code:{code}").as_bytes())
    }

    fn refused(&self, caller: &Caller) -> Option<Duration> {
        self.limits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .refused(caller, Instant::now())
    }

    fn wrong_try(&self, caller: &Caller) -> bool {
        self.limits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .wrong_try(caller, Instant::now())
    }
}

fn hmac(key: &[u8], message: &[u8]) -> Vec<u8> {
    // HMAC takes a key of any length; this cannot fail.
    let mut mac = HmacSha256::new_from_slice(key).unwrap_or_else(|_| unreachable!());
    mac.update(message);
    mac.finalize().into_bytes().to_vec()
}

/// Compares two hashes in constant time.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A typed code as the server reads it: spaces and hyphens dropped and
/// upper-cased. None unless that leaves six characters of the alphabet.
#[must_use]
pub fn normalise(raw: &str) -> Option<String> {
    let code: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == LENGTH && code.bytes().all(|b| CODE_ALPHABET.contains(&b))).then_some(code)
}

fn draw(rng: &mut impl rand::Rng) -> String {
    (0..LENGTH)
        .map(|_| CODE_ALPHABET[rng.random_range(0..CODE_ALPHABET.len())] as char)
        .collect()
}

// ---- wrong-guess limits ------------------------------------------------------

/// Who is guessing: each one is counted on its own.
#[derive(Debug, Clone, Default)]
pub struct Caller {
    pub fingerprint: Option<String>,
    pub account: Option<Uuid>,
    pub address: Option<String>,
}

impl Caller {
    fn keys(&self) -> Vec<(String, Duration, usize)> {
        let mut keys = Vec::with_capacity(3);
        if let Some(fingerprint) = &self.fingerprint {
            keys.push((format!("fp:{fingerprint}"), CALLER_WINDOW, CALLER_TRIES));
        }
        if let Some(account) = self.account {
            keys.push((format!("acct:{account}"), CALLER_WINDOW, CALLER_TRIES));
        }
        if let Some(address) = &self.address {
            keys.push((format!("addr:{address}"), ADDRESS_WINDOW, ADDRESS_TRIES));
        }
        keys
    }
}

/// Wrong guesses, by caller and in all. Pure: the clock is passed in, so the
/// windows are tested without waiting.
#[derive(Debug, Default)]
pub struct Limits {
    /// The most recent wrong guesses of each caller, oldest first, at most
    /// as many as that caller's limit.
    tries: HashMap<String, VecDeque<Instant>>,
    /// The server-wide count: when its hour began, and the guesses in it.
    server: Option<(Instant, u32)>,
}

impl Limits {
    /// How long until this caller may guess again, or None when it may now.
    pub fn refused(&mut self, caller: &Caller, now: Instant) -> Option<Duration> {
        let mut wait: Option<Duration> = None;
        let mut longest = |d: Duration| wait = Some(wait.map_or(d, |w| w.max(d)));
        if let Some((start, count)) = self.server {
            let end = start + SERVER_WINDOW;
            if now < end && count >= SERVER_TRIES {
                longest(end - now);
            }
        }
        for (key, window, max) in caller.keys() {
            let Some(times) = self.tries.get_mut(&key) else {
                continue;
            };
            while times
                .front()
                .is_some_and(|t| now.duration_since(*t) >= window)
            {
                times.pop_front();
            }
            if times.len() >= max
                && let Some(oldest) = times.front()
            {
                longest((*oldest + window).saturating_duration_since(now));
            }
        }
        wait
    }

    /// Counts a wrong guess against the caller and the server. True when
    /// this guess is the one that reached the server-wide limit.
    pub fn wrong_try(&mut self, caller: &Caller, now: Instant) -> bool {
        for (key, _, max) in caller.keys() {
            let times = self.tries.entry(key).or_default();
            times.push_back(now);
            while times.len() > max {
                times.pop_front();
            }
        }
        if self.tries.len() > MAX_TRACKED {
            self.tries.retain(|key, times| {
                let window = if key.starts_with("addr:") {
                    ADDRESS_WINDOW
                } else {
                    CALLER_WINDOW
                };
                times
                    .back()
                    .is_some_and(|t| now.duration_since(*t) < window)
            });
            if self.tries.len() > MAX_TRACKED {
                // Still flooded: the server-wide limit is what holds now.
                self.tries.clear();
            }
        }
        let count = match self.server {
            Some((start, count)) if now < start + SERVER_WINDOW => count + 1,
            _ => {
                self.server = Some((now, 0));
                1
            }
        };
        if let Some((_, held)) = self.server.as_mut() {
            *held = count;
        }
        count == SERVER_TRIES
    }
}

/// The socket's peer, when the server was started with connect info.
pub struct Peer(Option<SocketAddr>);

impl<S: Send + Sync> FromRequestParts<S> for Peer {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|info| info.0),
        ))
    }
}

/// The caller's address: the last `X-Forwarded-For` entry, which our own
/// proxy (Caddy) adds, or else the socket's peer.
fn address(headers: &HeaderMap, peer: &Peer) -> Option<String> {
    headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .rfind(|v| !v.is_empty())
        .map(str::to_owned)
        .or_else(|| peer.0.map(|p| p.ip().to_string()))
}

/// A device fingerprint as api.md defines one; anything else is ignored.
fn valid_fingerprint(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|f| {
            f.len() == 64
                && f.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .map(str::to_owned)
}

/// The first characters of a fingerprint, for a log line that must never
/// carry the whole of one.
fn fingerprint_hint(fingerprint: Option<&str>) -> &str {
    fingerprint.map_or("", |f| &f[..8.min(f.len())])
}

/// The platform the request says it comes from (`platform` or
/// `x-client-platform`), as api.md names it.
fn caller_platform(headers: &HeaderMap, uri: &Uri) -> Option<&'static str> {
    #[derive(Default, Deserialize)]
    struct Asked {
        platform: Option<String>,
    }
    Query::<Asked>::try_from_uri(uri)
        .map(|q| q.0.platform)
        .unwrap_or_default()
        .or_else(|| {
            headers
                .get("x-client-platform")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        })
        .and_then(|p| Platform::parse(&p))
        .map(|p| match p {
            Platform::Android => "android",
            Platform::Ios => "ios",
        })
}

// ---- storage -----------------------------------------------------------------

/// Marks every code past its expiry as expired, freeing its prefix and its
/// account's slot. On its own statement, never inside another transaction:
/// it touches many accounts' rows, and two transactions doing that in
/// different orders could deadlock.
async fn expire_stale(pool: &PgPool) -> Result<(), StoreError> {
    sqlx::query(
        "update link_codes set ended = 'expired', ended_at = expires_at \
         where ended is null and expires_at <= now()",
    )
    .execute(pool)
    .await?;
    Ok(())
}

enum Made {
    Code(String, DateTime<Utc>),
    TooMany(i64),
    Busy,
}

async fn make(pool: &PgPool, codes: &LinkCodes, user: Uuid) -> Result<Made, StoreError> {
    expire_stale(pool).await?;
    let mut tx = pool.begin().await?;
    // One account's codes are made one at a time, so the one-live-code rule
    // below never meets itself. The account's row is locked before its codes,
    // as in a redeem, and `no key update` because every insert that names the
    // account (an event, a code) takes a key-share lock on it: a full `for
    // update` would wait on a cancel holding a code and deadlock with it.
    sqlx::query("select 1 from users where id = $1 for no key update")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    let (made, wait): (i64, Option<i64>) = sqlx::query_as(
        "select count(*), \
                ceil(extract(epoch from min(created_at) + interval '1 hour' - now()))::bigint \
           from link_codes where user_id = $1 and created_at > now() - interval '1 hour'",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if made >= PER_HOUR {
        tx.rollback().await?;
        return Ok(Made::TooMany(wait.unwrap_or(60).max(1)));
    }
    let earlier: Option<(String,)> = sqlx::query_as(
        "update link_codes \
            set ended = case when expires_at > now() then 'cancelled' else 'expired' end, \
                ended_at = case when expires_at > now() then now() else expires_at end \
          where user_id = $1 and ended is null returning ended",
    )
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    if earlier.is_some_and(|(ended,)| ended == "cancelled") {
        account::record(&mut *tx, user, Event::new("link_code_cancelled")).await?;
        tracing::info!(%user, why = "replaced", "link code cancelled");
    }
    let mut made = None;
    for _ in 0..DRAWS {
        let code = draw(&mut rand::rng());
        let inserted: Option<(DateTime<Utc>,)> = sqlx::query_as(
            "insert into link_codes (id, user_id, prefix_hash, code_hash, expires_at) \
             values ($1, $2, $3, $4, now() + make_interval(secs => $5)) \
             on conflict do nothing returning expires_at",
        )
        .bind(Uuid::new_v4())
        .bind(user)
        .bind(codes.prefix_hash(&code))
        .bind(codes.code_hash(&code))
        .bind(LIFETIME_SECONDS as f64)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((expires_at,)) = inserted {
            made = Some((code, expires_at));
            break;
        }
    }
    let Some((code, expires_at)) = made else {
        tx.rollback().await?;
        tracing::error!(%user, draws = DRAWS, "no free link code could be drawn: are there thousands live?");
        return Ok(Made::Busy);
    };
    account::record(&mut *tx, user, Event::new("link_code_created")).await?;
    tx.commit().await?;
    tracing::info!(%user, "link code created");
    Ok(Made::Code(code, expires_at))
}

/// Cancels the account's live code, if it has one. Returns whether it did.
///
/// # Errors
/// If the database cannot be reached.
pub async fn cancel(pool: &PgPool, user: Uuid, why: &str) -> Result<bool, StoreError> {
    let mut tx = pool.begin().await?;
    let cancelled = sqlx::query(
        "update link_codes set ended = 'cancelled', ended_at = now() \
         where user_id = $1 and ended is null and expires_at > now()",
    )
    .bind(user)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if cancelled {
        account::record(&mut *tx, user, Event::new("link_code_cancelled")).await?;
    }
    tx.commit().await?;
    if cancelled {
        tracing::info!(%user, why, "link code cancelled");
    }
    Ok(cancelled)
}

struct Open {
    id: Uuid,
    user_id: Uuid,
    code_hash: Vec<u8>,
    expires_at: DateTime<Utc>,
}

async fn open_by_prefix(pool: &PgPool, prefix_hash: &[u8]) -> Result<Option<Open>, StoreError> {
    let row: Option<(Uuid, Uuid, Vec<u8>, DateTime<Utc>)> = sqlx::query_as(
        "select id, user_id, code_hash, expires_at from link_codes \
         where prefix_hash = $1 and ended is null and expires_at > now()",
    )
    .bind(prefix_hash)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id, user_id, code_hash, expires_at)| Open {
        id,
        user_id,
        code_hash,
        expires_at,
    }))
}

/// Counts a wrong guess against the code it nearly named; the fifth locks it.
async fn count_against(pool: &PgPool, code: Uuid) -> Result<(), StoreError> {
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, i32, Option<String>)> = sqlx::query_as(
        "update link_codes \
            set wrong_tries = wrong_tries + 1, \
                ended = case when wrong_tries + 1 >= $2 then 'locked' end, \
                ended_at = case when wrong_tries + 1 >= $2 then now() end \
          where id = $1 and ended is null returning user_id, wrong_tries, ended",
    )
    .bind(code)
    .bind(LOCK_AFTER)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((user, tries, ended)) = row {
        if ended.as_deref() == Some("locked") {
            account::record(&mut *tx, user, Event::new("link_code_locked")).await?;
            tracing::warn!(%user, tries, "link code locked after wrong tries");
        } else {
            tracing::info!(%user, tries, "a wrong try against a live link code");
        }
    }
    tx.commit().await?;
    Ok(())
}

// ---- the routes on the phone that has the account ----------------------------

/// `POST /auth/link-code`: a new code for the caller's account.
pub async fn create(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_flag(&state, flag::LINK_CODES).await?;
    let user = current_user(&state, &headers).await?;
    match make(&state.db, &state.link_codes, user.id).await? {
        Made::Code(code, expires_at) => Ok((
            StatusCode::CREATED,
            Json(json!({"code": code, "expires_at": expires_at, "expires_in": LIFETIME_SECONDS})),
        )
            .into_response()),
        Made::TooMany(wait) => Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_link_codes",
            "too many link codes this hour",
        )
        .with("retry_after", wait)),
        Made::Busy => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "link_codes_busy",
            "no link code is free right now; try again",
        )),
    }
}

/// `GET /auth/link-code`: what became of the newest code made in the last
/// hour. The phone showing the code polls it.
pub async fn status(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    require_flag(&state, flag::LINK_CODES).await?;
    let user = current_user(&state, &headers).await?;
    type Row = (
        DateTime<Utc>,
        Option<String>,
        Option<DateTime<Utc>>,
        Option<String>,
        bool,
    );
    let row: Option<Row> = sqlx::query_as(
        "select expires_at, ended, ended_at, used_platform, expires_at > now() from link_codes \
         where user_id = $1 and created_at > now() - interval '1 hour' \
         order by created_at desc limit 1",
    )
    .bind(user.id)
    .fetch_optional(&state.db)
    .await
    .map_err(StoreError::from)?;
    let body = match row {
        None => json!({"status": "none"}),
        Some((expires_at, None, _, _, true)) => json!({"status": "live", "expires_at": expires_at}),
        Some((expires_at, None, _, _, false)) => {
            json!({"status": "expired", "expires_at": expires_at})
        }
        Some((expires_at, Some(ended), ended_at, platform, _)) => match ended.as_str() {
            "used" => json!({"status": "used", "used_at": ended_at, "platform": platform}),
            "expired" => json!({"status": "expired", "expires_at": expires_at}),
            "locked" => json!({"status": "locked"}),
            _ => json!({"status": "cancelled"}),
        },
    };
    Ok(Json(body))
}

/// `DELETE /auth/link-code`: cancels the live code; 204 whether or not there
/// was one.
pub async fn cancel_route(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    require_flag(&state, flag::LINK_CODES).await?;
    let user = current_user(&state, &headers).await?;
    cancel(&state.db, user.id, "asked").await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- the routes on the other phone --------------------------------------------

#[derive(Debug, Deserialize)]
pub struct CheckRequest {
    pub code: String,
    pub device_fingerprint: Option<String>,
}

/// An identity offered with a redeem, as `/auth/link` takes one.
#[derive(Debug, Deserialize)]
pub struct Proof {
    pub provider: String,
    pub token: String,
    pub nonce: Option<String>,
    pub authorization_code: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RedeemRequest {
    pub code: String,
    pub device: Option<String>,
    pub device_fingerprint: Option<String>,
    pub identity: Option<Proof>,
    pub leave_behind: Option<String>,
}

/// A code that matched, and who is asking.
struct Found {
    id: Uuid,
    account: User,
    expires_at: DateTime<Utc>,
    bearer: Option<User>,
}

fn bad_code() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "bad_link_code",
        "that code did not work; codes last 10 minutes",
    )
}

/// What `check` and `redeem` share: the switch, the caller, the format, the
/// limits and the lookup. Only a lookup that finds nothing counts as a wrong
/// try; a malformed code or a refused caller does not.
async fn find(
    state: &CarromState,
    headers: &HeaderMap,
    peer: &Peer,
    raw_code: &str,
    raw_fingerprint: Option<&str>,
) -> Result<Found, ApiError> {
    require_flag(state, flag::LINK_CODES).await?;
    let bearer = optional_user(state, headers).await?;
    let code = normalise(raw_code).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_link_code_format",
            "a link code is 6 letters and digits",
        )
    })?;
    let caller = Caller {
        fingerprint: valid_fingerprint(raw_fingerprint),
        account: bearer.as_ref().map(|u| u.id),
        address: address(headers, peer),
    };
    if let Some(wait) = state.link_codes.refused(&caller) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "too many wrong codes; wait a while",
        )
        .with(
            "retry_after",
            (wait.as_secs() + u64::from(wait.subsec_nanos() > 0)).max(1),
        ));
    }

    let open = open_by_prefix(&state.db, &state.link_codes.prefix_hash(&code)).await?;
    let matched = match open {
        Some(open) if same(&open.code_hash, &state.link_codes.code_hash(&code)) => Some(open),
        Some(near) => {
            count_against(&state.db, near.id).await?;
            None
        }
        None => None,
    };
    let Some(open) = matched else {
        let alarm = state.link_codes.wrong_try(&caller);
        tracing::info!(
            caller = ?caller.account,
            fingerprint = fingerprint_hint(caller.fingerprint.as_deref()),
            "a wrong link code"
        );
        if alarm {
            tracing::error!(
                limit = SERVER_TRIES,
                "link codes: the server-wide wrong-try limit was reached; every check and \
                 redeem is refused for the rest of the hour. Someone may be guessing."
            );
        }
        return Err(bad_code());
    };
    // A code's account waiting to be deleted had its code cancelled; this is
    // the race where both happened at once.
    let account = store::user(&state.db, open.user_id)
        .await?
        .ok_or_else(bad_code)?;
    Ok(Found {
        id: open.id,
        account,
        expires_at: open.expires_at,
        bearer,
    })
}

/// `POST /auth/link-code/check`: whose code this is, and what this phone
/// would leave behind, spending nothing.
pub async fn check(
    State(state): State<CarromState>,
    peer: Peer,
    headers: HeaderMap,
    ApiJson(request): ApiJson<CheckRequest>,
) -> Result<Json<Value>, ApiError> {
    let found = find(
        &state,
        &headers,
        &peer,
        &request.code,
        request.device_fingerprint.as_deref(),
    )
    .await?;
    let mut conn = state.db.acquire().await.map_err(StoreError::from)?;
    let account = account::view(&mut conn, &found.account).await?;
    let current = match &found.bearer {
        Some(user) => Some(account::view(&mut conn, user).await?),
        None => None,
    };
    let same_account = found
        .bearer
        .as_ref()
        .is_some_and(|u| u.id == found.account.id);
    let leave_behind_required = !same_account && current.as_ref().is_some_and(|c| c.has_progress);
    Ok(Json(json!({
        "account": account,
        "expires_at": found.expires_at,
        "current": current,
        "same_account": same_account,
        "leave_behind_required": leave_behind_required,
    })))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotAttached {
    pub provider: String,
    pub reason: &'static str,
}

#[derive(Serialize)]
struct Redeemed {
    #[serde(flatten)]
    session: Session,
    attached: Vec<String>,
    not_attached: Vec<NotAttached>,
}

/// An identity offered with a redeem, once its provider has vouched for it.
struct Offered {
    identity: VerifiedIdentity,
    /// The Google account behind a Play Games code granted `OPEN_ID`.
    google: Option<VerifiedIdentity>,
    /// For Apple: what keeps its nonce spent and its token revocable.
    apple: Option<(NoncedIdentity, String, Option<String>)>,
}

/// Verifies an offered identity as `/auth/link` would, answering a failure
/// with the code `/auth/link` would have used.
async fn verify_offered(state: &CarromState, proof: &Proof) -> Result<Offered, &'static str> {
    match proof.provider.as_str() {
        play_games::PROVIDER => {
            let play = state
                .play_games
                .as_deref()
                .ok_or("provider_not_configured")?;
            let signed_in = play.verify(&proof.token).await.map_err(|e| match e {
                PlayGamesError::Refused => "bad_identity_token",
                PlayGamesError::Misconfigured | PlayGamesError::Unavailable => {
                    "provider_unavailable"
                }
            })?;
            Ok(Offered {
                identity: signed_in.player,
                google: signed_in.google,
                apple: None,
            })
        }
        apple::PROVIDER => {
            let apple = state.apple.as_deref().ok_or("provider_not_configured")?;
            let nonced = apple
                .verify(&proof.token, proof.nonce.as_deref())
                .await
                .map_err(|e| match e {
                    AppleError::Refused => "bad_identity_token",
                    AppleError::Unavailable => "provider_unavailable",
                })?;
            let nonce = proof.nonce.clone().unwrap_or_default();
            if apple::nonce_spent(&state.db, &nonce)
                .await
                .map_err(|_| "provider_unavailable")?
            {
                return Err("bad_identity_token");
            }
            Ok(Offered {
                identity: nonced.identity.clone(),
                google: None,
                apple: Some((nonced, nonce, proof.authorization_code.clone())),
            })
        }
        other => {
            let identity = match other {
                // A guest's device id is the `device` field; offered here it
                // would bypass the fresh-id rule.
                "device" => Err(VerifyError::UnknownProvider(other.to_owned())),
                _ => state.verifiers.verify(other, &proof.token),
            }
            .map_err(|e| match e {
                VerifyError::UnknownProvider(_) => "provider_not_configured",
                _ => "bad_identity_token",
            })?;
            Ok(Offered {
                identity,
                google: None,
                apple: None,
            })
        }
    }
}

/// `POST /auth/link-code/redeem`: signs this phone in to the code's account,
/// attaching its own identities where nothing is lost.
pub async fn redeem(
    State(state): State<CarromState>,
    peer: Peer,
    headers: HeaderMap,
    uri: Uri,
    ApiJson(request): ApiJson<RedeemRequest>,
) -> Result<Json<Value>, ApiError> {
    let found = find(
        &state,
        &headers,
        &peer,
        &request.code,
        request.device_fingerprint.as_deref(),
    )
    .await?;
    let target = found.account.clone();
    let platform = caller_platform(&headers, &uri);

    // Who the phone is now, and whether leaving that account loses anything.
    // Neither refusal spends the code or counts as a wrong try.
    if let Some(bearer) = &found.bearer {
        if bearer.id == target.id {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "same_account",
                "this phone is already signed in to that account",
            ));
        }
        let mut conn = state.db.acquire().await.map_err(StoreError::from)?;
        let current = account::view(&mut conn, bearer).await?;
        let named = request
            .leave_behind
            .as_deref()
            .is_some_and(|p| p.trim().eq_ignore_ascii_case(&bearer.public_id));
        if current.has_progress && !named {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "leave_behind_required",
                "this phone's account has progress; name it to leave it behind",
            )
            .with("current", json!(current)));
        }
    }

    let mut not_attached = Vec::new();
    let device = match request
        .device
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        None => None,
        Some(raw) => match DeviceVerifier.verify(raw) {
            Ok(identity) => Some(identity),
            Err(_) => {
                not_attached.push(NotAttached {
                    provider: "device".to_owned(),
                    reason: "bad_device",
                });
                None
            }
        },
    };
    let offered = match &request.identity {
        None => None,
        Some(proof) => match verify_offered(&state, proof).await {
            Ok(offered) => Some(offered),
            Err(reason) => {
                not_attached.push(NotAttached {
                    provider: proof.provider.clone(),
                    reason,
                });
                None
            }
        },
    };

    let now = Utc::now();
    let mut tx = state.db.begin().await.map_err(StoreError::from)?;
    // The account, then its code: the order `make` locks them in.
    let alive: Option<(i32,)> = sqlx::query_as(
        "select 1 from users where id = $1 and deletion_requested_at is null \
         for no key update",
    )
    .bind(target.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(StoreError::from)?;
    let spent = sqlx::query(
        "update link_codes set ended = 'used', ended_at = now(), used_platform = $2 \
         where id = $1 and ended is null and expires_at > now()",
    )
    .bind(found.id)
    .bind(platform)
    .execute(&mut *tx)
    .await
    .map_err(StoreError::from)?;
    if alive.is_none() || spent.rows_affected() == 0 {
        // Used, cancelled or expired since the lookup a moment ago, or the
        // account asked to be deleted in between.
        tx.rollback().await.map_err(StoreError::from)?;
        return Err(bad_code());
    }

    let mut attached: Vec<String> = Vec::new();
    if let Some(device) = &device {
        match account::attach(&mut tx, target.id, device, false).await? {
            Attached::Taken(_) => not_attached.push(NotAttached {
                provider: "device".to_owned(),
                reason: "identity_taken",
            }),
            _ => attached.push("device".to_owned()),
        }
    }

    let mut apple_kept = None;
    if let Some(offered) = &offered {
        let provider = offered.identity.provider.as_str();
        // Apple's nonce is spent by this redeem, which succeeds; a nonce some
        // other request spent first means the token was used already.
        let fresh = match &offered.apple {
            Some((nonced, nonce, _)) => {
                apple::spend_nonce(&mut *tx, nonce, nonced.expires_at).await?
            }
            None => true,
        };
        if fresh {
            match account::attach(&mut tx, target.id, &offered.identity, true).await? {
                Attached::New => {
                    account::record(
                        &mut *tx,
                        target.id,
                        Event::new("identity_linked").provider(provider),
                    )
                    .await?;
                    tracing::info!(user = %target.id, provider, "identity linked by a link code");
                    attached.push(provider.to_owned());
                }
                Attached::AlreadyOurs => attached.push(provider.to_owned()),
                Attached::MovedFrom(from) => {
                    account::record(
                        &mut *tx,
                        target.id,
                        Event::new("identity_moved_in")
                            .provider(provider)
                            .other(&from.public_id),
                    )
                    .await?;
                    account::record(
                        &mut *tx,
                        from.id,
                        Event::new("identity_moved_out")
                            .provider(provider)
                            .other(&target.public_id),
                    )
                    .await?;
                    if provider == apple::PROVIDER {
                        // Apple's token for that Apple ID goes with it, so
                        // deleting the account it left revokes nothing of
                        // this one's.
                        apple::move_tokens(&mut tx, from.id, target.id, &offered.identity.subject)
                            .await?;
                    }
                    tracing::warn!(
                        user = %target.id, from = %from.id, provider,
                        "identity moved by a link code off an account with no progress"
                    );
                    attached.push(provider.to_owned());
                }
                Attached::Taken(holder) => {
                    tracing::info!(user = %target.id, %holder, provider,
                        "a redeem left an identity on the account that has progress with it");
                    not_attached.push(NotAttached {
                        provider: provider.to_owned(),
                        reason: "identity_taken",
                    });
                }
            }
            if attached.iter().any(|p| p == provider) {
                apple_kept = offered.apple.as_ref();
            }
        } else {
            not_attached.push(NotAttached {
                provider: provider.to_owned(),
                reason: "bad_identity_token",
            });
        }
        if let Some(google) = &offered.google {
            match account::attach(&mut tx, target.id, google, false).await? {
                Attached::New => {
                    account::record(
                        &mut *tx,
                        target.id,
                        Event::new("identity_linked").provider(&google.provider),
                    )
                    .await?;
                    attached.push(google.provider.clone());
                }
                Attached::Taken(holder) => tracing::warn!(
                    user = %target.id, %holder,
                    "a Google identity from Play Games belongs to another account; left there"
                ),
                _ => attached.push(google.provider.clone()),
            }
        }
    }

    let bearer_public = found.bearer.as_ref().map(|u| u.public_id.clone());
    let mut joined = Event::new("link_code_redeemed").platform(platform);
    if let Some(left) = &bearer_public {
        joined = joined.other(left);
    }
    account::record(&mut *tx, target.id, joined).await?;
    if let Some(left) = &found.bearer {
        account::record(
            &mut *tx,
            left.id,
            Event::new("left_behind")
                .other(&target.public_id)
                .platform(platform),
        )
        .await?;
    }

    let access = state
        .jwt
        .issue_access(target.id, target.age_bracket, target.is_guest, now)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()))?;
    let refresh = RefreshToken::generate(now);
    store::store_refresh(&mut *tx, target.id, &refresh).await?;
    tx.commit().await.map_err(StoreError::from)?;

    attached.sort();
    attached.dedup();
    not_attached.sort_by(|a, b| a.provider.cmp(&b.provider));
    tracing::info!(
        user = %target.id,
        left = ?found.bearer.as_ref().map(|u| u.id),
        platform = platform.unwrap_or(""),
        ?attached,
        not_attached = ?not_attached.iter().map(|n| (n.provider.as_str(), n.reason)).collect::<Vec<_>>(),
        "link code redeemed"
    );

    if let Some(fingerprint) = request.device_fingerprint.as_deref() {
        super::store::record_device(&state.db, target.id, fingerprint).await?;
    }
    if let (Some(apple), Some((nonced, _, code))) = (state.apple.as_deref(), apple_kept) {
        apple::keep_authorization(&state.db, apple, target.id, nonced, code.as_deref()).await;
    }
    super::store::ensure_account(&state.db, target.id).await?;

    let redeemed = Redeemed {
        session: Session {
            access_token: access,
            refresh_token: refresh.secret,
            expires_in: ACCESS_TOKEN_TTL.num_seconds(),
            user: UserView::from(target),
        },
        attached,
        not_attached,
    };
    Ok(Json(json!(redeemed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_without_spaces_hyphens_or_case_and_only_from_the_alphabet() {
        assert_eq!(normalise("7kq 2mx").as_deref(), Some("7KQ2MX"));
        assert_eq!(normalise(" 7KQ-2MX ").as_deref(), Some("7KQ2MX"));
        for bad in [
            "7KQ2M", "7KQ2MXX", "7KQ2M0", "OKQ2MX", "1KQ2MX", "IKQ2MX", "LKQ2MX", "7KQ2M!",
            "7KQ2Mé",
        ] {
            assert_eq!(
                normalise(bad),
                None,
                "{bad} is not 6 characters of the alphabet"
            );
        }
    }

    #[test]
    fn a_drawn_code_is_six_characters_of_the_unambiguous_alphabet() {
        let mut rng = rand::rng();
        for _ in 0..500 {
            let code = draw(&mut rng);
            assert_eq!(normalise(&code).as_deref(), Some(code.as_str()), "{code}");
        }
    }

    #[test]
    fn the_stored_hashes_are_keyed_and_never_the_code() {
        let a = LinkCodes::new(b"secret-one");
        let b = LinkCodes::new(b"secret-two");
        assert_ne!(
            a.code_hash("7KQ2MX"),
            b.code_hash("7KQ2MX"),
            "rotating the secret voids codes"
        );
        assert_eq!(
            a.prefix_hash("7KQ2MX"),
            a.prefix_hash("7KQAAA"),
            "the prefix finds the code"
        );
        assert_ne!(
            a.code_hash("7KQ2MX"),
            a.code_hash("7KQAAA"),
            "the rest proves it"
        );
        assert!(
            !a.code_hash("7KQ2MX").windows(6).any(|w| w == b"7KQ2MX"),
            "the code is not in its hash"
        );
    }

    #[test]
    fn five_wrong_tries_in_fifteen_minutes_stop_a_caller_until_the_oldest_ages_out() {
        let mut limits = Limits::default();
        let caller = Caller {
            fingerprint: Some("f".repeat(64)),
            ..Caller::default()
        };
        let start = Instant::now();
        for i in 0..5u64 {
            let at = start + Duration::from_secs(i * 60);
            assert_eq!(
                limits.refused(&caller, at),
                None,
                "try {} is allowed",
                i + 1
            );
            limits.wrong_try(&caller, at);
        }
        let sixth = start + Duration::from_secs(5 * 60);
        assert_eq!(
            limits.refused(&caller, sixth),
            Some(Duration::from_secs(10 * 60)),
            "refused until the first wrong try is 15 minutes old"
        );
        assert_eq!(
            limits.refused(&caller, start + CALLER_WINDOW),
            None,
            "free again once the oldest try leaves the window"
        );
        let other = Caller {
            fingerprint: Some("e".repeat(64)),
            ..Caller::default()
        };
        assert_eq!(
            limits.refused(&other, sixth),
            None,
            "another phone is counted apart"
        );
    }

    #[test]
    fn an_address_gets_twenty_wrong_tries_an_hour_and_an_account_five() {
        let mut limits = Limits::default();
        let start = Instant::now();
        for i in 0..20u64 {
            // A new fingerprint each time: only the address is the same.
            let caller = Caller {
                fingerprint: Some(format!("{i:064}")),
                address: Some("203.0.113.9".to_owned()),
                ..Caller::default()
            };
            assert_eq!(limits.refused(&caller, start), None, "try {}", i + 1);
            limits.wrong_try(&caller, start);
        }
        let next = Caller {
            address: Some("203.0.113.9".to_owned()),
            ..Caller::default()
        };
        assert_eq!(limits.refused(&next, start), Some(ADDRESS_WINDOW));

        let account = Caller {
            account: Some(Uuid::new_v4()),
            ..Caller::default()
        };
        for _ in 0..5 {
            limits.wrong_try(&account, start);
        }
        assert!(
            limits.refused(&account, start).is_some(),
            "a signed-in account gets five"
        );
    }

    #[test]
    fn three_hundred_wrong_tries_an_hour_stop_every_caller_for_the_rest_of_the_hour() {
        let mut limits = Limits::default();
        let start = Instant::now();
        let mut alarms = 0;
        for i in 0..SERVER_TRIES {
            let caller = Caller {
                fingerprint: Some(format!("{i:064}")),
                ..Caller::default()
            };
            if limits.wrong_try(&caller, start + Duration::from_secs(u64::from(i))) {
                alarms += 1;
            }
        }
        assert_eq!(alarms, 1, "the limit is logged once, when it is reached");
        let anyone = Caller::default();
        let later = start + Duration::from_secs(20 * 60);
        assert_eq!(
            limits.refused(&anyone, later),
            Some(Duration::from_secs(40 * 60)),
            "even a caller with no wrong tries waits out the hour"
        );
        assert_eq!(
            limits.refused(&anyone, start + SERVER_WINDOW),
            None,
            "a new hour starts clean"
        );
    }

    #[test]
    fn the_address_is_the_last_forwarded_entry_or_the_peer() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "10.0.0.1, 198.51.100.7".parse().unwrap());
        let peer = Peer(Some("127.0.0.1:9".parse().unwrap()));
        assert_eq!(
            address(&headers, &peer).as_deref(),
            Some("198.51.100.7"),
            "Caddy adds the last entry"
        );
        assert_eq!(
            address(&HeaderMap::new(), &peer).as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(address(&HeaderMap::new(), &Peer(None)), None);
    }
}
