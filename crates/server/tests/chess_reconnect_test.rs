//! Chess's socket registry across a reconnect: the old socket closing after
//! the new one connected must not take the new one down with it.
//!
//!     docker compose -f infra/docker-compose.yml up -d postgres

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use server::api::{AppState, Verifiers, router};
use server::auth::jwt::{AgeBracket, Jwt};
use server::auth::verifier::DeviceVerifier;
use sqlx::{Connection, Executor, PgConnection, PgPool};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

const ADMIN_URL: &str = "postgres://chessmate:chessmate@localhost:5432/chessmate";

#[tokio::test]
async fn an_old_socket_closing_after_a_reconnect_leaves_the_new_one_working() {
    let name = format!("chessmate_reconnect_{}", Uuid::new_v4().simple());
    let create: &'static str = Box::leak(format!(r#"create database "{name}""#).into_boxed_str());
    let mut admin = PgConnection::connect(ADMIN_URL)
        .await
        .expect("reach Postgres");
    admin.execute(create).await.expect("create database");
    let pool = PgPool::connect(&(ADMIN_URL.rsplit_once('/').unwrap().0.to_owned() + "/" + &name))
        .await
        .unwrap();
    server::store::migrate(&pool).await.unwrap();

    let jwt = Jwt::new(b"reconnect-test");
    let state = AppState {
        db: pool.clone(),
        cache: redis::Client::open("redis://localhost:6379").unwrap(),
        jwt: jwt.clone(),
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
            server::config_source::ConfigService::database(pool.clone()).with_ttl(Duration::ZERO),
        ),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });

    let token = jwt
        .issue_access(Uuid::new_v4(), AgeBracket::Adult, false, Utc::now())
        .unwrap();
    let url = format!("ws://{address}/v1/ws?token={token}");
    let (mut old, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let (mut new, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    // Let the new socket register before the old one goes, as on a phone
    // that reconnects before the dead connection times out.
    tokio::time::sleep(Duration::from_millis(200)).await;
    old.close(None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    new.send(Message::Text(r#"{"t":"ping"}"#.into()))
        .await
        .unwrap();
    let pong = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(frame)) = new.next().await {
            if let Message::Text(text) = frame
                && text.contains("pong")
            {
                return true;
            }
        }
        false
    })
    .await;
    assert_eq!(
        pong,
        Ok(true),
        "the old socket's teardown unregistered the new one, so the player now receives nothing"
    );

    pool.close().await;
    let drop: &'static str =
        Box::leak(format!(r#"drop database if exists "{name}" with (force)"#).into_boxed_str());
    let _ = admin.execute(drop).await;
}
