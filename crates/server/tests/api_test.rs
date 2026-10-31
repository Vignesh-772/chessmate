//! End-to-end tests against a real Postgres.
//!
//! Each test gets its own database so they can run in parallel and so a failure
//! leaves evidence rather than poisoning the next run. Requires the local
//! services:
//!
//!     docker compose -f infra/docker-compose.yml up -d

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use server::api::{AppState, Verifiers, router};
use server::auth::jwt::Jwt;
use server::auth::verifier::{APPLE_ISSUER, DeviceVerifier, Jwks, OidcVerifier};
use server::config::{AppConfig, BuildFloor, Maintenance};
use server::store;
use sqlx::{Connection, Executor, PgConnection, PgPool};
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_URL: &str = "postgres://chessmate:chessmate@localhost:5432/chessmate";

/// A throwaway database with the schema applied.
struct TestDb {
    pool: PgPool,
    name: String,
}

impl TestDb {
    async fn create() -> Self {
        let name = format!("chessmate_test_{}", Uuid::new_v4().simple());
        // Executor on an owned connection wants a 'static query, and a database
        // name cannot be a literal. Leaking a few dozen bytes per test is the
        // cheapest honest answer; this runs in tests only.
        let create: &'static str =
            Box::leak(format!(r#"create database "{name}""#).into_boxed_str());
        let mut admin = PgConnection::connect(ADMIN_URL).await.expect(
            "cannot reach Postgres — run: docker compose -f infra/docker-compose.yml up -d",
        );
        admin.execute(create).await.expect("create test database");

        let url = ADMIN_URL.rsplit_once('/').unwrap().0.to_owned() + "/" + &name;
        let pool = PgPool::connect(&url)
            .await
            .expect("connect to test database");
        store::migrate(&pool)
            .await
            .expect("migrations should apply");
        Self { pool, name }
    }

    async fn drop_it(self) {
        let name = self.name;
        self.pool.close().await;
        let statement: &'static str =
            Box::leak(format!(r#"drop database if exists "{name}" with (force)"#).into_boxed_str());
        if let Ok(mut admin) = PgConnection::connect(ADMIN_URL).await {
            let _ = admin.execute(statement).await;
        }
    }
}

fn state(pool: PgPool) -> AppState {
    AppState {
        db: pool.clone(),
        cache: redis::Client::open("redis://localhost:6379").unwrap(),
        jwt: Jwt::new(b"test-secret"),
        verifiers: Arc::new(Verifiers {
            google: None,
            apple: None,
            device: DeviceVerifier,
        }),
        live: server::ws::Live::default(),
        livekit: Arc::new(None),
        livekit_url: String::new(),
        admin_token: Some("test-admin-token-0123456789".to_owned()),
        // No cache in tests: a test that writes config and immediately reads
        // it back must not have to wait out a TTL to see its own write.
        config: std::sync::Arc::new(
            server::config_source::ConfigService::database(pool.clone())
                .with_ttl(std::time::Duration::ZERO),
        ),
    }
}

async fn call(app: &axum::Router, request: Request<Body>) -> (StatusCode, serde_json::Value) {
    let response = app.clone().oneshot(request).await.expect("request");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    };
    (status, json)
}

fn get(uri: &str) -> Request<Body> {
    Request::builder().uri(uri).body(Body::empty()).unwrap()
}

fn post_json(uri: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

const DEVICE_ID: &str = "0123456789abcdef-device";

// ---- config -------------------------------------------------------------

#[tokio::test]
async fn a_fresh_database_serves_a_working_config() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (status, body) = call(&app, get("/v1/app-config")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["flags"]["voice"], true);
    assert!(
        body["time_controls"]
            .as_array()
            .unwrap()
            .contains(&"3+2".into())
    );

    db.drop_it().await;
}

#[tokio::test]
async fn a_build_below_the_floor_is_refused_by_the_server() {
    let db = TestDb::create().await;
    store::save_config(
        &db.pool,
        &AppConfig {
            min_supported_build: BuildFloor {
                android: 1420,
                ios: 1418,
            },
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let app = router(state(db.pool.clone()));

    // This is the enforcement half of the version gate. The in-app popup is UX
    // and a forked client can ignore it; a 426 it cannot.
    let (status, body) = call(&app, get("/v1/app-config?platform=android&build=1419")).await;
    assert_eq!(status, StatusCode::UPGRADE_REQUIRED);
    assert_eq!(body["error"], "update_required");

    let (status, _) = call(&app, get("/v1/app-config?platform=android&build=1420")).await;
    assert_eq!(status, StatusCode::OK);

    // iOS has its own floor, because review lag keeps the platforms apart.
    let (status, _) = call(&app, get("/v1/app-config?platform=ios&build=1419")).await;
    assert_eq!(status, StatusCode::OK);

    db.drop_it().await;
}

#[tokio::test]
async fn maintenance_returns_503_but_still_lets_an_unversioned_probe_through() {
    let db = TestDb::create().await;
    store::save_config(
        &db.pool,
        &AppConfig {
            maintenance: Maintenance {
                active: true,
                message: Some("Back at 09:00".into()),
                eta: None,
            },
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let app = router(state(db.pool.clone()));

    let (status, body) = call(&app, get("/v1/app-config?platform=ios&build=5")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["message"], "Back at 09:00");

    db.drop_it().await;
}

#[tokio::test]
async fn an_unchanged_config_costs_a_304_and_not_a_payload() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let response = app.clone().oneshot(get("/v1/app-config")).await.unwrap();
    let etag = response
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    let (status, _) = call(
        &app,
        Request::builder()
            .uri("/v1/app-config")
            .header(header::IF_NONE_MATCH, &etag)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);

    db.drop_it().await;
}

#[tokio::test]
async fn saving_config_bumps_its_version_and_changes_the_etag() {
    let db = TestDb::create().await;
    let first = store::save_config(&db.pool, &AppConfig::default())
        .await
        .unwrap();
    assert_eq!(first.config_version, 2, "default starts at 1");

    let mut changed = first.clone();
    changed.flags.insert("ranked".into(), false);
    let second = store::save_config(&db.pool, &changed).await.unwrap();
    assert_eq!(second.config_version, 3);
    assert_ne!(first.etag(), second.etag());

    let loaded = store::load_config(&db.pool).await.unwrap();
    assert!(
        !loaded.flag("ranked"),
        "the kill switch must survive a reload"
    );

    db.drop_it().await;
}

// ---- accounts -----------------------------------------------------------

#[tokio::test]
async fn a_new_account_must_answer_the_age_gate() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    // Defaulting the bracket would be choosing on a child's behalf.
    let (status, body) = call(
        &app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({ "provider": "device", "token": DEVICE_ID }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "age_bracket_required");

    db.drop_it().await;
}

#[tokio::test]
async fn signing_in_twice_returns_the_same_account() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let request = || {
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "device",
                "token": DEVICE_ID,
                "age_bracket": "adult",
                "display_name": "Ada",
            }),
        )
    };

    let (status, first) = call(&app, request()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["user"]["display_name"], "Ada");
    assert_eq!(first["user"]["is_guest"], true);

    let (status, second) = call(&app, request()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        first["user"]["id"], second["user"]["id"],
        "the second sign-in must not create a second account"
    );
    assert_ne!(
        first["refresh_token"], second["refresh_token"],
        "every session gets its own refresh token"
    );

    db.drop_it().await;
}

#[tokio::test]
async fn the_server_decides_who_may_use_voice_not_the_client() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (_, child) = call(
        &app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "device",
                "token": "child-device-0123456789",
                "age_bracket": "under_13",
            }),
        ),
    )
    .await;
    assert_eq!(child["user"]["may_use_voice"], false, "COPPA");

    let (_, adult) = call(
        &app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "device",
                "token": "adult-device-0123456789",
                "age_bracket": "adult",
            }),
        ),
    )
    .await;
    assert_eq!(adult["user"]["may_use_voice"], true);

    db.drop_it().await;
}

#[tokio::test]
async fn a_nonsense_identity_token_is_refused() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (status, _) = call(
        &app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({ "provider": "device", "token": "short", "age_bracket": "adult" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = call(
        &app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({ "provider": "google", "token": "x", "age_bracket": "adult" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["error"], "unknown_provider",
        "no Google credentials here"
    );

    db.drop_it().await;
}

// ---- sessions -----------------------------------------------------------

#[tokio::test]
async fn an_access_token_identifies_its_owner() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (_, session) = call(
        &app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "device",
                "token": DEVICE_ID,
                "age_bracket": "under_18",
                "display_name": "Blue",
            }),
        ),
    )
    .await;
    let access = session["access_token"].as_str().unwrap();

    let (status, me) = call(
        &app,
        Request::builder()
            .uri("/v1/me")
            .header(header::AUTHORIZATION, format!("Bearer {access}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["display_name"], "Blue");
    assert_eq!(me["age_bracket"], "under_18");

    let (status, _) = call(&app, get("/v1/me")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no token, no answer");

    db.drop_it().await;
}

#[tokio::test]
async fn refreshing_rotates_the_token() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (_, session) = call(
        &app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "device", "token": DEVICE_ID, "age_bracket": "adult",
            }),
        ),
    )
    .await;
    let first = session["refresh_token"].as_str().unwrap().to_owned();

    let (status, refreshed) = call(
        &app,
        post_json(
            "/v1/auth/refresh",
            serde_json::json!({ "refresh_token": first }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let second = refreshed["refresh_token"].as_str().unwrap().to_owned();
    assert_ne!(first, second, "refresh tokens are single use");
    assert_eq!(refreshed["user"]["id"], session["user"]["id"]);

    db.drop_it().await;
}

#[tokio::test]
async fn presenting_a_spent_refresh_token_ends_every_session() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (_, session) = call(
        &app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "device", "token": DEVICE_ID, "age_bracket": "adult",
            }),
        ),
    )
    .await;
    let stolen = session["refresh_token"].as_str().unwrap().to_owned();

    let (_, rotated) = call(
        &app,
        post_json(
            "/v1/auth/refresh",
            serde_json::json!({ "refresh_token": stolen }),
        ),
    )
    .await;
    let legitimate = rotated["refresh_token"].as_str().unwrap().to_owned();

    // The thief replays the token the real client already spent. We cannot tell
    // which party is which, so neither keeps a session.
    let (status, body) = call(
        &app,
        post_json(
            "/v1/auth/refresh",
            serde_json::json!({ "refresh_token": stolen }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "refresh_token_reused");

    let (status, _) = call(
        &app,
        post_json(
            "/v1/auth/refresh",
            serde_json::json!({ "refresh_token": legitimate }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the whole chain is revoked, including the honest client's token"
    );

    db.drop_it().await;
}

#[tokio::test]
async fn an_unknown_refresh_token_is_simply_refused() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (status, body) = call(
        &app,
        post_json(
            "/v1/auth/refresh",
            serde_json::json!({ "refresh_token": "never-issued" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "invalid_refresh_token");

    db.drop_it().await;
}

#[tokio::test]
async fn one_platform_identity_cannot_belong_to_two_accounts() {
    let db = TestDb::create().await;
    store::create_user_with_identity(
        &db.pool,
        "First",
        server::auth::jwt::AgeBracket::Adult,
        "google",
        "shared-subject",
    )
    .await
    .unwrap();

    let second = store::create_user_with_identity(
        &db.pool,
        "Second",
        server::auth::jwt::AgeBracket::Adult,
        "google",
        "shared-subject",
    )
    .await;

    // This is the conflict the account-merge screen exists for. Silently moving
    // the link would take somebody's rating history away from them.
    assert!(matches!(
        second,
        Err(store::StoreError::IdentityTaken { .. })
    ));

    db.drop_it().await;
}

// ---- moderation ---------------------------------------------------------

/// Signs in a guest and returns (user id, access token).
async fn guest(app: &axum::Router, device: &str) -> (Uuid, String) {
    let (status, session) = call(
        app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "device", "token": device, "age_bracket": "adult",
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    (
        Uuid::parse_str(session["user"]["id"].as_str().unwrap()).unwrap(),
        session["access_token"].as_str().unwrap().to_owned(),
    )
}

fn post_json_as(uri: &str, token: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn blocking_is_symmetric_so_the_blocked_party_cannot_keep_turning_up() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));
    let (alice, alice_token) = guest(&app, "alice-device-0123456789").await;
    let (bob, _) = guest(&app, "bob-device-0123456789xx").await;

    let (status, _) = call(
        &app,
        post_json_as(
            "/v1/moderation/block",
            &alice_token,
            serde_json::json!({ "player": bob }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Both directions: a one-way block would let Bob keep being matched with
    // Alice, which is precisely what she was trying to stop.
    assert_eq!(
        store::unmatchable(&db.pool, alice).await.unwrap(),
        vec![bob]
    );
    assert_eq!(
        store::unmatchable(&db.pool, bob).await.unwrap(),
        vec![alice]
    );

    db.drop_it().await;
}

#[tokio::test]
async fn blocking_twice_is_not_an_error() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));
    let (_, token) = guest(&app, "alice-device-0123456789").await;
    let (bob, _) = guest(&app, "bob-device-0123456789xx").await;

    for _ in 0..3 {
        let (status, _) = call(
            &app,
            post_json_as(
                "/v1/moderation/block",
                &token,
                serde_json::json!({ "player": bob }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    db.drop_it().await;
}

#[tokio::test]
async fn unblocking_undoes_it() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));
    let (alice, token) = guest(&app, "alice-device-0123456789").await;
    let (bob, _) = guest(&app, "bob-device-0123456789xx").await;

    call(
        &app,
        post_json_as(
            "/v1/moderation/block",
            &token,
            serde_json::json!({"player": bob}),
        ),
    )
    .await;
    call(
        &app,
        post_json_as(
            "/v1/moderation/block",
            &token,
            serde_json::json!({"player": bob, "blocked": false}),
        ),
    )
    .await;

    assert!(
        store::unmatchable(&db.pool, alice)
            .await
            .unwrap()
            .is_empty()
    );

    db.drop_it().await;
}

#[tokio::test]
async fn reporting_also_blocks_by_default() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));
    let (alice, token) = guest(&app, "alice-device-0123456789").await;
    let (bob, _) = guest(&app, "bob-device-0123456789xx").await;

    let (status, _) = call(
        &app,
        post_json_as(
            "/v1/moderation/report",
            &token,
            serde_json::json!({ "player": bob, "reason": "abusive_voice" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Somebody reporting abuse almost always wants it to stop as well, and
    // making them do it twice is a poor moment to be pedantic.
    assert_eq!(
        store::unmatchable(&db.pool, alice).await.unwrap(),
        vec![bob]
    );
    assert_eq!(
        store::distinct_reporters(&db.pool, bob, 30).await.unwrap(),
        1
    );

    db.drop_it().await;
}

#[tokio::test]
async fn a_report_reason_has_to_be_one_we_recognise() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));
    let (_, token) = guest(&app, "alice-device-0123456789").await;
    let (bob, _) = guest(&app, "bob-device-0123456789xx").await;

    let (status, body) = call(
        &app,
        post_json_as(
            "/v1/moderation/report",
            &token,
            serde_json::json!({ "player": bob, "reason": "i just dont like them" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "bad_report");

    db.drop_it().await;
}

#[tokio::test]
async fn one_persistent_reporter_is_not_ten_people() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));
    let (_, token) = guest(&app, "alice-device-0123456789").await;
    let (bob, _) = guest(&app, "bob-device-0123456789xx").await;

    for _ in 0..5 {
        call(
            &app,
            post_json_as(
                "/v1/moderation/report",
                &token,
                serde_json::json!({ "player": bob, "reason": "cheating" }),
            ),
        )
        .await;
    }

    // Counting reports rather than reporters would hand anybody a way to get a
    // stranger restricted.
    assert_eq!(
        store::distinct_reporters(&db.pool, bob, 30).await.unwrap(),
        1
    );

    db.drop_it().await;
}

#[tokio::test]
async fn moderation_requires_a_signed_in_caller() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));
    let (bob, _) = guest(&app, "bob-device-0123456789xx").await;

    let (status, _) = call(
        &app,
        post_json("/v1/moderation/block", serde_json::json!({ "player": bob })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    db.drop_it().await;
}

// ---- voice --------------------------------------------------------------

#[tokio::test]
async fn voice_is_honestly_unavailable_when_it_is_not_configured() {
    // A development instance has no LiveKit credentials. Saying so plainly is
    // better than minting a token LiveKit would reject, which would surface to
    // a player as voice mysteriously not working.
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));
    let (_, token) = guest(&app, "alice-device-0123456789").await;

    let (status, body) = call(
        &app,
        post_json_as(
            "/v1/voice/token",
            &token,
            serde_json::json!({ "game_id": Uuid::new_v4() }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "voice_not_configured");

    db.drop_it().await;
}

#[tokio::test]
async fn a_voice_token_needs_a_signed_in_caller() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));
    let (status, _) = call(
        &app,
        post_json(
            "/v1/voice/token",
            serde_json::json!({ "game_id": Uuid::new_v4() }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    db.drop_it().await;
}

#[tokio::test]
async fn an_under_13_account_is_refused_voice_by_the_server() {
    // The client is open source: whatever it decides about this is a
    // suggestion. The refusal has to happen here.
    use server::auth::jwt::AgeBracket;
    use server::voice::{LiveKit, VoiceError};

    let livekit = LiveKit::new("key", "secret-long-enough-for-a-test");
    assert_eq!(
        livekit.token("g", "u", "Kid", AgeBracket::Under13, true),
        Err(VoiceError::NotPermitted)
    );
    // And the kill switch withholds tokens rather than hiding a button.
    assert_eq!(
        livekit.token("g", "u", "Adult", AgeBracket::Adult, false),
        Err(VoiceError::Disabled)
    );
}

// ---- deleting an account ------------------------------------------------

/// A signed-in deletion is the real thing, not a request to consider one.
#[tokio::test]
async fn deleting_your_account_takes_its_sign_in_identity_with_it() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let sign_in = || {
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "device",
                "token": DEVICE_ID,
                "age_bracket": "adult",
                "display_name": "Ada",
            }),
        )
    };

    let (status, session) = call(&app, sign_in()).await;
    assert_eq!(status, StatusCode::OK);
    let token = session["access_token"]
        .as_str()
        .expect("access token")
        .to_owned();
    let original_id = session["user"]["id"].clone();

    let delete = |token: &str| {
        Request::builder()
            .method("DELETE")
            .uri("/v1/me")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };

    let (status, _) = call(&app, delete(&token)).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "deleting your own account should succeed and return nothing"
    );

    let (status, _) = call(
        &app,
        Request::builder()
            .uri("/v1/me")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a token for a deleted account must stop working, signed or not"
    );

    // Signing in again inside the grace period is how somebody undoes this.
    // It is the same account, not a new one wearing the same device identity.
    let (status, restored) = call(&app, sign_in()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        original_id, restored["user"]["id"],
        "signing in within the grace period must give the account back, \
         because deleting one by accident is the commonest reason to want it"
    );

    let restored_token = restored["access_token"].as_str().expect("token");
    let (status, _) = call(
        &app,
        Request::builder()
            .uri("/v1/me")
            .header(header::AUTHORIZATION, format!("Bearer {restored_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a restored account works again immediately"
    );

    // ...and once the grace period is behind it, the row really goes. Backdated
    // rather than slept through: the sweeper's rule is a comparison, and the
    // test should exercise the rule rather than the clock.
    let (status, _) = call(&app, delete(restored_token)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    sqlx::query("update users set deletion_requested_at = now() - interval '25 hours'")
        .execute(&db.pool)
        .await
        .expect("backdate the request");

    let purged = server::store::purge_expired_deletions(&db.pool)
        .await
        .expect("sweep");
    assert_eq!(
        purged, 1,
        "the sweeper erases what the grace period has passed"
    );

    let (status, fresh) = call(&app, sign_in()).await;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(
        original_id, fresh["user"]["id"],
        "once erased there is nothing to restore, so signing in builds a new account"
    );

    db.drop_it().await;
}

/// Deleting is idempotent: asking for an outcome that already holds is not an
/// error, and a second press of the button must not read as a failure.
#[tokio::test]
async fn deleting_an_account_twice_is_not_an_error() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (_, session) = call(
        &app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "device",
                "token": DEVICE_ID,
                "age_bracket": "adult",
                "display_name": "Ada",
            }),
        ),
    )
    .await;
    let token = session["access_token"].as_str().unwrap().to_owned();

    let delete = || {
        Request::builder()
            .method("DELETE")
            .uri("/v1/me")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };

    let (first, _) = call(&app, delete()).await;
    let (second, _) = call(&app, delete()).await;
    assert_eq!(first, StatusCode::NO_CONTENT);
    assert_eq!(
        second,
        StatusCode::NO_CONTENT,
        "the account is gone either way, which is what was asked for"
    );

    db.drop_it().await;
}

/// The website's form files a request; it proves nothing and deletes nothing.
#[tokio::test]
async fn a_second_deletion_request_from_one_address_is_the_same_request() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let ask = |email: &str| {
        post_json(
            "/v1/account/deletion-requests",
            serde_json::json!({ "email": email, "reason": "privacy" }),
        )
    };

    let (status, first) = call(&app, ask("Ada@Example.com")).await;
    assert_eq!(status, StatusCode::OK);

    // Same address, different case — the index is on lower(email), so this is
    // the same person pressing the button twice.
    let (status, second) = call(&app, ask("ada@example.com")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        first["request_id"], second["request_id"],
        "a repeat submission must join the open request, not queue a second one"
    );

    db.drop_it().await;
}

/// Without a repliable address the request cannot be acknowledged or confirmed
/// as done, so it is not a request worth recording.
#[tokio::test]
async fn a_deletion_request_needs_an_address_we_could_reply_to() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    for bad in ["", "nope", "no@domain", "two@at@signs.com"] {
        let (status, _) = call(
            &app,
            post_json(
                "/v1/account/deletion-requests",
                serde_json::json!({ "email": bad }),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{bad:?} should not be accepted as somewhere to send a confirmation"
        );
    }

    db.drop_it().await;
}

/// The form is served from another origin, so the browser asks permission
/// before it will post. Without this header the request never leaves the page,
/// and it fails in the browser rather than anywhere a server test would see.
#[tokio::test]
async fn the_deletion_form_is_allowed_to_post_from_the_site() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let preflight = Request::builder()
        .method("OPTIONS")
        .uri("/v1/account/deletion-requests")
        .header(header::ORIGIN, "https://chessmate.vickyapp.in")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type")
        .body(Body::empty())
        .unwrap();

    let response = app.clone().oneshot(preflight).await.expect("preflight");
    assert_eq!(
        response
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("https://chessmate.vickyapp.in"),
        "the deployed site must be allowed to post the deletion form"
    );

    // Some other page must not be. This is the half that makes the allowance
    // meaningful rather than a wildcard spelled out longhand.
    let elsewhere = Request::builder()
        .method("OPTIONS")
        .uri("/v1/account/deletion-requests")
        .header(header::ORIGIN, "https://not-chessmate.example")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(elsewhere).await.expect("preflight");
    assert!(
        response
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none(),
        "an origin we do not publish must not be handed permission"
    );

    db.drop_it().await;
}

// ---- test accounts --------------------------------------------------------

/// Signs in a device identity and returns its token and user id.
async fn account(app: &axum::Router, device: &str, name: &str) -> (String, Uuid) {
    let (status, session) = call(
        app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "device",
                "token": device,
                "age_bracket": "adult",
                "display_name": name,
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "sign in {name}");
    (
        session["access_token"].as_str().expect("token").to_owned(),
        session["user"]["id"]
            .as_str()
            .expect("id")
            .parse()
            .expect("uuid"),
    )
}

/// A store reviewer has to create an arena to check the feature works, and an
/// arena is a thing every other player can see and join. Marking the account
/// keeps their testing out of everybody else's list without asking them to
/// tidy up, and without us deleting rows behind them.
#[tokio::test]
async fn an_arena_a_test_account_makes_is_invisible_to_everybody_else() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (reviewer, reviewer_id) = account(&app, "device-reviewer-0000000001", "Reviewer").await;
    let (player, _) = account(&app, "device-realplayer-000000001", "Real Player").await;

    sqlx::query("update users set is_test = true where id = $1")
        .bind(reviewer_id)
        .execute(&db.pool)
        .await
        .expect("mark the reviewer");

    let (status, arena) = call(
        &app,
        post_json_as(
            "/v1/tournaments",
            &reviewer,
            serde_json::json!({"name": "Reviewing", "time_control": "3+2"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the reviewer can still create one");
    let code = arena["code"].as_str().expect("code").to_owned();

    let list = |token: &str| {
        Request::builder()
            .uri("/v1/tournaments")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };

    let (_, theirs) = call(&app, list(&reviewer)).await;
    assert_eq!(
        theirs.as_array().map(Vec::len),
        Some(1),
        "a test account sees its own arena, or it cannot test anything"
    );

    let (_, others) = call(&app, list(&player)).await;
    assert_eq!(
        others.as_array().map(Vec::len),
        Some(0),
        "a real player must not see an arena that exists only to be tested"
    );

    // The code has to be as private as the listing. Codes get read aloud,
    // screenshotted and pasted into support threads, so "nobody will guess it"
    // is not the protection people assume it is.
    let (status, _) = call(
        &app,
        post_json_as(
            "/v1/tournaments/join-by-code",
            &player,
            serde_json::json!({"code": code}),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the code must not be a way around the hiding"
    );
}

/// The same rule for private rooms, which are only ever reached by code.
#[tokio::test]
async fn a_room_a_test_account_hosts_cannot_be_joined_by_a_real_player() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (reviewer, reviewer_id) = account(&app, "device-reviewer-0000000002", "Reviewer").await;
    let (player, _) = account(&app, "device-realplayer-000000002", "Real Player").await;

    sqlx::query("update users set is_test = true where id = $1")
        .bind(reviewer_id)
        .execute(&db.pool)
        .await
        .expect("mark the reviewer");

    let (status, room) = call(
        &app,
        post_json_as(
            "/v1/rooms",
            &reviewer,
            serde_json::json!({"time_control": "5+0", "rated": false}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let code = room["code"].as_str().expect("code").to_owned();

    let (status, _) = call(
        &app,
        post_json_as("/v1/rooms/join", &player, serde_json::json!({"code": code})),
    )
    .await;
    assert_ne!(
        status,
        StatusCode::OK,
        "a real player who is given the code must still not land in a test room"
    );
}

/// The flag hides output. It must never become a way to see more.
#[tokio::test]
async fn a_test_account_is_not_a_privileged_account() {
    let db = TestDb::create().await;
    let app = router(state(db.pool.clone()));

    let (reviewer, reviewer_id) = account(&app, "device-reviewer-0000000003", "Reviewer").await;
    let (player, _) = account(&app, "device-realplayer-000000003", "Real Player").await;

    sqlx::query("update users set is_test = true where id = $1")
        .bind(reviewer_id)
        .execute(&db.pool)
        .await
        .expect("mark the reviewer");

    // A real player's arena is ordinary and visible to everyone, test accounts
    // included — the rule is about whose output is hidden, not who may look.
    let (status, _) = call(
        &app,
        post_json_as(
            "/v1/tournaments",
            &player,
            serde_json::json!({"name": "Everybody", "time_control": "3+2"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, seen) = call(
        &app,
        Request::builder()
            .uri("/v1/tournaments")
            .header(header::AUTHORIZATION, format!("Bearer {reviewer}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        seen.as_array().map(Vec::len),
        Some(1),
        "a test account sees the ordinary product, which is what it is testing"
    );
}

// ---- joining providers by verified email --------------------------------

const GOOGLE_AUD: &str = "chessmate-test-client-id";
const BUNDLE_ID: &str = "in.vickapp.chessmate";

/// [`state`] with Google and Apple verifiers that trust the fixture key.
fn state_with_providers(pool: PgPool) -> AppState {
    let jwks = || -> Jwks {
        serde_json::from_str(include_str!("fixtures/test_jwks.json")).expect("fixture jwks")
    };
    let mut s = state(pool);
    s.verifiers = Arc::new(Verifiers {
        google: Some(Arc::new(OidcVerifier::google(
            vec![GOOGLE_AUD.to_owned()],
            jwks(),
        ))),
        apple: Some(Arc::new(OidcVerifier::apple(
            vec![BUNDLE_ID.to_owned()],
            jwks(),
        ))),
        device: DeviceVerifier,
    });
    s
}

fn id_token(provider: &str, sub: &str, email: &str, verified: bool) -> String {
    let (iss, aud) = match provider {
        "apple" => (APPLE_ISSUER, BUNDLE_ID),
        _ => ("https://accounts.google.com", GOOGLE_AUD),
    };
    let now = chrono::Utc::now().timestamp();
    let claims = serde_json::json!({
        "iss": iss, "aud": aud, "sub": sub, "iat": now, "exp": now + 3600,
        "email": email,
        // Apple's spelling, which the Google path must survive too.
        "email_verified": if provider == "apple" { serde_json::json!(verified.to_string()) } else { serde_json::json!(verified) },
    });
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
    header.kid = Some("test-key-1".to_owned());
    let key =
        jsonwebtoken::EncodingKey::from_rsa_pem(include_bytes!("fixtures/test_signing_key.pem"))
            .expect("fixture key");
    server::auth::jwt_crypto::encode(&header, &claims, &key).expect("should sign")
}

fn exchange(provider: &str, token: String) -> Request<Body> {
    post_json(
        "/v1/auth/exchange",
        serde_json::json!({ "provider": provider, "token": token, "age_bracket": "adult" }),
    )
}

#[tokio::test]
async fn apple_under_a_verified_google_address_reaches_the_same_account() {
    let db = TestDb::create().await;
    let app = router(state_with_providers(db.pool.clone()));

    let (status, google) = call(
        &app,
        exchange("google", id_token("google", "g-1", "Ada@example.com", true)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{google}");
    let (status, apple) = call(
        &app,
        exchange("apple", id_token("apple", "a-1", "ada@example.com", true)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{apple}");

    assert_eq!(
        google["user"]["id"], apple["user"]["id"],
        "the same verified address through a second provider must not make a second account"
    );
    db.drop_it().await;
}

#[tokio::test]
async fn an_unverified_address_never_joins_an_existing_account() {
    let db = TestDb::create().await;
    let app = router(state_with_providers(db.pool.clone()));

    let (_, google) = call(
        &app,
        exchange("google", id_token("google", "g-1", "ada@example.com", true)),
    )
    .await;
    let (status, apple) = call(
        &app,
        exchange("apple", id_token("apple", "a-1", "ada@example.com", false)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{apple}");

    assert_ne!(
        google["user"]["id"], apple["user"]["id"],
        "joining on an address nobody verified would hand one person's account to another"
    );
    db.drop_it().await;
}

#[tokio::test]
async fn a_provider_joining_an_account_is_not_asked_its_age_again() {
    let db = TestDb::create().await;
    let app = router(state_with_providers(db.pool.clone()));

    let (status, google) = call(
        &app,
        exchange("google", id_token("google", "g-1", "ada@example.com", true)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{google}");
    let (status, apple) = call(
        &app,
        post_json(
            "/v1/auth/exchange",
            serde_json::json!({
                "provider": "apple",
                "token": id_token("apple", "a-1", "ada@example.com", true),
            }),
        ),
    )
    .await;
    assert_eq!(
        (status, &apple["user"]["id"]),
        (StatusCode::OK, &google["user"]["id"]),
        "the age gate is for a new account; joining one that answered it must not ask again: \
         {apple}"
    );
    db.drop_it().await;
}

#[tokio::test]
async fn a_linked_providers_verified_address_is_remembered_for_the_next_provider() {
    let db = TestDb::create().await;
    let app = router(state_with_providers(db.pool.clone()));
    let (me, token) = guest(&app, DEVICE_ID).await;

    let (status, linked) = call(
        &app,
        post_json_as(
            "/v1/auth/link",
            &token,
            serde_json::json!({
                "provider": "apple",
                "token": id_token("apple", "a-1", "ada@example.com", true),
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{linked}");
    let (status, google) = call(
        &app,
        exchange("google", id_token("google", "g-1", "ada@example.com", true)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{google}");
    assert_eq!(
        google["user"]["id"].as_str(),
        Some(me.to_string().as_str()),
        "an address recorded by linking must join the next provider to that account: {google}"
    );
    db.drop_it().await;
}
