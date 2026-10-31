//! Carrom's account linking (carrom-guys ADR 0008, docs/api.md "Accounts"):
//! link codes, Sign in with Apple, the Google identity from Play Games, and
//! what deletion asks of them. In process, on a fresh database per test, with
//! local stand-ins for Google and Apple.
//!
//!     docker compose -f infra/docker-compose.yml up -d postgres

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::response::IntoResponse;
use base64::Engine as _;
use http_body_util::BodyExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Value, json};
use server::auth::verifier::{Jwks, nonce_hash};
use server::carrom::apple::Apple;
use server::carrom::{CarromState, db};
use sqlx::{Connection, Executor, PgConnection, PgPool};
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_URL: &str = "postgres://chessmate:chessmate@localhost:5432/chessmate";
const ADMIN_TOKEN: &str = "account-test-admin-token";
const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

/// The bundle id Apple mints carrom's tokens for.
const BUNDLE: &str = "in.vickyapp.carromguys";
const TEAM: &str = "TEAM123456";
const KEY_ID: &str = "KEY1234567";

struct Api {
    app: axum::Router,
    pool: PgPool,
    name: String,
    state: CarromState,
}

/// A signed-in phone.
struct Phone {
    access: String,
    refresh: String,
    id: String,
    public_id: String,
}

impl Phone {
    fn from(body: &Value) -> Self {
        Self {
            access: body["access_token"].as_str().expect("a session").to_owned(),
            refresh: body["refresh_token"]
                .as_str()
                .expect("a session")
                .to_owned(),
            id: body["user"]["id"].as_str().expect("a user").to_owned(),
            public_id: body["user"]["public_id"]
                .as_str()
                .expect("a user")
                .to_owned(),
        }
    }
}

impl Api {
    async fn start() -> Self {
        Self::with(|_| {}).await
    }

    async fn with(configure: impl FnOnce(&mut CarromState)) -> Self {
        let name = format!("carrom_account_{}", Uuid::new_v4().simple());
        let url = ADMIN_URL.rsplit_once('/').unwrap().0.to_owned() + "/" + &name;
        db::ensure_database(&url).await.expect("create database");
        let pool = PgPool::connect(&url).await.expect("connect");
        db::migrate(&pool).await.expect("migrate");
        let mut state = CarromState::new(pool.clone(), b"carrom-account-test", Duration::ZERO);
        state.admin_token = Some(ADMIN_TOKEN.to_owned());
        configure(&mut state);
        let app =
            axum::Router::new().nest("/carrom/v1", server::carrom::api::router(state.clone()));
        Self {
            app,
            pool,
            name,
            state,
        }
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(format!("/carrom/v1{path}"));
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let body = match body {
            Some(json) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (u16, Value) {
        self.send(method, path, token, &[], body).await
    }

    async fn admin(&self, path: &str) -> Value {
        let (status, body) = self
            .send("GET", path, None, &[("x-admin-token", ADMIN_TOKEN)], None)
            .await;
        assert_eq!(status, 200, "{body}");
        body
    }

    async fn exchange(&self, body: Value) -> (u16, Value) {
        self.call("POST", "/auth/exchange", None, Some(body)).await
    }

    /// A new guest, signed in with a fresh device id.
    async fn guest(&self) -> (Phone, String) {
        let device = device_id();
        let (status, body) = self
            .exchange(json!({"provider": "device", "token": device, "age_bracket": "adult"}))
            .await;
        assert_eq!(status, 200, "{body}");
        (Phone::from(&body), device)
    }

    async fn me(&self, phone: &Phone) -> Value {
        let (status, me) = self.call("GET", "/me", Some(&phone.access), None).await;
        assert_eq!(status, 200, "{me}");
        me
    }

    async fn make_code(&self, phone: &Phone) -> String {
        let (status, body) = self
            .call("POST", "/auth/link-code", Some(&phone.access), None)
            .await;
        assert_eq!(status, 201, "{body}");
        body["code"].as_str().unwrap().to_owned()
    }

    async fn code_status(&self, phone: &Phone) -> Value {
        let (status, body) = self
            .call("GET", "/auth/link-code", Some(&phone.access), None)
            .await;
        assert_eq!(status, 200, "{body}");
        body
    }

    async fn check(&self, code: &str, token: Option<&str>) -> (u16, Value) {
        self.call(
            "POST",
            "/auth/link-code/check",
            token,
            Some(json!({"code": code})),
        )
        .await
    }

    async fn redeem(&self, token: Option<&str>, body: Value) -> (u16, Value) {
        self.call("POST", "/auth/link-code/redeem", token, Some(body))
            .await
    }

    /// The kinds of an account's `account_events`, newest first, as the admin
    /// page shows them.
    async fn events(&self, user: &str) -> Vec<Value> {
        let body = self.admin(&format!("/admin/users/{user}")).await;
        body["account_events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    async fn stop(self) {
        self.pool.close().await;
        let drop: &'static str = Box::leak(
            format!(r#"drop database if exists "{}" with (force)"#, self.name).into_boxed_str(),
        );
        if let Ok(mut admin) = PgConnection::connect(ADMIN_URL).await {
            let _ = admin.execute(drop).await;
        }
    }
}

fn device_id() -> String {
    format!("carrom-account-{}", Uuid::new_v4().simple())
}

fn kinds(events: &[Value]) -> Vec<&str> {
    events.iter().filter_map(|e| e["kind"].as_str()).collect()
}

/// A code of the alphabet that is not `code`, sharing its first three
/// characters when `same_prefix`.
fn wrong_codes(code: &str, same_prefix: bool, count: usize) -> Vec<String> {
    let mut out = Vec::new();
    for &c in ALPHABET {
        let filler = String::from(c as char).repeat(3);
        let candidate = if same_prefix {
            format!("{}{filler}", &code[..3])
        } else {
            format!("{filler}{filler}")
        };
        let clashes = if same_prefix {
            candidate == code
        } else {
            candidate[..3] == code[..3]
        };
        if !clashes {
            out.push(candidate);
        }
        if out.len() == count {
            break;
        }
    }
    out
}

// ---- stand-ins for Google and Apple -----------------------------------------------

fn b64(value: &Value) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string())
}

/// Google's token endpoint and Games' players/me. A code is
/// `good:<player>:<nonce>`, redeemed once, for player `player-<player>`. A
/// fourth part `oid` adds an `id_token` for Google account `google-<player>`,
/// and `oid-<n>` one for `google-<n>`, as when the player granted `OPEN_ID`.
/// Anything else is `400 invalid_grant`.
async fn mock_google() -> String {
    use axum::extract::Form;
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    use std::collections::HashSet;

    let spent = Arc::new(Mutex::new(HashSet::<String>::new()));
    let app = axum::Router::new()
        .route(
            "/token",
            post(move |Form(form): Form<HashMap<String, String>>| {
                let spent = spent.clone();
                async move {
                    let code = form.get("code").cloned().unwrap_or_default();
                    let parts: Vec<&str> = code.split(':').collect();
                    let fresh = spent.lock().unwrap().insert(code.clone());
                    if form.get("client_id").map(String::as_str) != Some("test-client")
                        || parts.first() != Some(&"good")
                        || parts.len() < 3
                        || !fresh
                    {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error": "invalid_grant"})),
                        )
                            .into_response();
                    }
                    let player = parts[1];
                    let mut answer = json!({"access_token": format!("at:{player}"), "expires_in": 3599, "token_type": "Bearer"});
                    if let Some(oid) = parts.get(3).filter(|p| p.starts_with("oid")) {
                        let google = oid.strip_prefix("oid-").unwrap_or(player);
                        let claims = json!({
                            "iss": "https://accounts.google.com",
                            "aud": "test-client",
                            "sub": format!("google-{google}"),
                            "exp": chrono::Utc::now().timestamp() + 3600,
                        });
                        answer["id_token"] = json!(format!(
                            "{}.{}.unsigned",
                            b64(&json!({"alg": "RS256"})),
                            b64(&claims)
                        ));
                    }
                    Json(answer).into_response()
                }
            }),
        )
        .route(
            "/players/me",
            get(|headers: HeaderMap| async move {
                let player = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("Bearer at:"))
                    .map(str::to_owned);
                match player {
                    Some(player) => Json(json!({"playerId": format!("player-{player}"), "displayName": format!("Player {player}")}))
                        .into_response(),
                    None => StatusCode::UNAUTHORIZED.into_response(),
                }
            }),
        );
    serve(app).await
}

async fn serve(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn play_games(base: &str) -> Arc<server::carrom::play_games::PlayGames> {
    Arc::new(
        server::carrom::play_games::PlayGames::new("test-client".into(), "test-secret".into())
            .with_endpoints(format!("{base}/token"), format!("{base}/players/me")),
    )
}

/// What the Apple stand-in was sent.
#[derive(Default)]
struct AppleCalls {
    key_fetches: AtomicUsize,
    trades: Mutex<Vec<HashMap<String, String>>>,
    revokes: Mutex<Vec<HashMap<String, String>>>,
    /// Whether a client secret failed the stand-in's checks.
    bad_secret: AtomicBool,
    revoke_fails: AtomicBool,
}

/// Checks a client secret as Apple would: ES256 under the team's key, from
/// the team, about the client, for Apple.
fn client_secret_ok(secret: &str, client_id: &str) -> bool {
    let key =
        jsonwebtoken::DecodingKey::from_ec_pem(include_bytes!("fixtures/test_apple_key.pub.pem"))
            .unwrap();
    let mut validation = jsonwebtoken::Validation::new(Algorithm::ES256);
    validation.set_audience(&["https://appleid.apple.com"]);
    validation.set_issuer(&[TEAM]);
    let Ok(data) = server::auth::jwt_crypto::decode::<Value>(secret, &key, &validation) else {
        return false;
    };
    let kid_ok = jsonwebtoken::decode_header(secret)
        .ok()
        .and_then(|h| h.kid)
        .as_deref()
        == Some(KEY_ID);
    kid_ok && data.claims["sub"] == client_id
}

/// Apple's keys, token and revoke endpoints. A code `refuse` is answered
/// `invalid_grant`; any other is traded for refresh token `rt-<code>`.
async fn mock_apple() -> (String, Arc<AppleCalls>) {
    use axum::extract::Form;
    use axum::routing::{get, post};

    let calls = Arc::new(AppleCalls::default());
    let (keys, trades, revokes) = (calls.clone(), calls.clone(), calls.clone());
    let app = axum::Router::new()
        .route(
            "/auth/keys",
            get(move || {
                let calls = keys.clone();
                async move {
                    calls.key_fetches.fetch_add(1, Ordering::SeqCst);
                    Json(
                        serde_json::from_str::<Value>(include_str!("fixtures/test_jwks.json"))
                            .unwrap(),
                    )
                }
            }),
        )
        .route(
            "/auth/token",
            post(move |Form(form): Form<HashMap<String, String>>| {
                let calls = trades.clone();
                async move {
                    let field = |k: &str| form.get(k).cloned().unwrap_or_default();
                    if !client_secret_ok(&field("client_secret"), &field("client_id")) {
                        calls.bad_secret.store(true, Ordering::SeqCst);
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error": "invalid_client"})),
                        )
                            .into_response();
                    }
                    calls.trades.lock().unwrap().push(form.clone());
                    if field("code") == "refuse" || field("grant_type") != "authorization_code" {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error": "invalid_grant"})),
                        )
                            .into_response();
                    }
                    Json(
                        json!({"access_token": "a", "token_type": "Bearer", "expires_in": 3600,
                                "refresh_token": format!("rt-{}", field("code")), "id_token": "x"}),
                    )
                    .into_response()
                }
            }),
        )
        .route(
            "/auth/revoke",
            post(move |Form(form): Form<HashMap<String, String>>| {
                let calls = revokes.clone();
                async move {
                    let field = |k: &str| form.get(k).cloned().unwrap_or_default();
                    if !client_secret_ok(&field("client_secret"), &field("client_id")) {
                        calls.bad_secret.store(true, Ordering::SeqCst);
                        return StatusCode::BAD_REQUEST.into_response();
                    }
                    if calls.revoke_fails.load(Ordering::SeqCst) {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    calls.revokes.lock().unwrap().push(form.clone());
                    StatusCode::OK.into_response()
                }
            }),
        );
    (serve(app).await, calls)
}

fn fixture_jwks() -> Jwks {
    serde_json::from_str(include_str!("fixtures/test_jwks.json")).unwrap()
}

/// Apple sign-in for carrom's bundle id, holding the fixture keys, pointed at
/// `base` when given, and able to revoke when `with_key`.
fn apple(base: Option<&str>, keys: Jwks, with_key: bool) -> Arc<Apple> {
    let mut apple = Apple::new(vec![BUNDLE.to_owned()], keys);
    if let Some(base) = base {
        apple = apple.with_endpoints(
            format!("{base}/auth/keys"),
            format!("{base}/auth/token"),
            format!("{base}/auth/revoke"),
        );
    }
    if with_key {
        apple = apple
            .with_key(
                TEAM.to_owned(),
                KEY_ID.to_owned(),
                include_str!("fixtures/test_apple_key.p8"),
            )
            .unwrap();
    }
    Arc::new(apple)
}

fn raw_nonce() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// An identity token as Apple signs one: for `subject`, carrying the hash of
/// `nonce` (none when None), minted for `audience`.
fn apple_token(subject: &str, nonce: Option<&str>, audience: &str) -> String {
    let now = chrono::Utc::now().timestamp();
    let mut claims = json!({
        "iss": "https://appleid.apple.com",
        "aud": audience,
        "sub": subject,
        "iat": now,
        "exp": now + 600,
        "nonce_supported": true,
    });
    if let Some(nonce) = nonce {
        claims["nonce"] = json!(nonce_hash(nonce));
    }
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-key-1".to_owned());
    let key = EncodingKey::from_rsa_pem(include_bytes!("fixtures/test_signing_key.pem")).unwrap();
    server::auth::jwt_crypto::encode(&header, &claims, &key).unwrap()
}

/// A fresh sign-in with Apple for `subject`: token and raw nonce.
fn apple_sign_in(subject: &str) -> (String, String) {
    let nonce = raw_nonce();
    (apple_token(subject, Some(&nonce), BUNDLE), nonce)
}

// ---- link codes ------------------------------------------------------------------

#[tokio::test]
async fn a_link_code_signs_another_phone_in_to_the_same_account_once() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let (status, made) = api
        .call("POST", "/auth/link-code", Some(&ada.access), None)
        .await;
    assert_eq!(status, 201, "{made}");
    let code = made["code"].as_str().unwrap().to_owned();
    assert!(
        code.len() == 6 && code.bytes().all(|b| ALPHABET.contains(&b)),
        "6 characters with no 0, O, 1, I or L: {code}"
    );
    assert_eq!(
        made["expires_in"], 600,
        "the app counts down from this: {made}"
    );
    assert!(made["expires_at"].is_string(), "{made}");
    assert_eq!(api.code_status(&ada).await["status"], "live");

    let typed = format!("{} {}", &code[..3], &code[3..]).to_lowercase();
    let (status, check) = api.check(&typed, None).await;
    assert_eq!(
        status, 200,
        "a code is read without its space and case: {check}"
    );
    assert_eq!(
        check["account"],
        json!({"public_id": ada.public_id, "name": check["account"]["name"], "avatar": null, "level": 1,
               "coins": 0, "has_progress": false, "identities": ["device"]}),
        "the code's account, in api.md's shape: {check}"
    );
    assert_eq!(
        check["current"],
        Value::Null,
        "no Bearer, no current account"
    );
    assert_eq!(check["same_account"], false);
    assert_eq!(check["leave_behind_required"], false);
    assert_eq!(
        api.code_status(&ada).await["status"],
        "live",
        "check spends nothing"
    );

    let device = device_id();
    let (status, body) = api
        .send(
            "POST",
            "/auth/link-code/redeem",
            None,
            &[("x-client-platform", "ios")],
            Some(json!({"code": code, "device": device, "device_fingerprint": "ab".repeat(32)})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["user"]["id"], ada.id,
        "signed in to the code's account: {body}"
    );
    assert_eq!(body["attached"], json!(["device"]), "{body}");
    assert_eq!(body["not_attached"], json!([]), "{body}");
    assert_eq!(body["expires_in"], 900, "{body}");
    let phone = Phone::from(&body);

    let (status, again) = api
        .exchange(json!({"provider": "device", "token": device}))
        .await;
    assert_eq!(
        (status, again["user"]["id"].as_str()),
        (200, Some(ada.id.as_str())),
        "the fresh device id the redeem attached signs this phone back in, with no age asked: {again}"
    );
    let (status, refreshed) = api
        .call(
            "POST",
            "/auth/refresh",
            None,
            Some(json!({"refresh_token": phone.refresh})),
        )
        .await;
    assert_eq!(
        status, 200,
        "the redeem's session is a real one: {refreshed}"
    );

    let used = api.code_status(&ada).await;
    assert_eq!(
        (used["status"].as_str(), used["platform"].as_str()),
        (Some("used"), Some("ios")),
        "the phone showing the code learns it was used, and on what: {used}"
    );
    assert!(used["used_at"].is_string(), "{used}");

    let (status, body) = api
        .redeem(None, json!({"code": code, "device": device_id()}))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (404, Some("bad_link_code")),
        "a code works once: {body}"
    );
    assert_eq!(
        api.me(&ada).await["identities"],
        json!(["device"]),
        "two device ids, one provider"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_code_is_kept_only_as_keyed_hashes_and_every_step_is_on_the_record() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let (bob, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    let stored: Vec<(Vec<u8>, Vec<u8>)> =
        sqlx::query_as("select prefix_hash, code_hash from link_codes")
            .fetch_all(&api.pool)
            .await
            .unwrap();
    assert_eq!(stored.len(), 1);
    for hash in [&stored[0].0, &stored[0].1] {
        assert_eq!(hash.len(), 32, "an HMAC-SHA-256");
        assert!(
            !hash.windows(3).any(|w| w == &code.as_bytes()[..3]),
            "the code is never stored"
        );
    }

    let (status, body) = api
        .send(
            "POST",
            "/auth/link-code/redeem",
            Some(&bob.access),
            &[("x-client-platform", "android")],
            Some(json!({"code": code, "device": device_id()})),
        )
        .await;
    assert_eq!(
        status, 200,
        "bob has no progress, so need not name it: {body}"
    );

    let joined = api.events(&ada.id).await;
    assert_eq!(
        kinds(&joined),
        ["link_code_redeemed", "link_code_created"],
        "newest first: {joined:?}"
    );
    assert_eq!(joined[0]["other_public_id"], bob.public_id, "{joined:?}");
    assert_eq!(joined[0]["platform"], "android", "{joined:?}");
    let left = api.events(&bob.id).await;
    assert_eq!(kinds(&left), ["left_behind"], "{left:?}");
    assert_eq!(left[0]["other_public_id"], ada.public_id, "{left:?}");
    api.stop().await;
}

#[tokio::test]
async fn a_new_code_cancels_the_last_and_an_account_makes_five_an_hour() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let first = api.make_code(&ada).await;
    let second = api.make_code(&ada).await;
    let (status, _) = api.check(&first, None).await;
    assert_eq!(
        status, 404,
        "an account has one live code: the new one cancels the last"
    );
    let (status, body) = api.check(&second, None).await;
    assert_eq!(status, 200, "{body}");
    assert!(kinds(&api.events(&ada.id).await).contains(&"link_code_cancelled"));

    for _ in 0..3 {
        api.make_code(&ada).await;
    }
    let (status, body) = api
        .call("POST", "/auth/link-code", Some(&ada.access), None)
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (429, Some("too_many_link_codes")),
        "five codes an hour: {body}"
    );
    let wait = body["retry_after"].as_i64().unwrap_or_default();
    assert!((1..=3600).contains(&wait), "retry_after in seconds: {body}");

    let live = api.code_status(&ada).await;
    assert_eq!(live["status"], "live");
    let last = sqlx::query_scalar::<_, i64>("select count(*) from link_codes where ended is null")
        .fetch_one(&api.pool)
        .await
        .unwrap();
    assert_eq!(last, 1, "one open code");
    let (status, _) = api
        .call("DELETE", "/auth/link-code", Some(&ada.access), None)
        .await;
    assert_eq!(status, 204);
    assert_eq!(api.code_status(&ada).await["status"], "cancelled");
    let (status, _) = api
        .call("DELETE", "/auth/link-code", Some(&ada.access), None)
        .await;
    assert_eq!(status, 204, "cancelling with no live code is fine");
    api.stop().await;
}

#[tokio::test]
async fn a_code_lasts_ten_minutes() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    sqlx::query("update link_codes set expires_at = now() - interval '1 second'")
        .execute(&api.pool)
        .await
        .unwrap();
    let (status, body) = api.check(&code, None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (404, Some("bad_link_code")),
        "an expired code reads as a wrong one: {body}"
    );
    assert_eq!(api.code_status(&ada).await["status"], "expired");
    let fresh = api.make_code(&ada).await;
    assert_eq!(api.check(&fresh, None).await.0, 200, "a new one works");
    api.stop().await;
}

#[tokio::test]
async fn five_wrong_tries_against_a_code_lock_it() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    for wrong in wrong_codes(&code, true, 5) {
        let (status, body) = api.check(&wrong, None).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (404, Some("bad_link_code")),
            "{body}"
        );
    }
    assert_eq!(
        api.code_status(&ada).await["status"],
        "locked",
        "the fifth wrong try naming its first three characters locks the code"
    );
    let (status, _) = api.check(&code, None).await;
    assert_eq!(status, 404, "a locked code is spent, even typed right");
    assert!(kinds(&api.events(&ada.id).await).contains(&"link_code_locked"));
    api.stop().await;
}

#[tokio::test]
async fn a_right_guess_waiting_on_a_code_that_its_fifth_wrong_try_locks_does_not_get_in() {
    // Guesses at one code are judged one after another, holding its row. Here
    // another transaction plays the fifth wrong guess: it has locked the code
    // and not yet committed when the right guess arrives. Read without the
    // row lock, the right guess would see the code live and sign in.
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    let mut fifth = api.pool.begin().await.expect("a transaction");
    let locked = sqlx::query(
        "update link_codes set wrong_tries = 5, ended = 'locked', ended_at = now() \
         where user_id = $1 and ended is null",
    )
    .bind(Uuid::parse_str(&ada.id).unwrap())
    .execute(&mut *fifth)
    .await
    .expect("lock the code");
    assert_eq!(locked.rows_affected(), 1);
    let ((status, body), ()) = tokio::join!(api.check(&code, None), async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        fifth.commit().await.expect("commit the lock");
    });
    assert_eq!(
        (status, body["error"].as_str()),
        (404, Some("bad_link_code")),
        "the right guess waits for the wrong one being judged, then finds the code locked: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn wrong_guesses_sent_at_once_are_held_to_the_callers_five() {
    // The limits count a guess when it is let through, not once the database
    // has judged it, so a burst cannot all pass before the first is counted.
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    let wrong = wrong_codes(&code, false, 20);
    let fingerprint = "a".repeat(64);
    let mut guesses = tokio::task::JoinSet::new();
    for w in &wrong {
        let app = api.app.clone();
        let body = json!({"code": w, "device_fingerprint": fingerprint}).to_string();
        guesses.spawn(async move {
            let request = Request::builder()
                .method("POST")
                .uri("/carrom/v1/auth/link-code/check")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap();
            app.oneshot(request).await.unwrap().status().as_u16()
        });
    }
    let mut statuses = Vec::new();
    while let Some(status) = guesses.join_next().await {
        statuses.push(status.expect("a guess"));
    }
    let judged = statuses.iter().filter(|s| **s == 404).count();
    let refused = statuses.iter().filter(|s| **s == 429).count();
    assert_eq!(
        (judged, refused),
        (5, 15),
        "twenty guesses from one phone at once: five judged, the rest refused ({statuses:?})"
    );
    let (status, _) = api
        .send(
            "POST",
            "/auth/link-code/check",
            None,
            &[],
            Some(json!({"code": code, "device_fingerprint": "b".repeat(64)})),
        )
        .await;
    assert_eq!(
        status, 200,
        "a right guess from another phone still gets in"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_caller_gets_five_wrong_tries_in_fifteen_minutes_and_an_address_twenty_an_hour() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    let wrong = wrong_codes(&code, false, 30);
    let guess = |code: &str, fingerprint: &str, address: Option<&str>, token: Option<&str>| {
        let body = json!({"code": code, "device_fingerprint": fingerprint});
        let headers: Vec<(&str, String)> = address
            .map(|a| vec![("x-forwarded-for", format!("10.9.9.9, {a}"))])
            .unwrap_or_default();
        let token = token.map(str::to_owned);
        let api = &api;
        async move {
            let headers: Vec<(&str, &str)> =
                headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            api.send(
                "POST",
                "/auth/link-code/check",
                token.as_deref(),
                &headers,
                Some(body),
            )
            .await
        }
    };

    let phone = "a".repeat(64);
    for (i, w) in wrong.iter().take(4).enumerate() {
        assert_eq!(
            guess(w, &phone, None, None).await.0,
            404,
            "wrong try {}",
            i + 1
        );
    }
    let (status, body) = guess("12", &phone, None, None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("bad_link_code_format")),
        "not a code at all, and not counted: {body}"
    );
    assert_eq!(
        guess(&wrong[4], &phone, None, None).await.0,
        404,
        "the fifth wrong try"
    );
    let (status, body) = guess(&code, &phone, None, None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (429, Some("too_many_attempts")),
        "after five wrong tries even the right code waits: {body}"
    );
    let wait = body["retry_after"].as_u64().unwrap_or_default();
    assert!((1..=900).contains(&wait), "{body}");
    assert_eq!(
        guess(&code, &"b".repeat(64), None, None).await.0,
        200,
        "another phone is counted apart"
    );

    let (bob, _) = api.guest().await;
    for (i, w) in wrong.iter().skip(5).take(5).enumerate() {
        let fingerprint = format!("{i:064}");
        assert_eq!(guess(w, &fingerprint, None, Some(&bob.access)).await.0, 404);
    }
    let (status, _) = guess(&wrong[10], &"c".repeat(64), None, Some(&bob.access)).await;
    assert_eq!(
        status, 429,
        "a signed-in account gets five, whatever fingerprints it sends"
    );

    for i in 0..20 {
        let fingerprint = format!("{:064}", 100 + i);
        let status = guess(
            &wrong[i % wrong.len()],
            &fingerprint,
            Some("198.51.100.7"),
            None,
        )
        .await
        .0;
        assert_eq!(status, 404, "address try {}", i + 1);
    }
    let (status, _) = guess(&code, &"d".repeat(64), Some("198.51.100.7"), None).await;
    assert_eq!(status, 429, "twenty wrong tries an hour from one address");
    let (status, _) = guess(&code, &"d".repeat(64), Some("198.51.100.8"), None).await;
    assert_eq!(status, 200, "another address is counted apart");
    api.stop().await;
}

#[tokio::test]
async fn a_phone_whose_account_has_progress_must_name_it_before_leaving_it() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let (bob, _) = api.guest().await;
    let (status, _) = api
        .call("POST", "/daily/claim", Some(&bob.access), None)
        .await;
    assert_eq!(status, 200);
    let code = api.make_code(&ada).await;

    let (status, check) = api.check(&code, Some(&bob.access)).await;
    assert_eq!(status, 200, "{check}");
    assert_eq!(check["current"]["public_id"], bob.public_id, "{check}");
    assert_eq!(
        check["current"]["coins"], 100,
        "what would be left behind: {check}"
    );
    assert_eq!(check["current"]["has_progress"], true, "{check}");
    assert_eq!(check["leave_behind_required"], true, "{check}");
    assert_eq!(check["same_account"], false, "{check}");

    let (status, body) = api
        .redeem(
            Some(&bob.access),
            json!({"code": code, "device": device_id()}),
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("leave_behind_required")),
        "{body}"
    );
    assert_eq!(
        body["current"]["public_id"], bob.public_id,
        "it says what: {body}"
    );
    assert_eq!(
        api.code_status(&ada).await["status"],
        "live",
        "the code stays live"
    );

    let (status, body) = api
        .redeem(
            Some(&bob.access),
            json!({"code": code, "device": device_id(), "leave_behind": "AAAAAA"}),
        )
        .await;
    assert_eq!(
        status, 409,
        "naming another account is not naming this one: {body}"
    );

    let (status, body) = api
        .redeem(
            Some(&bob.access),
            json!({"code": code, "device": device_id(), "leave_behind": bob.public_id.to_lowercase()}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["user"]["id"], ada.id);
    let joined = Phone::from(&body);
    assert_eq!(
        api.me(&joined).await["wallet"]["coins"],
        0,
        "nothing is merged: the code's account keeps what it had"
    );
    assert_eq!(
        api.me(&bob).await["wallet"]["coins"],
        100,
        "and the account left behind keeps what it had"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_phone_already_on_the_codes_account_is_told_so() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    let (status, check) = api.check(&code, Some(&ada.access)).await;
    assert_eq!(status, 200);
    assert_eq!(check["same_account"], true, "{check}");
    assert_eq!(check["leave_behind_required"], false, "{check}");
    let (status, body) = api.redeem(Some(&ada.access), json!({"code": code})).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("same_account")),
        "{body}"
    );
    assert_eq!(api.code_status(&ada).await["status"], "live");
    api.stop().await;
}

#[tokio::test]
async fn a_redeem_moves_an_identity_only_off_an_account_with_no_progress() {
    let google = mock_google().await;
    let api = Api::with(|s| s.play_games = Some(play_games(&google))).await;
    let (ada, _) = api.guest().await;

    // Bob's phone made an empty account and linked Play Games to it.
    let (bob, _) = api.guest().await;
    let (status, body) = api
        .call(
            "POST",
            "/auth/link",
            Some(&bob.access),
            Some(json!({"provider": "play_games", "token": "good:21:a"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let code = api.make_code(&ada).await;
    let (status, body) = api
        .redeem(
            Some(&bob.access),
            json!({"code": code, "identity": {"provider": "play_games", "token": "good:21:b"}}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["attached"], json!(["play_games"]), "{body}");
    let (status, body) = api
        .exchange(json!({"provider": "play_games", "token": "good:21:c"}))
        .await;
    assert_eq!(
        (status, body["user"]["id"].as_str()),
        (200, Some(ada.id.as_str())),
        "Play Games now restores the account the code joined, not the empty one: {body}"
    );
    assert_eq!(api.me(&bob).await["identities"], json!(["device"]));
    assert!(kinds(&api.events(&ada.id).await).contains(&"identity_moved_in"));
    let left = api.events(&bob.id).await;
    assert!(kinds(&left).contains(&"identity_moved_out"), "{left:?}");

    // Carl's account has progress: his Play Games stays with it.
    let (carl, _) = api.guest().await;
    api.call("POST", "/daily/claim", Some(&carl.access), None)
        .await;
    let (status, _) = api
        .call(
            "POST",
            "/auth/link",
            Some(&carl.access),
            Some(json!({"provider": "play_games", "token": "good:22:a"})),
        )
        .await;
    assert_eq!(status, 200);
    let code = api.make_code(&ada).await;
    let (status, body) = api
        .redeem(
            Some(&carl.access),
            json!({"code": code, "leave_behind": carl.public_id,
                   "identity": {"provider": "play_games", "token": "good:22:b"}}),
        )
        .await;
    assert_eq!(
        status, 200,
        "a refused identity never fails the redeem: {body}"
    );
    assert_eq!(
        body["not_attached"],
        json!([{"provider": "play_games", "reason": "identity_taken"}]),
        "{body}"
    );
    assert_eq!(body["attached"], json!([]), "{body}");
    let (_, body) = api
        .exchange(json!({"provider": "play_games", "token": "good:22:c"}))
        .await;
    assert_eq!(
        body["user"]["id"], carl.id,
        "never taken from an account with progress"
    );

    // A Play Games player nobody holds is simply attached.
    let code = api.make_code(&ada).await;
    let (status, body) = api
        .redeem(
            None,
            json!({"code": code, "device": device_id(),
                   "identity": {"provider": "play_games", "token": "good:23:a"}}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["attached"], json!(["device", "play_games"]), "{body}");
    api.stop().await;
}

#[tokio::test]
async fn what_a_redeem_cannot_attach_is_said_and_never_fails_it() {
    let google = mock_google().await;
    let api = Api::with(|s| s.play_games = Some(play_games(&google))).await;
    let (ada, _) = api.guest().await;
    let (_, eves_device) = api.guest().await;

    let code = api.make_code(&ada).await;
    let (status, body) = api
        .redeem(
            None,
            json!({"code": code, "device": eves_device,
                   "identity": {"provider": "apple", "token": "t", "nonce": "n"}}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["not_attached"],
        json!([{"provider": "apple", "reason": "provider_not_configured"},
               {"provider": "device", "reason": "identity_taken"}]),
        "another account's device id stays there, and Apple is not set up here: {body}"
    );
    assert_eq!(body["user"]["id"], ada.id);

    let code = api.make_code(&ada).await;
    let (status, body) = api
        .redeem(
            None,
            json!({"code": code, "device": "not a device id",
                   "identity": {"provider": "play_games", "token": "made-up"}}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["not_attached"],
        json!([{"provider": "device", "reason": "bad_device"},
               {"provider": "play_games", "reason": "bad_identity_token"}]),
        "{body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn link_codes_answer_feature_disabled_while_switched_off() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    sqlx::query(
        "insert into app_config (id, version, document) values (1, 2, $1)
         on conflict (id) do update set document = excluded.document",
    )
    .bind(json!({"config_version": 2, "flags": {"link_codes": false}}))
    .execute(&api.pool)
    .await
    .unwrap();
    for (method, path, body) in [
        ("POST", "/auth/link-code", None),
        ("GET", "/auth/link-code", None),
        ("DELETE", "/auth/link-code", None),
        ("POST", "/auth/link-code/check", Some(json!({"code": code}))),
        (
            "POST",
            "/auth/link-code/redeem",
            Some(json!({"code": code})),
        ),
    ] {
        let (status, answer) = api.call(method, path, Some(&ada.access), body).await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (403, Some("feature_disabled")),
            "{method} {path}: {answer}"
        );
    }
    api.stop().await;
}

#[tokio::test]
async fn link_codes_are_on_in_the_default_config() {
    let api = Api::start().await;
    let (_, config) = api.call("GET", "/app-config", None, None).await;
    assert_eq!(config["flags"]["link_codes"], true, "{config}");
    api.stop().await;
}

// ---- deletion ------------------------------------------------------------------------

#[tokio::test]
async fn a_launch_never_undoes_a_deletion_but_a_sign_in_the_player_starts_does() {
    let api = Api::start().await;
    let (ada, device) = api.guest().await;
    let code = api.make_code(&ada).await;
    let (status, _) = api.call("DELETE", "/me", Some(&ada.access), None).await;
    assert_eq!(status, 204);
    let (status, _) = api.check(&code, None).await;
    assert_eq!(status, 404, "deleting an account cancels its live code");
    let (status, body) = api
        .call("POST", "/auth/link-code", Some(&ada.access), None)
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (401, Some("no_such_user")),
        "an account waiting to be deleted makes no code: {body}"
    );

    for asked in [json!(null), json!(false)] {
        let mut launch = json!({"provider": "device", "token": device});
        if !asked.is_null() {
            launch["restore"] = asked.clone();
        }
        let (status, body) = api.exchange(launch).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (410, Some("account_deleted")),
            "a guest's own launch (restore {asked}) must not undo a deletion: {body}"
        );
        assert_eq!(body["public_id"], ada.public_id, "{body}");
        assert!(
            body["name"].is_string() && body["erase_at"].is_string(),
            "{body}"
        );
        assert!(
            body.get("access_token").is_none(),
            "nothing is issued: {body}"
        );
    }
    let (status, body) = api
        .exchange(json!({"provider": "device", "token": device, "restore": true}))
        .await;
    assert_eq!(status, 200, "Keep my account: {body}");
    assert_eq!(body["user"]["id"], ada.id);
    let back = Phone::from(&body);
    assert_eq!(api.me(&back).await["user"]["id"], ada.id, "restored");
    api.make_code(&back).await;
    api.stop().await;
}

#[tokio::test]
async fn a_play_games_sign_in_restores_unless_the_app_says_not_to() {
    let google = mock_google().await;
    let api = Api::with(|s| s.play_games = Some(play_games(&google))).await;
    let (status, body) = api
        .exchange(json!({"provider": "play_games", "token": "good:31:a", "age_bracket": "adult"}))
        .await;
    assert_eq!(status, 200, "{body}");
    let first = Phone::from(&body);
    api.call("DELETE", "/me", Some(&first.access), None).await;
    let (status, body) = api
        .exchange(json!({"provider": "play_games", "token": "good:31:b", "restore": false}))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (410, Some("account_deleted")),
        "{body}"
    );
    let (status, body) = api
        .exchange(json!({"provider": "play_games", "token": "good:31:c"}))
        .await;
    assert_eq!(
        (status, body["user"]["id"].as_str()),
        (200, Some(first.id.as_str())),
        "an older build sends no restore: a Play Games sign-in brings the account back, as before: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn the_sweep_erases_an_account_with_its_codes_and_its_record() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    api.make_code(&ada).await;
    api.call("DELETE", "/me", Some(&ada.access), None).await;
    assert_eq!(
        api.state.sweep_deletions().await.unwrap(),
        0,
        "nothing is erased inside the grace period"
    );
    sqlx::query("update users set deletion_requested_at = now() - interval '25 hours'")
        .execute(&api.pool)
        .await
        .unwrap();
    assert_eq!(api.state.sweep_deletions().await.unwrap(), 1);
    for (table, sql) in [
        ("link_codes", "select count(*) from link_codes"),
        ("account_events", "select count(*) from account_events"),
        ("identities", "select count(*) from identities"),
    ] {
        let left: i64 = sqlx::query_scalar(sql).fetch_one(&api.pool).await.unwrap();
        assert_eq!(left, 0, "{table} goes with the account");
    }
    api.stop().await;
}

// ---- the account -----------------------------------------------------------------------

#[tokio::test]
async fn me_says_how_an_account_is_reached_and_whether_it_has_progress() {
    let api = Api::start().await;
    let (ada, _) = api.guest().await;
    let me = api.me(&ada).await;
    assert_eq!(me["identities"], json!(["device"]), "{me}");
    assert_eq!(me["has_progress"], false, "{me}");
    assert_eq!(me["user"]["guest"], true, "{me}");

    let (status, _) = api.call("GET", "/progress", Some(&ada.access), None).await;
    assert_eq!(status, 200);
    let (status, _) = api
        .call(
            "PATCH",
            "/me",
            Some(&ada.access),
            Some(json!({"display_name": "Kasimedu Kid", "avatar": "avatar_07"})),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        api.me(&ada).await["has_progress"],
        false,
        "the welcome grant, a name and an avatar are not progress"
    );

    api.call("POST", "/daily/claim", Some(&ada.access), None)
        .await;
    assert_eq!(api.me(&ada).await["has_progress"], true, "a daily claim is");

    let (bob, _) = api.guest().await;
    let (carl, _) = api.guest().await;
    sqlx::query("insert into friendships (user_id, friend_id) values ($1, $2)")
        .bind(Uuid::parse_str(&bob.id).unwrap())
        .bind(Uuid::parse_str(&carl.id).unwrap())
        .execute(&api.pool)
        .await
        .unwrap();
    assert_eq!(api.me(&bob).await["has_progress"], true, "a friend is");
    api.stop().await;
}

#[tokio::test]
async fn app_config_lists_the_providers_this_server_signs_in_with() {
    let plain = Api::start().await;
    let (status, config) = plain.call("GET", "/app-config", None, None).await;
    assert_eq!(status, 200);
    assert_eq!(config["auth_providers"], json!(["device"]), "{config}");
    plain.stop().await;

    let google = mock_google().await;
    let api = Api::with(|s| {
        s.play_games = Some(play_games(&google));
        s.apple = Some(apple(None, fixture_jwks(), false));
    })
    .await;
    let response = api
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/carrom/v1/app-config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let etag = response.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let config: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        config["auth_providers"],
        json!(["apple", "device", "play_games"]),
        "ascending, each once its credentials are set: {config}"
    );
    assert!(
        etag.contains("auth-apple.device.play_games"),
        "the ETag changes with the providers: {etag}"
    );
    api.stop().await;
}

// ---- Sign in with Apple -------------------------------------------------------------

#[tokio::test]
async fn sign_in_with_apple_needs_its_nonce_and_spends_it_only_on_success() {
    let api = Api::with(|s| s.apple = Some(apple(None, fixture_jwks(), false))).await;
    let (token, nonce) = apple_sign_in("apple-sub-1");
    let first = json!({"provider": "apple", "token": token, "nonce": nonce});
    let (status, body) = api.exchange(first.clone()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("age_bracket_required")),
        "{body}"
    );
    let mut aged = first.clone();
    aged["age_bracket"] = json!("adult");
    let (status, body) = api.exchange(aged.clone()).await;
    assert_eq!(
        status, 200,
        "the age gate left the nonce unspent, so the same token signs in: {body}"
    );
    let ada = Phone::from(&body);
    assert_eq!(body["user"]["guest"], false, "{body}");
    assert_eq!(api.me(&ada).await["identities"], json!(["apple"]));

    let (status, body) = api.exchange(aged).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (401, Some("bad_identity")),
        "a spent nonce never signs in again: {body}"
    );

    let (token, nonce) = apple_sign_in("apple-sub-1");
    let (status, body) = api
        .exchange(json!({"provider": "apple", "token": token, "nonce": nonce}))
        .await;
    assert_eq!(
        (status, body["user"]["id"].as_str()),
        (200, Some(ada.id.as_str())),
        "the same Apple ID is the same account, with no age asked: {body}"
    );

    let other = raw_nonce();
    let (token, _) = apple_sign_in("apple-sub-2");
    let no_nonce = apple_token("apple-sub-2", None, BUNDLE);
    let elsewhere = raw_nonce();
    for (why, body) in [
        (
            "a nonce that is not the token's",
            json!({"provider": "apple", "token": token, "nonce": other, "age_bracket": "adult"}),
        ),
        (
            "no nonce sent",
            json!({"provider": "apple", "token": token, "age_bracket": "adult"}),
        ),
        (
            "a token with no nonce",
            json!({"provider": "apple", "token": no_nonce, "nonce": other, "age_bracket": "adult"}),
        ),
        (
            "another app's token",
            json!({"provider": "apple", "token": apple_token("apple-sub-2", Some(&elsewhere), "com.example.other"), "nonce": elsewhere, "age_bracket": "adult"}),
        ),
    ] {
        let (status, answer) = api.exchange(body).await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (401, Some("bad_identity")),
            "{why}: {answer}"
        );
    }
    api.stop().await;
}

#[tokio::test]
async fn an_apple_id_on_another_account_is_refused_and_the_same_token_switches_to_it() {
    let api = Api::with(|s| s.apple = Some(apple(None, fixture_jwks(), false))).await;
    let (token, nonce) = apple_sign_in("apple-sub-x");
    let (status, body) = api
        .exchange(
            json!({"provider": "apple", "token": token, "nonce": nonce, "age_bracket": "adult"}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let owner = Phone::from(&body);

    let (guest, _) = api.guest().await;
    let (token, nonce) = apple_sign_in("apple-sub-x");
    let link = json!({"provider": "apple", "token": token, "nonce": nonce});
    let (status, body) = api
        .call(
            "POST",
            "/auth/link",
            Some(&guest.access),
            Some(link.clone()),
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("identity_taken")),
        "never moved by /auth/link: {body}"
    );
    let (status, body) = api.exchange(link.clone()).await;
    assert_eq!(
        (status, body["user"]["id"].as_str()),
        (200, Some(owner.id.as_str())),
        "the switch sends the same token and nonce: {body}"
    );
    let (status, body) = api
        .call("POST", "/auth/link", Some(&guest.access), Some(link))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (401, Some("bad_identity_token")),
        "and then they are spent: {body}"
    );

    let (token, nonce) = apple_sign_in("apple-sub-y");
    let (status, body) = api
        .call(
            "POST",
            "/auth/link",
            Some(&guest.access),
            Some(json!({"provider": "apple", "token": token, "nonce": nonce})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        api.me(&guest).await["identities"],
        json!(["apple", "device"])
    );
    assert!(kinds(&api.events(&guest.id).await).contains(&"identity_linked"));
    api.stop().await;
}

#[tokio::test]
async fn apple_is_unconfigured_without_an_audience_and_unavailable_without_keys() {
    let api = Api::start().await;
    let (token, nonce) = apple_sign_in("apple-sub-1");
    let body = json!({"provider": "apple", "token": token, "nonce": nonce, "age_bracket": "adult"});
    let (status, answer) = api.exchange(body.clone()).await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (400, Some("unknown_provider")),
        "{answer}"
    );
    let (guest, _) = api.guest().await;
    let (status, answer) = api
        .call(
            "POST",
            "/auth/link",
            Some(&guest.access),
            Some(body.clone()),
        )
        .await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (501, Some("provider_not_configured")),
        "{answer}"
    );
    api.stop().await;

    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let api =
        Api::with(|s| s.apple = Some(apple(Some(&closed), Jwks { keys: vec![] }, false))).await;
    let (status, answer) = api.exchange(body.clone()).await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (503, Some("provider_unavailable")),
        "no keys and none to be had: {answer}"
    );
    let (guest, _) = api.guest().await;
    let (status, answer) = api
        .call("POST", "/auth/link", Some(&guest.access), Some(body))
        .await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (503, Some("provider_unavailable")),
        "{answer}"
    );
    api.stop().await;
}

#[tokio::test]
async fn apples_keys_are_fetched_when_none_are_held_or_a_token_names_a_new_one() {
    let (base, calls) = mock_apple().await;
    let api = Api::with(|s| s.apple = Some(apple(Some(&base), Jwks { keys: vec![] }, false))).await;
    let (token, nonce) = apple_sign_in("apple-sub-1");
    let (status, body) = api
        .exchange(
            json!({"provider": "apple", "token": token, "nonce": nonce, "age_bracket": "adult"}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(calls.key_fetches.load(Ordering::SeqCst), 1);
    api.stop().await;

    let mut old = fixture_jwks();
    old.keys[0].kid = "retired-key".to_owned();
    let (base, calls) = mock_apple().await;
    let api = Api::with(|s| s.apple = Some(apple(Some(&base), old, false))).await;
    let (token, nonce) = apple_sign_in("apple-sub-1");
    let (status, body) = api
        .exchange(
            json!({"provider": "apple", "token": token, "nonce": nonce, "age_bracket": "adult"}),
        )
        .await;
    assert_eq!(status, 200, "a key published since our last fetch: {body}");
    assert_eq!(
        calls.key_fetches.load(Ordering::SeqCst),
        1,
        "fetched once, on the unknown key"
    );
    api.stop().await;
}

#[tokio::test]
async fn apples_tokens_are_kept_and_revoked_when_the_account_is_deleted() {
    let (base, calls) = mock_apple().await;
    let api = Api::with(|s| s.apple = Some(apple(Some(&base), fixture_jwks(), true))).await;
    let (token, nonce) = apple_sign_in("apple-sub-1");
    let (status, body) = api
        .exchange(json!({"provider": "apple", "token": token, "nonce": nonce,
                         "authorization_code": "code-1", "age_bracket": "adult"}))
        .await;
    assert_eq!(status, 200, "{body}");
    let ada = Phone::from(&body);
    assert!(
        !calls.bad_secret.load(Ordering::SeqCst),
        "the client secret is the team's, about the app"
    );
    {
        let trades = calls.trades.lock().unwrap();
        assert_eq!(trades.len(), 1);
        assert_eq!(trades[0]["code"], "code-1");
        assert_eq!(
            trades[0]["client_id"], BUNDLE,
            "the client id is the token's audience"
        );
    }
    let kept: Vec<(String,)> = sqlx::query_as("select refresh_token from apple_tokens")
        .fetch_all(&api.pool)
        .await
        .unwrap();
    assert_eq!(kept, vec![("rt-code-1".to_owned(),)]);

    let (status, _) = api.call("DELETE", "/me", Some(&ada.access), None).await;
    assert_eq!(status, 204);
    {
        let revokes = calls.revokes.lock().unwrap();
        assert_eq!(revokes.len(), 1, "revoked at once");
        assert_eq!(revokes[0]["token"], "rt-code-1");
        assert_eq!(revokes[0]["token_type_hint"], "refresh_token");
        assert_eq!(revokes[0]["client_id"], BUNDLE);
    }
    let left: i64 = sqlx::query_scalar("select count(*) from apple_tokens")
        .fetch_one(&api.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "a revoked token is forgotten");

    // Apple down at deletion: the sweep tries again.
    let (token, nonce) = apple_sign_in("apple-sub-2");
    let (_, body) = api
        .exchange(json!({"provider": "apple", "token": token, "nonce": nonce,
                         "authorization_code": "code-2", "age_bracket": "adult"}))
        .await;
    let bob = Phone::from(&body);
    calls.revoke_fails.store(true, Ordering::SeqCst);
    api.call("DELETE", "/me", Some(&bob.access), None).await;
    let left: i64 = sqlx::query_scalar("select count(*) from apple_tokens")
        .fetch_one(&api.pool)
        .await
        .unwrap();
    assert_eq!(left, 1, "kept while Apple refuses");
    calls.revoke_fails.store(false, Ordering::SeqCst);
    api.state.sweep_deletions().await.unwrap();
    let left: i64 = sqlx::query_scalar("select count(*) from apple_tokens")
        .fetch_one(&api.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "the hourly sweep revoked it");
    assert_eq!(calls.revokes.lock().unwrap().len(), 2);

    // A code Apple will not trade costs the sign-in nothing.
    let (token, nonce) = apple_sign_in("apple-sub-3");
    let (status, body) = api
        .exchange(json!({"provider": "apple", "token": token, "nonce": nonce,
                         "authorization_code": "refuse", "age_bracket": "adult"}))
        .await;
    assert_eq!(status, 200, "{body}");
    api.stop().await;
}

#[tokio::test]
async fn without_the_key_nothing_is_traded() {
    let (base, calls) = mock_apple().await;
    let api = Api::with(|s| s.apple = Some(apple(Some(&base), fixture_jwks(), false))).await;
    let (token, nonce) = apple_sign_in("apple-sub-1");
    let (status, body) = api
        .exchange(json!({"provider": "apple", "token": token, "nonce": nonce,
                         "authorization_code": "code-1", "age_bracket": "adult"}))
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(calls.trades.lock().unwrap().is_empty());
    api.stop().await;
}

#[tokio::test]
async fn a_redeem_attaches_an_apple_id_and_spends_its_nonce() {
    let api = Api::with(|s| s.apple = Some(apple(None, fixture_jwks(), false))).await;
    let (ada, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    let (token, nonce) = apple_sign_in("apple-sub-r");
    let proof = json!({"provider": "apple", "token": token, "nonce": nonce});
    let (status, body) = api
        .redeem(
            None,
            json!({"code": code, "device": device_id(), "identity": proof}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["attached"], json!(["apple", "device"]), "{body}");
    let (status, body) = api
        .exchange(json!({"provider": "apple", "token": token, "nonce": nonce}))
        .await;
    assert_eq!(status, 401, "the redeem spent the nonce: {body}");
    let (token, nonce) = apple_sign_in("apple-sub-r");
    let (_, body) = api
        .exchange(json!({"provider": "apple", "token": token, "nonce": nonce}))
        .await;
    assert_eq!(
        body["user"]["id"], ada.id,
        "the iPhone's Apple ID now reaches the account"
    );
    api.stop().await;
}

#[tokio::test]
async fn an_apple_id_moved_by_a_redeem_takes_its_kept_token_along() {
    let (base, calls) = mock_apple().await;
    let api = Api::with(|s| s.apple = Some(apple(Some(&base), fixture_jwks(), true))).await;
    // A reinstalled iPhone signed in with Apple and made an empty account.
    let (token, nonce) = apple_sign_in("apple-sub-m");
    let (status, body) = api
        .exchange(json!({"provider": "apple", "token": token, "nonce": nonce,
                         "authorization_code": "code-m", "age_bracket": "adult"}))
        .await;
    assert_eq!(status, 200, "{body}");
    let empty = Phone::from(&body);

    let (ada, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    let (token, nonce) = apple_sign_in("apple-sub-m");
    let (status, body) = api
        .redeem(
            Some(&empty.access),
            json!({"code": code, "identity": {"provider": "apple", "token": token, "nonce": nonce}}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["attached"],
        json!(["apple"]),
        "moved off the empty account: {body}"
    );
    let owner: (Uuid,) = sqlx::query_as("select user_id from apple_tokens")
        .fetch_one(&api.pool)
        .await
        .unwrap();
    assert_eq!(
        owner.0.to_string(),
        ada.id,
        "the token kept for that Apple ID moved with it"
    );
    api.call("DELETE", "/me", Some(&empty.access), None).await;
    assert!(
        calls.revokes.lock().unwrap().is_empty(),
        "deleting the account left behind revokes nothing of the account the Apple ID joined"
    );
    api.stop().await;
}

// ---- the Google identity from Play Games ------------------------------------------

#[tokio::test]
async fn play_games_records_the_google_account_only_when_no_one_holds_it() {
    let google = mock_google().await;
    let api = Api::with(|s| s.play_games = Some(play_games(&google))).await;
    let (status, body) = api
        .exchange(
            json!({"provider": "play_games", "token": "good:41:a:oid", "age_bracket": "adult"}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let first = Phone::from(&body);
    assert_eq!(
        api.me(&first).await["identities"],
        json!(["google", "play_games"]),
        "OPEN_ID granted: the Google account is recorded"
    );

    let (status, body) = api
        .exchange(
            json!({"provider": "play_games", "token": "good:42:a:oid-41", "age_bracket": "adult"}),
        )
        .await;
    assert_eq!(status, 200, "a clash never fails the sign-in: {body}");
    assert_eq!(
        api.me(&Phone::from(&body)).await["identities"],
        json!(["play_games"]),
        "a Google account another account holds stays there"
    );

    let gate = json!({"provider": "play_games", "token": "good:43:a:oid"});
    assert_eq!(api.exchange(gate.clone()).await.0, 400);
    let mut aged = gate;
    aged["age_bracket"] = json!("adult");
    let (status, body) = api.exchange(aged).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        api.me(&Phone::from(&body)).await["identities"],
        json!(["google", "play_games"]),
        "the age gate keeps the Google account with the player"
    );

    let (guest, _) = api.guest().await;
    let (status, _) = api
        .call(
            "POST",
            "/auth/link",
            Some(&guest.access),
            Some(json!({"provider": "play_games", "token": "good:44:a:oid"})),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        api.me(&guest).await["identities"],
        json!(["device", "google", "play_games"]),
        "linking records it too"
    );

    let (_, body) = api
        .exchange(json!({"provider": "play_games", "token": "good:45:a", "age_bracket": "adult"}))
        .await;
    assert_eq!(
        api.me(&Phone::from(&body)).await["identities"],
        json!(["play_games"]),
        "no OPEN_ID, no Google account"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_redeem_records_the_google_account_only_with_its_play_games_player() {
    let google = mock_google().await;
    let api = Api::with(|s| s.play_games = Some(play_games(&google))).await;
    // Player 50 has an account with progress, made without OPEN_ID.
    let (status, body) = api
        .exchange(json!({"provider": "play_games", "token": "good:50:a", "age_bracket": "adult"}))
        .await;
    assert_eq!(status, 200, "{body}");
    let kept = Phone::from(&body);
    let (status, _) = api
        .call("POST", "/daily/claim", Some(&kept.access), None)
        .await;
    assert_eq!(status, 200);

    // The same phone joins another account with a code, offering the player with OPEN_ID.
    let (ada, _) = api.guest().await;
    let code = api.make_code(&ada).await;
    let (status, body) = api
        .redeem(
            Some(&kept.access),
            json!({"code": code, "device": device_id(), "leave_behind": kept.public_id,
                   "identity": {"provider": "play_games", "token": "good:50:b:oid"}}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["not_attached"],
        json!([{"provider": "play_games", "reason": "identity_taken"}]),
        "the player stays on the account that has progress"
    );
    assert_eq!(
        api.me(&ada).await["identities"],
        json!(["device"]),
        "and its Google account is not split off onto the account joined"
    );

    // The player's own next sign-in records it where the player is.
    let (status, body) = api
        .exchange(json!({"provider": "play_games", "token": "good:50:c:oid"}))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["user"]["id"], kept.id);
    assert_eq!(
        api.me(&kept).await["identities"],
        json!(["google", "play_games"])
    );

    // A player the redeem does attach brings its Google account along.
    let (bea, _) = api.guest().await;
    let code = api.make_code(&bea).await;
    let (status, body) = api
        .redeem(
            None,
            json!({"code": code, "device": device_id(),
                   "identity": {"provider": "play_games", "token": "good:51:a:oid"}}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        api.me(&bea).await["identities"],
        json!(["device", "google", "play_games"])
    );
    api.stop().await;
}

// ---- no joining on a verified address ---------------------------------------------

/// The web client id Google mints carrom's id tokens for in these tests.
const GOOGLE_CLIENT: &str = "carrom-test-web-client";

/// An identity token for `subject` whose issuer verified `email`: Google's
/// for carrom's client when `nonce` is None, Apple's for carrom's bundle
/// carrying the hash of `nonce` otherwise.
fn verified_address_token(subject: &str, email: &str, nonce: Option<&str>) -> String {
    let now = chrono::Utc::now().timestamp();
    let mut claims = json!({
        "sub": subject,
        "iat": now,
        "exp": now + 600,
        "email": email,
    });
    match nonce {
        None => {
            claims["iss"] = json!("https://accounts.google.com");
            claims["aud"] = json!(GOOGLE_CLIENT);
            claims["email_verified"] = json!(true);
        }
        Some(nonce) => {
            claims["iss"] = json!("https://appleid.apple.com");
            claims["aud"] = json!(BUNDLE);
            claims["nonce"] = json!(nonce_hash(nonce));
            claims["email_verified"] = json!("true");
            claims["is_private_email"] = json!("false");
        }
    }
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-key-1".to_owned());
    let key = EncodingKey::from_rsa_pem(include_bytes!("fixtures/test_signing_key.pem")).unwrap();
    server::auth::jwt_crypto::encode(&header, &claims, &key).unwrap()
}

/// Carrom with Google (in its `Verifiers`) and Apple (its own, nonced) both
/// trusting the fixture key.
async fn api_with_google_and_apple() -> Api {
    use server::api::Verifiers;
    use server::auth::verifier::{DeviceVerifier, OidcVerifier};
    Api::with(|s| {
        s.verifiers = Arc::new(Verifiers {
            google: Some(Arc::new(OidcVerifier::google(
                vec![GOOGLE_CLIENT.to_owned()],
                fixture_jwks(),
            ))),
            apple: None,
            device: DeviceVerifier,
        });
        s.apple = Some(apple(None, fixture_jwks(), false));
    })
    .await
}

#[tokio::test]
async fn a_carrom_sign_in_never_joins_another_account_on_a_verified_address() {
    // Chess joins a second provider to the account holding the address both
    // issuers verified. Carrom's accounts are linked, never merged (ADR 0008),
    // so the same sign-ins here must stay apart.
    let api = api_with_google_and_apple().await;
    let (status, body) = api
        .exchange(json!({
            "provider": "google",
            "token": verified_address_token("g-ada", "Ada@example.com", None),
            "age_bracket": "adult",
        }))
        .await;
    assert_eq!(status, 200, "{body}");
    let ada = Phone::from(&body);

    let nonce = raw_nonce();
    let apple = json!({
        "provider": "apple",
        "token": verified_address_token("a-ada", "ada@example.com", Some(&nonce)),
        "nonce": nonce,
    });
    let (status, body) = api.exchange(apple.clone()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("age_bracket_required")),
        "an Apple ID under a verified address another account holds is still a new account \
         here, so it meets the age gate rather than signing in as that account: {body}"
    );
    let mut aged = apple;
    aged["age_bracket"] = json!("adult");
    let (status, body) = api.exchange(aged).await;
    assert_eq!(status, 200, "{body}");
    assert_ne!(
        body["user"]["id"].as_str(),
        Some(ada.id.as_str()),
        "a carrom Apple sign-in must never join the Google account with its address: {body}"
    );

    let (status, body) = api
        .exchange(json!({
            "provider": "google",
            "token": verified_address_token("g-ada-2", "ada@example.com", None),
            "age_bracket": "adult",
        }))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_ne!(
        body["user"]["id"].as_str(),
        Some(ada.id.as_str()),
        "nor a second Google account with the same address: {body}"
    );

    assert_eq!(
        api.me(&ada).await["identities"],
        json!(["google"]),
        "nothing was attached to the account holding the address"
    );
    let recorded: i64 =
        sqlx::query_scalar("select count(*) from identities where verified_email is not null")
            .fetch_one(&api.pool)
            .await
            .unwrap();
    assert_eq!(recorded, 0, "carrom records no addresses to join on");
    api.stop().await;
}

#[tokio::test]
async fn a_carrom_link_records_no_address_for_a_later_sign_in_to_join() {
    let api = api_with_google_and_apple().await;
    let (ada, _) = api.guest().await;
    let nonce = raw_nonce();
    let (status, body) = api
        .call(
            "POST",
            "/auth/link",
            Some(&ada.access),
            Some(json!({
                "provider": "apple",
                "token": verified_address_token("a-ada", "ada@example.com", Some(&nonce)),
                "nonce": nonce,
            })),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    let (status, body) = api
        .exchange(json!({
            "provider": "google",
            "token": verified_address_token("g-ada", "ada@example.com", None),
            "age_bracket": "adult",
        }))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_ne!(
        body["user"]["id"].as_str(),
        Some(ada.id.as_str()),
        "a Google sign-in must not join the account an Apple ID with its address was linked \
         to: {body}"
    );
    let recorded: i64 =
        sqlx::query_scalar("select count(*) from identities where verified_email is not null")
            .fetch_one(&api.pool)
            .await
            .unwrap();
    assert_eq!(recorded, 0, "linking records no address on carrom either");
    api.stop().await;
}
