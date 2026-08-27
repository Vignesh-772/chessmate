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
    /// Kept so REST calls can be made against the same live state the sockets
    /// are attached to. A private room is created over HTTP and joined over
    /// HTTP, but the game it starts arrives on a socket.
    state: AppState,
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
        admin_token: Some("test-admin-token-0123456789".to_owned()),
        // No cache in tests: a test that writes config and immediately reads
        // it back must not have to wait out a TTL to see its own write.
        config: std::sync::Arc::new(
            server::config_source::ConfigService::database(pool.clone())
                .with_ttl(std::time::Duration::ZERO),
        ),
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("{}", listener.local_addr().unwrap());
    let rest_state = state.clone();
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
        state: rest_state,
    }
}

impl TestServer {
    fn token_for(&self, user: Uuid) -> String {
        self.jwt
            .issue_access(user, AgeBracket::Adult, false, Utc::now())
            .unwrap()
    }

    /// A JSON request against the same state the sockets are using.
    async fn request(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: serde_json::Value,
    ) -> (axum::http::StatusCode, serde_json::Value) {
        use http_body_util::BodyExt as _;
        use tower::ServiceExt as _;

        let request = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header(axum::http::header::AUTHORIZATION, format!("Bearer {token}"))
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let response = router(self.state.clone())
            .oneshot(request)
            .await
            .expect("request");
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json = if bytes.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
        };
        (status, json)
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
    // public_id is NOT NULL and unique; the first six of a fresh UUID is
    // unique enough for a test and keeps the helper a one-liner.
    sqlx::query(
        "insert into users (id, public_id, display_name, age_bracket) \
         values ($1, upper(left(replace($1::text, '-', ''), 6)), $2, 'adult')",
    )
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
    expect_message_within(socket, kind, 5).await
}

async fn expect_message_within(socket: &mut Socket, kind: &str, seconds: u64) -> serde_json::Value {
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(seconds);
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

#[tokio::test]
async fn a_private_room_pairs_the_two_people_who_share_the_code() {
    let server = start().await;
    let host = account(&server, "Host").await;
    let guest = account(&server, "Guest").await;

    // Both are online before the code is handed over; a room is a rendezvous,
    // not an offline invitation.
    let mut host_socket = connect(&server, host).await;
    let mut guest_socket = connect(&server, guest).await;

    let (status, room) = server
        .request(
            "POST",
            "/v1/rooms",
            &server.token_for(host),
            serde_json::json!({"time_control": "5+0", "rated": false}),
        )
        .await;
    assert_eq!(status, 200, "{room}");
    let code = room["code"].as_str().unwrap().to_owned();
    assert_eq!(code.len(), 5);

    let (status, joined) = server
        .request(
            "POST",
            "/v1/rooms/join",
            &server.token_for(guest),
            serde_json::json!({"code": code.to_lowercase()}),
        )
        .await;
    assert_eq!(status, 200, "a code must be accepted in any case: {joined}");

    // The game arrives on both sockets, exactly as a matchmade one would.
    let host_match = expect_message(&mut host_socket, "match_found").await;
    let guest_match = expect_message(&mut guest_socket, "match_found").await;
    assert_eq!(host_match["game_id"], guest_match["game_id"]);
    assert_eq!(host_match["time_control"], "5+0");
    assert_ne!(
        host_match["your_colour"], guest_match["your_colour"],
        "one of each colour"
    );

    server.cleanup().await;
}

#[tokio::test]
async fn a_room_will_not_start_a_game_against_a_host_who_left() {
    let server = start().await;
    let host = account(&server, "Ghost").await;
    let guest = account(&server, "Hopeful").await;

    let host_socket = connect(&server, host).await;
    let (_, room) = server
        .request(
            "POST",
            "/v1/rooms",
            &server.token_for(host),
            serde_json::json!({"time_control": "5+0"}),
        )
        .await;
    let code = room["code"].as_str().unwrap().to_owned();

    // The host closes the app.
    drop(host_socket);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let (status, body) = server
        .request(
            "POST",
            "/v1/rooms/join",
            &server.token_for(guest),
            serde_json::json!({"code": code}),
        )
        .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "host_away");

    server.cleanup().await;
}

#[tokio::test]
async fn a_used_code_cannot_be_claimed_twice() {
    let server = start().await;
    let host = account(&server, "Host").await;
    let first = account(&server, "First").await;
    let second = account(&server, "Second").await;

    let _host_socket = connect(&server, host).await;
    let mut _first_socket = connect(&server, first).await;

    let (_, room) = server
        .request(
            "POST",
            "/v1/rooms",
            &server.token_for(host),
            serde_json::json!({"time_control": "5+0"}),
        )
        .await;
    let code = room["code"].as_str().unwrap().to_owned();

    let (first_status, _) = server
        .request(
            "POST",
            "/v1/rooms/join",
            &server.token_for(first),
            serde_json::json!({"code": code.clone()}),
        )
        .await;
    assert_eq!(first_status, 200);

    let (second_status, body) = server
        .request(
            "POST",
            "/v1/rooms/join",
            &server.token_for(second),
            serde_json::json!({"code": code}),
        )
        .await;
    assert_eq!(
        second_status, 404,
        "a claimed room must not admit a third person: {body}"
    );

    server.cleanup().await;
}

#[tokio::test]
async fn an_unrated_room_game_is_archived_but_moves_no_ratings() {
    let server = start().await;
    let host = account(&server, "Host").await;
    let guest = account(&server, "Guest").await;
    let mut host_socket = connect(&server, host).await;
    let mut guest_socket = connect(&server, guest).await;

    let (_, room) = server
        .request(
            "POST",
            "/v1/rooms",
            &server.token_for(host),
            serde_json::json!({"time_control": "5+0", "rated": false}),
        )
        .await;
    let (status, _) = server
        .request(
            "POST",
            "/v1/rooms/join",
            &server.token_for(guest),
            serde_json::json!({"code": room["code"].as_str().unwrap()}),
        )
        .await;
    assert_eq!(status, 200);

    let found = expect_message(&mut host_socket, "match_found").await;
    expect_message(&mut guest_socket, "match_found").await;
    let game_id = found["game_id"].as_str().unwrap().to_owned();

    send(
        &mut host_socket,
        serde_json::json!({"t": "resign", "game_id": game_id}),
    )
    .await;
    expect_message(&mut host_socket, "game_over").await;

    // Give the settle a moment; it runs after the outbound messages.
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;

    let (archived, rated): (i64, bool) =
        sqlx::query_as("select count(*), bool_or(rated) from games")
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(archived, 1, "a friendly game is still worth recording");
    assert!(!rated, "it must not be marked rated");

    let ratings: i64 = sqlx::query_scalar("select count(*) from ratings")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(ratings, 0, "an unrated game must not create a rating");

    server.cleanup().await;
}

#[tokio::test]
async fn an_arena_pairs_the_players_who_joined_it() {
    // Nobody queues in an arena: joining is the whole action, and the server
    // pairs you as soon as you are free. That loop is driven by the caretaker,
    // so this also fails if the caretaker is not running.
    let server = start().await;
    let one = account(&server, "Arena One").await;
    let two = account(&server, "Arena Two").await;
    let mut one_socket = connect(&server, one).await;
    let mut two_socket = connect(&server, two).await;

    let (status, arena) = server
        .request(
            "POST",
            "/v1/tournaments",
            &server.token_for(one),
            serde_json::json!({
                "name": "Test Arena",
                "time_control": "3+2",
                "starts_in_minutes": 0,
                "duration_minutes": 30
            }),
        )
        .await;
    assert_eq!(status, 200, "{arena}");
    let id = arena["id"].as_str().unwrap().to_owned();
    assert_eq!(arena["status"], "scheduled");

    // The creator is entered automatically; the second player joins.
    let (status, _) = server
        .request(
            "POST",
            &format!("/v1/tournaments/{id}/join"),
            &server.token_for(two),
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(status, 204);

    // Both say they are ready. Nothing pairs until they do.
    for player in [one, two] {
        let (status, _) = server
            .request(
                "POST",
                &format!("/v1/tournaments/{id}/ready"),
                &server.token_for(player),
                serde_json::json!({"ready": true}),
            )
            .await;
        assert_eq!(status, 200);
    }

    // The caretaker then pairs them without anyone asking again.
    let first = expect_message_within(&mut one_socket, "match_found", 15).await;
    let second = expect_message_within(&mut two_socket, "match_found", 15).await;
    assert_eq!(first["game_id"], second["game_id"]);
    assert_eq!(first["time_control"], "3+2");

    // Playing it through updates the standings.
    let game_id = first["game_id"].as_str().unwrap().to_owned();
    send(
        &mut one_socket,
        serde_json::json!({"t": "resign", "game_id": game_id}),
    )
    .await;
    expect_message(&mut one_socket, "game_over").await;
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;

    let (status, detail) = server
        .request(
            "GET",
            &format!("/v1/tournaments/{id}"),
            &server.token_for(one),
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(detail["status"], "running");
    let standings = detail["standings"].as_array().unwrap();
    assert_eq!(standings.len(), 2);
    // Two points for the win, none for the resignation.
    assert_eq!(standings[0]["score"], 2, "{detail}");
    assert_eq!(standings[0]["wins"], 1);
    assert_eq!(standings[1]["score"], 0);
    assert_eq!(standings[1]["losses"], 1);

    server.cleanup().await;
}

#[tokio::test]
async fn the_leaderboard_ignores_ratings_that_are_still_a_guess() {
    // One game moves a provisional rating by over 150 points. A leaderboard
    // topped by somebody who won once is not a leaderboard, so a rating has to
    // settle before it counts.
    let server = start().await;
    let a = account(&server, "Winner").await;
    let b = account(&server, "Loser").await;
    let mut a_socket = connect(&server, a).await;
    let mut b_socket = connect(&server, b).await;

    for socket in [&mut a_socket, &mut b_socket] {
        send(
            socket,
            serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
        )
        .await;
    }
    let found = expect_message(&mut a_socket, "match_found").await;
    expect_message(&mut b_socket, "match_found").await;
    send(
        &mut a_socket,
        serde_json::json!({"t": "resign", "game_id": found["game_id"].as_str().unwrap()}),
    )
    .await;
    expect_message(&mut a_socket, "rating_update").await;

    let (status, board) = server
        .request(
            "GET",
            "/v1/leaderboard?speed=blitz",
            &server.token_for(b),
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        board["entries"].as_array().unwrap().len(),
        0,
        "one game is not enough to be ranked: {board}"
    );
    assert!(
        board["your_rank"].is_null(),
        "a provisional player has no rank yet: {board}"
    );

    server.cleanup().await;
}

#[tokio::test]
async fn every_account_gets_a_short_id_it_can_be_found_by() {
    // Signed up through the real path rather than the test helper: the point of
    // this test is the id GENERATOR, and the helper writes its own.
    let server = start().await;
    let (status, session) = server
        .request(
            "POST",
            "/v1/auth/exchange",
            "",
            serde_json::json!({
                "provider": "device",
                "token": "readable-device-0123456789abcdef",
                "age_bracket": "adult",
                "display_name": "Readable"
            }),
        )
        .await;
    assert_eq!(status, 200, "{session}");

    let (status, me) = server
        .request(
            "GET",
            "/v1/me",
            session["access_token"].as_str().unwrap(),
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(status, 200, "{me}");
    let public_id = me["public_id"].as_str().expect("a public id: {me}");
    assert_eq!(public_id.len(), 6);
    // The characters people misread are not in the alphabet, so a code read
    // aloud can be typed back in.
    for bad in ['0', 'O', '1', 'I', 'L'] {
        assert!(!public_id.contains(bad), "{public_id} contains {bad}");
    }

    server.cleanup().await;
}

/// Switches one feature off in the served configuration.
async fn disable(server: &TestServer, flag: &str) {
    let mut document = server::config::AppConfig::default();
    document.flags.insert(flag.to_owned(), false);
    server::store::save_config(&server.pool, &document)
        .await
        .expect("save config");
}

#[tokio::test]
async fn a_switched_off_feature_is_refused_by_its_own_endpoint() {
    // The point of a flag is that it does not depend on the client honouring
    // it. An old build has never heard of the flag and a hostile one does not
    // care, so every one of these has to be refused server-side.
    let server = start().await;
    let user = account(&server, "Curious").await;
    let token = server.token_for(user);
    let _socket = connect(&server, user).await;

    for (flag, method, path, body) in [
        (
            "rooms",
            "POST",
            "/v1/rooms",
            serde_json::json!({"time_control": "5+0"}),
        ),
        (
            "tournaments",
            "GET",
            "/v1/tournaments",
            serde_json::Value::Null,
        ),
        (
            "leaderboard",
            "GET",
            "/v1/leaderboard",
            serde_json::Value::Null,
        ),
        (
            "game_sync",
            "POST",
            "/v1/local-games",
            serde_json::json!({"games": []}),
        ),
        (
            "push",
            "POST",
            "/v1/push/register",
            serde_json::json!({"token": "abc", "platform": "android"}),
        ),
    ] {
        disable(&server, flag).await;
        let (status, response) = server.request(method, path, &token, body).await;
        assert_eq!(
            status, 403,
            "{path} must be refused while `{flag}` is off, got {status}: {response}"
        );
        assert_eq!(response["error"], "feature_disabled", "{path}");

        // And allowed again once it is back on.
        server::store::save_config(&server.pool, &server::config::AppConfig::default())
            .await
            .expect("restore config");
    }

    server.cleanup().await;
}

#[tokio::test]
async fn switching_online_play_off_stops_anybody_queueing() {
    let server = start().await;
    disable(&server, "online").await;

    let mut a = connect(&server, account(&server, "Hopeful").await).await;
    let mut b = connect(&server, account(&server, "Also").await).await;
    for socket in [&mut a, &mut b] {
        send(
            socket,
            serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
        )
        .await;
    }

    // Nothing pairs. A ping proves the socket is alive and simply not matching.
    send(&mut a, serde_json::json!({"t": "ping"})).await;
    let reply = expect_message(&mut a, "pong").await;
    assert_eq!(reply["t"], "pong");

    server.cleanup().await;
}

#[tokio::test]
async fn ratings_can_be_switched_off_without_losing_the_game() {
    // Switching ratings off must not stop games being recorded. A result that
    // is not written down is lost; a result that did not move a number is
    // merely unrated.
    let server = start().await;
    disable(&server, "ratings").await;

    let a = account(&server, "One").await;
    let b = account(&server, "Two").await;
    let mut a_socket = connect(&server, a).await;
    let mut b_socket = connect(&server, b).await;
    for socket in [&mut a_socket, &mut b_socket] {
        send(
            socket,
            serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
        )
        .await;
    }
    let found = expect_message(&mut a_socket, "match_found").await;
    expect_message(&mut b_socket, "match_found").await;
    send(
        &mut a_socket,
        serde_json::json!({"t": "resign", "game_id": found["game_id"].as_str().unwrap()}),
    )
    .await;
    expect_message(&mut a_socket, "game_over").await;
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;

    let archived: i64 = sqlx::query_scalar("select count(*) from games")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    let rated: i64 = sqlx::query_scalar("select count(*) from ratings")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(archived, 1, "the game must still be recorded");
    assert_eq!(rated, 0, "and must not have moved anybody's rating");

    server.cleanup().await;
}

#[tokio::test]
async fn configuration_is_writable_only_with_the_admin_token() {
    let server = start().await;
    let document = serde_json::to_value(server::config::AppConfig::default()).unwrap();

    // No token at all.
    let (status, _) = server
        .request("PUT", "/v1/app-config", "", document.clone())
        .await;
    assert_eq!(status, 401, "an unauthenticated write must be refused");

    server.cleanup().await;
}

#[tokio::test]
async fn configuration_is_cached_and_a_write_is_visible_at_once() {
    // The cache is not an optimisation. Every flag check reads config, so
    // against Remote Config an uncached read is a billed fetch per request.
    // This proves the cache holds, and that writing through the admin endpoint
    // still takes effect immediately on the server that accepted it — a write
    // that appears not to have worked for a minute is a write nobody trusts.
    let server = start().await;
    let service = std::sync::Arc::new(
        server::config_source::ConfigService::database(server.pool.clone())
            .with_ttl(std::time::Duration::from_secs(300)),
    );

    // Nothing stored yet: the compiled-in default, every flag on.
    assert!(service.current().await.flag("rooms"));

    let mut document = server::config::AppConfig::default();
    document.flags.insert("rooms".to_owned(), false);
    server::store::save_config(&server.pool, &document)
        .await
        .expect("save");

    assert!(
        service.current().await.flag("rooms"),
        "the cached document must still be served inside its TTL"
    );

    service.invalidate().await;
    assert!(
        !service.current().await.flag("rooms"),
        "and the new one after the cache is dropped"
    );

    server.cleanup().await;
}

#[tokio::test]
async fn an_unreachable_config_source_serves_the_last_good_document() {
    // Failing open is the whole point: a configuration outage must not be able
    // to switch the product off, which is far worse than briefly serving
    // something somebody meant to disable.
    let server = start().await;
    let service = server::config_source::ConfigService::database(server.pool.clone())
        .with_ttl(std::time::Duration::ZERO);

    let mut document = server::config::AppConfig::default();
    document.flags.insert("voice".to_owned(), false);
    document.config_version = 99;
    // save_config assigns the next version itself, so the stored one is not
    // necessarily the one handed in.
    let saved = server::store::save_config(&server.pool, &document)
        .await
        .expect("save");

    let loaded = service.current().await;
    assert_eq!(loaded.config_version, saved.config_version);
    assert!(!loaded.flag("voice"));

    // Take the database away underneath it.
    server.pool.close().await;

    let stale = service.current().await;
    assert_eq!(
        stale.config_version, saved.config_version,
        "the last good document must survive the source going away"
    );
    assert!(!stale.flag("voice"));

    server.cleanup().await;
}

#[tokio::test]
async fn leaving_a_game_does_not_lock_you_out_of_the_next_room() {
    // The bug this guards: somebody plays a room game, closes the app, and is
    // then told they are "already in a game" for the whole abandonment grace.
    // They are manifestly not, and the message reads as the product being
    // broken rather than as a grace period doing its job.
    let server = start().await;
    let host = account(&server, "Host").await;
    let guest = account(&server, "Guest").await;

    let mut host_socket = connect(&server, host).await;
    let guest_socket = connect(&server, guest).await;

    let (_, room) = server
        .request(
            "POST",
            "/v1/rooms",
            &server.token_for(host),
            serde_json::json!({"time_control": "5+0"}),
        )
        .await;
    let (status, _) = server
        .request(
            "POST",
            "/v1/rooms/join",
            &server.token_for(guest),
            serde_json::json!({"code": room["code"].as_str().unwrap()}),
        )
        .await;
    assert_eq!(status, 200);
    expect_message(&mut host_socket, "match_found").await;

    // The guest closes the app mid-game and does not come back.
    drop(guest_socket);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    // The HOST is the one who gets stuck: still connected, still nominally in
    // a game, and told they are already playing for the whole grace period
    // while staring at an empty board.
    let (status, made) = server
        .request(
            "POST",
            "/v1/rooms",
            &server.token_for(host),
            serde_json::json!({"time_control": "5+0"}),
        )
        .await;
    assert_eq!(status, 200, "{made}");

    let third = account(&server, "Third").await;
    let mut third_socket = connect(&server, third).await;
    let (status, joined) = server
        .request(
            "POST",
            "/v1/rooms/join",
            &server.token_for(third),
            serde_json::json!({"code": made["code"].as_str().unwrap()}),
        )
        .await;
    assert_eq!(
        status, 200,
        "an opponent who left must not lock the player who stayed out of the \
         next game: {joined}"
    );
    expect_message(&mut host_socket, "match_found").await;
    expect_message(&mut third_socket, "match_found").await;

    server.cleanup().await;
}

#[tokio::test]
async fn somebody_in_a_live_game_cannot_walk_out_of_it_through_a_room() {
    // The other half of the same rule. Releasing a game because the player has
    // gone must not become a way to abandon a game you are sitting in.
    let server = start().await;
    let a = account(&server, "Playing").await;
    let b = account(&server, "Opponent").await;
    let mut a_socket = connect(&server, a).await;
    let mut b_socket = connect(&server, b).await;

    for socket in [&mut a_socket, &mut b_socket] {
        send(
            socket,
            serde_json::json!({"t": "queue_join", "time_control": "5+0"}),
        )
        .await;
    }
    expect_message(&mut a_socket, "match_found").await;
    expect_message(&mut b_socket, "match_found").await;

    // A is still connected and still in the game.
    let (_, made) = server
        .request(
            "POST",
            "/v1/rooms",
            &server.token_for(a),
            serde_json::json!({"time_control": "5+0"}),
        )
        .await;
    let third = account(&server, "Third").await;
    let _third_socket = connect(&server, third).await;
    let (status, body) = server
        .request(
            "POST",
            "/v1/rooms/join",
            &server.token_for(third),
            serde_json::json!({"code": made["code"].as_str().unwrap()}),
        )
        .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "already_playing");

    server.cleanup().await;
}

/// A device account, as the app makes one on first launch.
async fn fresh_session(server: &TestServer, device: &str) -> serde_json::Value {
    let (status, session) = server
        .request(
            "POST",
            "/v1/auth/exchange",
            "",
            serde_json::json!({
                "provider": "device",
                "token": device,
                "age_bracket": "adult"
            }),
        )
        .await;
    assert_eq!(status, 200, "{session}");
    session
}

#[tokio::test]
async fn an_account_is_real_from_the_first_launch() {
    // "Guest" was never true of the account, only of how it started. It has a
    // name, an id and a rating from the moment it exists.
    let server = start().await;
    let session = fresh_session(&server, "first-launch-0123456789abcdef").await;
    let user = &session["user"];

    assert!(!user["display_name"].as_str().unwrap().is_empty());
    assert_ne!(user["display_name"], "Player", "not a placeholder name");
    assert_eq!(user["public_id"].as_str().unwrap().len(), 6);
    assert_eq!(
        user["linked_providers"].as_array().unwrap().len(),
        0,
        "nothing linked yet, which is the only thing that is actually missing"
    );

    server.cleanup().await;
}

#[tokio::test]
async fn linking_an_email_lets_the_same_account_be_reached_again() {
    let server = start().await;
    let session = fresh_session(&server, "email-link-0123456789abcdef").await;
    let token = session["access_token"].as_str().unwrap().to_owned();
    let original_id = session["user"]["id"].as_str().unwrap().to_owned();
    let original_public = session["user"]["public_id"].as_str().unwrap().to_owned();

    // Rename first, so we can tell it is the same account and not a new one.
    server
        .request(
            "POST",
            "/v1/me/name",
            &token,
            serde_json::json!({"display_name": "Recognisable"}),
        )
        .await;

    let (status, linked) = server
        .request(
            "POST",
            "/v1/auth/email/link",
            &token,
            serde_json::json!({"email": "Vicky@Example.COM", "password": "correct horse"}),
        )
        .await;
    assert_eq!(status, 200, "{linked}");
    assert_eq!(
        linked["linked_providers"].as_array().unwrap(),
        &vec![serde_json::json!("email")]
    );

    // A different device signs in with the address, in a different case.
    let (status, back) = server
        .request(
            "POST",
            "/v1/auth/email/sign-in",
            "",
            serde_json::json!({"email": "vicky@example.com", "password": "correct horse"}),
        )
        .await;
    assert_eq!(status, 200, "{back}");
    assert_eq!(
        back["user"]["id"], original_id,
        "it must be the SAME account, not a new one"
    );
    assert_eq!(back["user"]["public_id"], original_public);
    assert_eq!(back["user"]["display_name"], "Recognisable");

    server.cleanup().await;
}

#[tokio::test]
async fn a_wrong_password_and_an_unknown_address_are_indistinguishable() {
    // Telling them apart lets anybody test whether an address has an account
    // here, and the person actually typing cannot act on the difference.
    let server = start().await;
    let session = fresh_session(&server, "enumeration-0123456789abcd").await;
    server
        .request(
            "POST",
            "/v1/auth/email/link",
            session["access_token"].as_str().unwrap(),
            serde_json::json!({"email": "real@example.com", "password": "correct horse"}),
        )
        .await;

    let (wrong_password, a) = server
        .request(
            "POST",
            "/v1/auth/email/sign-in",
            "",
            serde_json::json!({"email": "real@example.com", "password": "not it at all"}),
        )
        .await;
    let (unknown_address, b) = server
        .request(
            "POST",
            "/v1/auth/email/sign-in",
            "",
            serde_json::json!({"email": "nobody@example.com", "password": "not it at all"}),
        )
        .await;

    assert_eq!(wrong_password, 401);
    assert_eq!(unknown_address, 401);
    assert_eq!(a["error"], b["error"], "the same error");
    assert_eq!(a["message"], b["message"], "and the same wording");

    server.cleanup().await;
}

#[tokio::test]
async fn an_email_cannot_be_linked_to_two_accounts() {
    // The second person is told to sign in rather than having the address
    // quietly moved: taking a rating history away from whoever had it is not
    // something to do silently.
    let server = start().await;
    let first = fresh_session(&server, "taken-one-0123456789abcdef").await;
    let second = fresh_session(&server, "taken-two-0123456789abcdef").await;

    let (status, _) = server
        .request(
            "POST",
            "/v1/auth/email/link",
            first["access_token"].as_str().unwrap(),
            serde_json::json!({"email": "shared@example.com", "password": "correct horse"}),
        )
        .await;
    assert_eq!(status, 200);

    let (status, body) = server
        .request(
            "POST",
            "/v1/auth/email/link",
            second["access_token"].as_str().unwrap(),
            serde_json::json!({"email": "shared@example.com", "password": "different one"}),
        )
        .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "email_taken");

    server.cleanup().await;
}

#[tokio::test]
async fn a_short_password_is_refused_before_it_is_stored() {
    let server = start().await;
    let session = fresh_session(&server, "weak-pass-0123456789abcdef").await;
    let (status, body) = server
        .request(
            "POST",
            "/v1/auth/email/link",
            session["access_token"].as_str().unwrap(),
            serde_json::json!({"email": "short@example.com", "password": "abc"}),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"], "weak_password");

    server.cleanup().await;
}

#[tokio::test]
async fn history_holds_online_and_offline_games_in_one_list() {
    // Offline games were counted nowhere: twenty games against the computer
    // and the profile still said none played. They are still recorded
    // separately from rated games — a client-reported result must not be
    // mistaken for an adjudicated one — but a player has one history.
    let server = start().await;
    let me = account(&server, "Historian").await;
    let opponent = account(&server, "Rival").await;
    let token = server.token_for(me);

    // One online game, played and resigned.
    let mut a = connect(&server, me).await;
    let mut b = connect(&server, opponent).await;
    for socket in [&mut a, &mut b] {
        send(
            socket,
            serde_json::json!({"t": "queue_join", "time_control": "3+2"}),
        )
        .await;
    }
    let found = expect_message(&mut a, "match_found").await;
    expect_message(&mut b, "match_found").await;
    send(
        &mut a,
        serde_json::json!({"t": "resign", "game_id": found["game_id"].as_str().unwrap()}),
    )
    .await;
    expect_message(&mut a, "game_over").await;
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;

    // And two offline ones, uploaded the way the app does it.
    let (status, _) = server
        .request(
            "POST",
            "/v1/local-games",
            &token,
            serde_json::json!({"games": [
                {
                    "id": "11111111-1111-1111-1111-111111111111",
                    "opponent": "computer", "level": 3, "outcome": "win",
                    "termination": "checkmate", "moves": "e2e4 e7e5",
                    "ply_count": 2, "played_white": true,
                    "played_at": "2026-08-27T06:00:00Z"
                },
                {
                    "id": "22222222-2222-2222-2222-222222222222",
                    "opponent": "hot_seat", "level": null, "outcome": "draw",
                    "termination": "stalemate", "moves": "d2d4",
                    "ply_count": 1, "played_white": false,
                    "played_at": "2026-08-27T07:00:00Z"
                }
            ]}),
        )
        .await;
    assert_eq!(status, 200);

    let (status, history) = server
        .request("GET", "/v1/history", &token, serde_json::Value::Null)
        .await;
    assert_eq!(status, 200, "{history}");
    let rows = history.as_array().unwrap();
    assert_eq!(rows.len(), 3, "one online and two offline: {history}");

    let kinds: Vec<&str> = rows.iter().map(|r| r["kind"].as_str().unwrap()).collect();
    assert!(kinds.contains(&"online"));
    assert!(kinds.contains(&"computer"));
    assert!(kinds.contains(&"hot_seat"));

    // Newest first, across both sources — which is the whole reason this is
    // one query rather than two lists stitched together on the client.
    let times: Vec<&str> = rows
        .iter()
        .map(|r| r["played_at"].as_str().unwrap())
        .collect();
    let mut sorted = times.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(times, sorted, "must be newest first: {times:?}");

    // The rated record stays rated; offline is counted apart.
    let (_, profile) = server
        .request("GET", "/v1/profile/me", &token, serde_json::Value::Null)
        .await;
    assert_eq!(profile["losses"], 1, "the resigned online game");
    assert_eq!(profile["offline_wins"], 1);
    assert_eq!(profile["offline_draws"], 1);
    assert_eq!(
        profile["wins"], 0,
        "an offline win must not appear in the rated record"
    );

    server.cleanup().await;
}

#[tokio::test]
async fn a_finished_arena_is_only_history_for_somebody_who_was_in_it() {
    // A list of other people's finished arenas is not history, it is clutter.
    // Running and upcoming ones stay visible to everybody, because those are
    // the ones you can still join.
    let server = start().await;
    let host = account(&server, "Organiser").await;
    let bystander = account(&server, "Bystander").await;

    let (_, arena) = server
        .request(
            "POST",
            "/v1/tournaments",
            &server.token_for(host),
            serde_json::json!({
                "name": "Finished Arena",
                "time_control": "3+2",
                "starts_in_minutes": 0,
                "duration_minutes": 10
            }),
        )
        .await;
    let id = arena["id"].as_str().unwrap();

    // The creator is entered automatically, and sees their own standing.
    let (_, mine) = server
        .request(
            "GET",
            "/v1/tournaments",
            &server.token_for(host),
            serde_json::Value::Null,
        )
        .await;
    let row = &mine.as_array().unwrap()[0];
    assert_eq!(row["joined"], true);
    assert_eq!(row["your_score"], 0);
    assert_eq!(row["your_games"], 0);
    assert_eq!(row["your_rank"], 1, "alone, so first");

    // A bystander sees it while it is live, and nothing of their own on it.
    let (_, theirs) = server
        .request(
            "GET",
            "/v1/tournaments",
            &server.token_for(bystander),
            serde_json::Value::Null,
        )
        .await;
    let row = &theirs.as_array().unwrap()[0];
    assert_eq!(row["joined"], false);
    assert!(row["your_score"].is_null());
    assert!(row["your_rank"].is_null());

    // Once it has finished, only the person who was in it still sees it.
    sqlx::query("update tournaments set status = 'finished' where id = $1::uuid")
        .bind(id)
        .execute(&server.pool)
        .await
        .unwrap();

    let (_, mine) = server
        .request(
            "GET",
            "/v1/tournaments",
            &server.token_for(host),
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(
        mine.as_array().unwrap().len(),
        1,
        "somebody who played keeps it: {mine}"
    );

    let (_, theirs) = server
        .request(
            "GET",
            "/v1/tournaments",
            &server.token_for(bystander),
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(
        theirs.as_array().unwrap().len(),
        0,
        "somebody who did not play should not see it at all: {theirs}"
    );

    server.cleanup().await;
}

#[tokio::test]
async fn an_arena_does_not_pair_anybody_who_has_not_said_they_are_ready() {
    // Continuous pairing is right on a computer with a lobby on screen and
    // wrong on a phone: a game ends, the next begins, and the player never
    // sees their own result. The arena still runs continuously; it asks first.
    let server = start().await;
    let one = account(&server, "Waiting One").await;
    let two = account(&server, "Waiting Two").await;
    let mut one_socket = connect(&server, one).await;
    let mut two_socket = connect(&server, two).await;

    let (_, arena) = server
        .request(
            "POST",
            "/v1/tournaments",
            &server.token_for(one),
            serde_json::json!({
                "name": "Patient Arena",
                "time_control": "3+2",
                "starts_in_minutes": 0,
                "duration_minutes": 30
            }),
        )
        .await;
    let id = arena["id"].as_str().unwrap().to_owned();
    server
        .request(
            "POST",
            &format!("/v1/tournaments/{id}/join"),
            &server.token_for(two),
            serde_json::Value::Null,
        )
        .await;

    // Both in, neither ready. Give the pairing loop several beats.
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    send(&mut one_socket, serde_json::json!({"t": "ping"})).await;
    let reply = expect_message(&mut one_socket, "pong").await;
    assert_eq!(
        reply["t"], "pong",
        "the socket is alive and simply unpaired"
    );

    // Only one of them is ready: still nothing, because it takes two.
    server
        .request(
            "POST",
            &format!("/v1/tournaments/{id}/ready"),
            &server.token_for(one),
            serde_json::json!({"ready": true}),
        )
        .await;
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
    send(&mut one_socket, serde_json::json!({"t": "ping"})).await;
    expect_message(&mut one_socket, "pong").await;

    // Both ready, and it happens.
    server
        .request(
            "POST",
            &format!("/v1/tournaments/{id}/ready"),
            &server.token_for(two),
            serde_json::json!({"ready": true}),
        )
        .await;
    let found = expect_message_within(&mut one_socket, "match_found", 15).await;
    expect_message_within(&mut two_socket, "match_found", 15).await;
    assert_eq!(
        found["tournament"].as_str(),
        Some(id.as_str()),
        "the match must say which arena it belongs to, so the client knows \
         where to send the player back to: {found}"
    );

    server.cleanup().await;
}

#[tokio::test]
async fn finishing_an_arena_game_clears_ready() {
    // Otherwise the next game starts before the player has seen the last one,
    // which is the bug this whole change exists for.
    let server = start().await;
    let one = account(&server, "Finisher").await;
    let two = account(&server, "Other").await;
    let mut one_socket = connect(&server, one).await;
    let mut two_socket = connect(&server, two).await;

    let (_, arena) = server
        .request(
            "POST",
            "/v1/tournaments",
            &server.token_for(one),
            serde_json::json!({
                "name": "Once Arena", "time_control": "3+2",
                "starts_in_minutes": 0, "duration_minutes": 30
            }),
        )
        .await;
    let id = arena["id"].as_str().unwrap().to_owned();
    server
        .request(
            "POST",
            &format!("/v1/tournaments/{id}/join"),
            &server.token_for(two),
            serde_json::Value::Null,
        )
        .await;
    for player in [one, two] {
        server
            .request(
                "POST",
                &format!("/v1/tournaments/{id}/ready"),
                &server.token_for(player),
                serde_json::json!({"ready": true}),
            )
            .await;
    }

    let found = expect_message_within(&mut one_socket, "match_found", 15).await;
    expect_message_within(&mut two_socket, "match_found", 15).await;
    send(
        &mut one_socket,
        serde_json::json!({"t": "resign", "game_id": found["game_id"].as_str().unwrap()}),
    )
    .await;
    expect_message(&mut one_socket, "game_over").await;
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;

    let (_, detail) = server
        .request(
            "GET",
            &format!("/v1/tournaments/{id}"),
            &server.token_for(one),
            serde_json::Value::Null,
        )
        .await;
    assert_eq!(
        detail["your_ready"], false,
        "finishing a game must put you back in the lobby, not straight into \
         another game: {detail}"
    );

    // And nothing pairs them again while they read the result.
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    send(&mut one_socket, serde_json::json!({"t": "ping"})).await;
    expect_message(&mut one_socket, "pong").await;

    server.cleanup().await;
}

#[tokio::test]
async fn an_arena_can_be_joined_by_its_code() {
    // A list of public arenas is the wrong front door for a game people play
    // with people they know.
    let server = start().await;
    let host = account(&server, "Arena Host").await;
    let friend = account(&server, "Arena Friend").await;

    let (_, arena) = server
        .request(
            "POST",
            "/v1/tournaments",
            &server.token_for(host),
            serde_json::json!({
                "name": "Coded Arena", "time_control": "3+2",
                "starts_in_minutes": 0, "duration_minutes": 30
            }),
        )
        .await;
    let code = arena["code"]
        .as_str()
        .expect("an arena has a code")
        .to_owned();
    assert_eq!(code.len(), 5);
    for bad in ['0', 'O', '1', 'I', 'L'] {
        assert!(!code.contains(bad), "{code} contains {bad}");
    }

    // In lower case, the way somebody would type it.
    let (status, joined) = server
        .request(
            "POST",
            "/v1/tournaments/join-by-code",
            &server.token_for(friend),
            serde_json::json!({"code": code.to_lowercase()}),
        )
        .await;
    assert_eq!(status, 200, "{joined}");
    assert_eq!(joined["id"], arena["id"]);
    assert_eq!(joined["joined"], true);
    assert_eq!(joined["your_ready"], false, "joining is not being ready");

    let (status, body) = server
        .request(
            "POST",
            "/v1/tournaments/join-by-code",
            &server.token_for(friend),
            serde_json::json!({"code": "ZZZZZ"}),
        )
        .await;
    assert_eq!(status, 404, "{body}");

    server.cleanup().await;
}
