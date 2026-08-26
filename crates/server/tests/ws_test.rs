//! Two clients playing a real game over a real socket.
//!
//! The hub's own tests cover the rules; this one covers the wiring — that the
//! upgrade, the authentication, the fan-out and the close codes actually work
//! when a socket is involved.

use std::sync::Arc;

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use server::api::{AppState, Verifiers, router};
use server::auth::jwt::{AgeBracket, Jwt};
use server::auth::verifier::DeviceVerifier;
use server::store;
use sqlx::{Connection, Executor, PgConnection, PgPool};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

const ADMIN_URL: &str = "postgres://chessmate:chessmate@localhost:5432/chessmate";

struct TestServer {
    address: String,
    jwt: Jwt,
    db_name: String,
    pool: PgPool,
}

async fn start() -> TestServer {
    let db_name = format!("chessmate_ws_{}", Uuid::new_v4().simple());
    let create: &'static str =
        Box::leak(format!(r#"create database "{db_name}""#).into_boxed_str());
    let mut admin = PgConnection::connect(ADMIN_URL)
        .await
        .expect("cannot reach Postgres — run: docker compose -f infra/docker-compose.yml up -d");
    admin.execute(create).await.expect("create test database");

    let url = ADMIN_URL.rsplit_once('/').unwrap().0.to_owned() + "/" + &db_name;
    let pool = PgPool::connect(&url).await.expect("connect");
    store::migrate(&pool).await.expect("migrate");

    let jwt = Jwt::new(b"ws-test-secret");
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
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("{}", listener.local_addr().unwrap());
    // The caretaker is part of the server, not an optional extra. Starting it
    // here is what makes flagging and abandonment testable at all -- and a
    // harness that skipped it is how they came to be unwired in production.
    server::ws::spawn_caretaker(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });

    TestServer {
        address,
        jwt,
        db_name,
        pool,
    }
}

impl TestServer {
    fn token_for(&self, user: Uuid) -> String {
        self.jwt
            .issue_access(user, AgeBracket::Adult, false, Utc::now())
            .unwrap()
    }

    async fn cleanup(self) {
        let statement: &'static str = Box::leak(
            format!(r#"drop database if exists "{}" with (force)"#, self.db_name).into_boxed_str(),
        );
        self.pool.close().await;
        if let Ok(mut admin) = PgConnection::connect(ADMIN_URL).await {
            let _ = admin.execute(statement).await;
        }
    }
}

/// A real user row. Anonymous UUIDs are fine for the socket, but a finished
/// game is written against `users`, so a rated test needs accounts that exist.
async fn account(server: &TestServer, name: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("insert into users (id, display_name, age_bracket) values ($1, $2, 'adult')")
        .bind(id)
        .bind(name)
        .execute(&server.pool)
        .await
        .expect("create account");
    id
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(server: &TestServer, user: Uuid) -> Socket {
    let url = format!(
        "ws://{}/v1/ws?token={}",
        server.address,
        server.token_for(user)
    );
    let (socket, _) = tokio_tungstenite::connect_async(url)
        .await
        .expect("websocket upgrade");
    socket
}

async fn send(socket: &mut Socket, message: serde_json::Value) {
    socket
        .send(Message::Text(message.to_string().into()))
        .await
        .unwrap();
}

/// Reads until a message with the given `t`, or gives up.
async fn expect_message(socket: &mut Socket, kind: &str) -> serde_json::Value {
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
    loop {
        let next = tokio::time::timeout_at(deadline, socket.next())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for `{kind}`"));
        let Some(Ok(Message::Text(text))) = next else {
            panic!("socket closed while waiting for `{kind}`");
        };
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        if value["t"] == kind {
            return value;
        }
    }
}

#[tokio::test]
async fn two_players_are_matched_and_play_a_real_game() {
    let server = start().await;
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();

    let mut a = connect(&server, alice).await;
    let mut b = connect(&server, bob).await;

    send(
        &mut a,
        serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
    )
    .await;
    send(
        &mut b,
        serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
    )
    .await;

    let a_match = expect_message(&mut a, "match_found").await;
    let b_match = expect_message(&mut b, "match_found").await;

    let game_id = a_match["game_id"].as_str().unwrap().to_owned();
    assert_eq!(game_id, b_match["game_id"].as_str().unwrap());
    assert_ne!(
        a_match["your_colour"], b_match["your_colour"],
        "one of each, please"
    );

    // Whoever has White moves first.
    let (white, black) = if a_match["your_colour"] == "white" {
        (&mut a, &mut b)
    } else {
        (&mut b, &mut a)
    };

    send(
        white,
        serde_json::json!({"t": "move_make", "game_id": game_id, "uci": "e2e4", "seq": 1}),
    )
    .await;

    // Both sides see it.
    let seen_by_mover = expect_message(white, "move_applied").await;
    let seen_by_opponent = expect_message(black, "move_applied").await;
    assert_eq!(seen_by_mover["san"], "e4");
    assert_eq!(seen_by_opponent["san"], "e4");
    assert!(seen_by_opponent["fen"].as_str().unwrap().contains(" b "));

    server.cleanup().await;
}

#[tokio::test]
async fn a_move_out_of_turn_is_refused_and_only_the_sender_hears_about_it() {
    let server = start().await;
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();

    let mut a = connect(&server, alice).await;
    let mut b = connect(&server, bob).await;
    send(
        &mut a,
        serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
    )
    .await;
    send(
        &mut b,
        serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
    )
    .await;

    let a_match = expect_message(&mut a, "match_found").await;
    let b_match = expect_message(&mut b, "match_found").await;
    let game_id = a_match["game_id"].as_str().unwrap().to_owned();

    let (black, white) = if a_match["your_colour"] == "black" {
        (&mut a, &mut b)
    } else {
        (&mut b, &mut a)
    };
    let _ = &b_match;

    send(
        black,
        serde_json::json!({"t": "move_make", "game_id": game_id, "uci": "e7e5", "seq": 9}),
    )
    .await;

    let rejection = expect_message(black, "move_rejected").await;
    assert_eq!(
        rejection["seq"], 9,
        "the client must know what to roll back"
    );
    assert!(rejection["reason"].as_str().unwrap().contains("turn"));

    // The opponent must not learn what was attempted: it would leak what is
    // being clicked. Prove it by making a legal move and seeing that arrive
    // first — no rejection was queued ahead of it.
    send(
        white,
        serde_json::json!({"t": "move_make", "game_id": game_id, "uci": "d2d4", "seq": 1}),
    )
    .await;
    let next = white.next().await.unwrap().unwrap();
    let Message::Text(text) = next else {
        panic!("expected text")
    };
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["t"], "move_applied");

    server.cleanup().await;
}

#[tokio::test]
async fn resigning_ends_the_game_for_both() {
    let server = start().await;
    let mut a = connect(&server, Uuid::new_v4()).await;
    let mut b = connect(&server, Uuid::new_v4()).await;
    send(
        &mut a,
        serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
    )
    .await;
    send(
        &mut b,
        serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
    )
    .await;

    let a_match = expect_message(&mut a, "match_found").await;
    expect_message(&mut b, "match_found").await;
    let game_id = a_match["game_id"].as_str().unwrap().to_owned();

    send(
        &mut a,
        serde_json::json!({"t": "resign", "game_id": game_id}),
    )
    .await;

    let a_over = expect_message(&mut a, "game_over").await;
    let b_over = expect_message(&mut b, "game_over").await;
    assert_eq!(a_over["reason"], "resignation");
    assert_eq!(b_over["reason"], "resignation");
    assert_eq!(a_over["result"], b_over["result"]);

    server.cleanup().await;
}

#[tokio::test]
async fn a_bad_token_is_closed_with_a_code_the_client_can_act_on() {
    let server = start().await;
    let url = format!("ws://{}/v1/ws?token=not-a-real-token", server.address);
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();

    let message = socket.next().await.unwrap().unwrap();
    match message {
        Message::Close(Some(frame)) => {
            assert_eq!(u16::from(frame.code), server::ws::close_code::AUTH_EXPIRED);
        }
        other => panic!("expected a close frame, got {other:?}"),
    }

    server.cleanup().await;
}

#[tokio::test]
async fn a_build_below_the_floor_cannot_reach_the_game_loop() {
    let server = start().await;
    store::save_config(
        &server.pool,
        &server::config::AppConfig {
            min_supported_build: server::config::BuildFloor {
                android: 500,
                ios: 500,
            },
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let url = format!(
        "ws://{}/v1/ws?token={}&platform=android&build=499",
        server.address,
        server.token_for(Uuid::new_v4())
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();

    let message = socket.next().await.unwrap().unwrap();
    match message {
        Message::Close(Some(frame)) => {
            assert_eq!(
                u16::from(frame.code),
                server::ws::close_code::PROTOCOL_TOO_OLD,
                "a client too old for the protocol must not reach the game loop"
            );
        }
        other => panic!("expected a close frame, got {other:?}"),
    }

    server.cleanup().await;
}

#[tokio::test]
async fn a_finished_game_is_archived_and_both_ratings_move() {
    // The end-to-end proof that a result reaches the database. Glicko-2 was
    // implemented and unit-tested long before anything called it, so a passing
    // rating suite says nothing on its own about whether games get rated.
    let server = start().await;
    let white_or_black = account(&server, "Ada").await;
    let other = account(&server, "Linus").await;

    let mut a = connect(&server, white_or_black).await;
    let mut b = connect(&server, other).await;
    send(
        &mut a,
        serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
    )
    .await;
    send(
        &mut b,
        serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
    )
    .await;

    let a_match = expect_message(&mut a, "match_found").await;
    expect_message(&mut b, "match_found").await;
    let game_id = a_match["game_id"].as_str().unwrap().to_owned();

    send(
        &mut a,
        serde_json::json!({"t": "resign", "game_id": game_id}),
    )
    .await;
    expect_message(&mut a, "game_over").await;

    // Both sides are told what their rating did, and the two must disagree:
    // the resigner loses points and the opponent gains them.
    let a_rating = expect_message(&mut a, "rating_update").await;
    let b_rating = expect_message(&mut b, "rating_update").await;
    assert_eq!(a_rating["speed"], "blitz", "3+2 is a blitz game");
    assert!(
        a_rating["delta"].as_i64().unwrap() < 0,
        "the player who resigned must lose rating, got {a_rating}"
    );
    assert!(
        b_rating["delta"].as_i64().unwrap() > 0,
        "the player who was resigned to must gain rating, got {b_rating}"
    );
    assert_eq!(a_rating["provisional"], true, "one game is not a rating");

    let (archived, result, ply): (i64, String, i32) =
        sqlx::query_as("select count(*), max(result), max(ply_count) from games")
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(archived, 1, "the game must be in the archive");
    assert_eq!(ply, 0, "nobody moved");
    assert!(result == "white_wins" || result == "black_wins");

    let rated: i64 =
        sqlx::query_scalar("select count(*) from ratings where time_control = 'blitz'")
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(rated, 2, "both players must have a blitz rating");

    server.cleanup().await;
}

#[tokio::test]
async fn running_out_of_time_ends_the_game_without_anybody_sending_anything() {
    // Flagging cannot be driven by a request: the whole situation is that no
    // request is coming. This test fails outright if the caretaker is not
    // running, which is exactly how it stayed broken in production.
    let server = start().await;
    let mut a = connect(&server, account(&server, "Slowpoke").await).await;
    let mut b = connect(&server, account(&server, "Waiting").await).await;

    // The shortest control the parser accepts that still expires promptly.
    for socket in [&mut a, &mut b] {
        send(
            socket,
            serde_json::json!({"t": "queue_join", "time_control": "0+1"}),
        )
        .await;
    }
    expect_message(&mut a, "match_found").await;
    expect_message(&mut b, "match_found").await;

    // Neither player sends another byte.
    let over = expect_message(&mut a, "game_over").await;
    assert_eq!(over["reason"], "timeout");

    server.cleanup().await;
}
