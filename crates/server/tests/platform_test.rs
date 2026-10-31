//! The multi-app surface (ADR 0011): which prefixes answer, and which tokens
//! each app will accept.
//!
//! Runs against a real Postgres, like the other API tests:
//!
//!     docker compose -f infra/docker-compose.yml up -d postgres

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use chrono::Utc;
use http_body_util::BodyExt;
use server::api::{AppState, Verifiers, router};
use server::auth::jwt::{AgeBracket, Jwt};
use server::auth::verifier::DeviceVerifier;
use server::platform::AppId;
use server::store;
use sqlx::{Connection, Executor, PgConnection, PgPool};
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_URL: &str = "postgres://chessmate:chessmate@localhost:5432/chessmate";

struct TestDb {
    pool: PgPool,
    name: String,
}

impl TestDb {
    async fn create() -> Self {
        let name = format!("chessmate_platform_{}", Uuid::new_v4().simple());
        let create: &'static str =
            Box::leak(format!(r#"create database "{name}""#).into_boxed_str());
        let mut admin = PgConnection::connect(ADMIN_URL).await.expect(
            "cannot reach Postgres — run: docker compose -f infra/docker-compose.yml up -d postgres",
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

fn chess_state(pool: PgPool) -> AppState {
    AppState {
        db: pool.clone(),
        cache: redis::Client::open("redis://localhost:6379").unwrap(),
        jwt: Jwt::new(b"chess-test-secret"),
        verifiers: Arc::new(Verifiers {
            google: None,
            apple: None,
            device: DeviceVerifier,
        }),
        live: server::ws::Live::default(),
        livekit: Arc::new(None),
        livekit_url: String::new(),
        admin_token: None,
        config: Arc::new(
            server::config_source::ConfigService::database(pool.clone())
                .with_ttl(std::time::Duration::ZERO),
        ),
    }
}

async fn call(app: &axum::Router, request: Request<Body>) -> (StatusCode, serde_json::Value) {
    let response = app.clone().oneshot(request).await.expect("request");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

fn get(uri: &str, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder.body(Body::empty()).unwrap()
}

fn sign_in(uri: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::json!({
                "provider": "device",
                "token": "platform-test-device-0001",
                "age_bracket": "adult",
            })
            .to_string(),
        ))
        .unwrap()
}

#[tokio::test]
async fn chess_answers_at_the_legacy_prefix_and_at_its_own() {
    let db = TestDb::create().await;
    let app = router(chess_state(db.pool.clone()));

    for prefix in ["/v1", "/chess/v1"] {
        let (status, body) = call(&app, get(&format!("{prefix}/app-config"), None)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{prefix}/app-config must answer: builds in the store use /v1 and new ones /chess/v1"
        );
        assert!(
            body["flags"].is_object(),
            "{prefix} must serve chess's own document: {body}"
        );
    }

    // One account, reachable through either prefix: they are the same app.
    let (status, legacy) = call(&app, sign_in("/v1/auth/exchange")).await;
    assert_eq!(status, StatusCode::OK, "legacy sign-in: {legacy}");
    let (status, current) = call(&app, sign_in("/chess/v1/auth/exchange")).await;
    assert_eq!(status, StatusCode::OK, "prefixed sign-in: {current}");
    assert_eq!(
        legacy["user"]["id"], current["user"]["id"],
        "/v1 and /chess/v1 are one app with one database, so one device is one account"
    );

    let token = current["access_token"].as_str().unwrap();
    let (status, _) = call(&app, get("/v1/me", Some(token))).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a token minted under /chess/v1 opens /v1"
    );

    db.drop_it().await;
}

#[tokio::test]
async fn health_stays_at_the_root() {
    let db = TestDb::create().await;
    let app = router(chess_state(db.pool.clone()));
    let (status, body) = call(&app, get("/health", None)).await;
    assert_ne!(
        status,
        StatusCode::NOT_FOUND,
        "the load balancer probes /health; moving it takes the whole server out of rotation"
    );
    assert!(
        body["postgres"].is_object(),
        "health reports its dependencies: {body}"
    );
    db.drop_it().await;
}

#[tokio::test]
async fn a_carrom_token_at_a_chess_route_is_wrong_app() {
    let db = TestDb::create().await;
    let app = router(chess_state(db.pool.clone()));

    let carrom = Jwt::for_app(AppId::Carrom, b"carrom-test-secret");
    let token = carrom
        .issue_access(Uuid::new_v4(), AgeBracket::Adult, true, Utc::now())
        .unwrap();

    for prefix in ["/v1", "/chess/v1"] {
        let (status, body) = call(&app, get(&format!("{prefix}/me"), Some(&token))).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{prefix}: carrom sessions do not open chess"
        );
        assert_eq!(
            body["error"], "wrong_app",
            "{prefix}: the client must be told it is at the wrong app, not sent to sign in again"
        );
    }

    db.drop_it().await;
}
