//! Carrom over real sockets on a fresh database: sign in over HTTP, queue or
//! use a room, play a shot, finish, get paid.
//!
//!     docker compose -f infra/docker-compose.yml up -d postgres

use std::time::Duration;

use carrom_core::wire::{ClientMsg, EndReason, ServerMsg, close_code};
use carrom_core::{Mode, ShotInput, apply_shot, state_hash};
use futures_util::{SinkExt, StreamExt};
use server::carrom::{CarromState, db};
use sqlx::{Connection, Executor, PgConnection, PgPool};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

const ADMIN_URL: &str = "postgres://chessmate:chessmate@localhost:5432/chessmate";

struct Server {
    base: String,
    pool: PgPool,
    db_name: String,
}

impl Server {
    async fn start() -> Self {
        let db_name = format!("carrom_ws_{}", Uuid::new_v4().simple());
        let url = ADMIN_URL.rsplit_once('/').unwrap().0.to_owned() + "/" + &db_name;
        db::ensure_database(&url)
            .await
            .expect("create carrom test database");
        let pool = PgPool::connect(&url).await.expect("connect");
        db::migrate(&pool).await.expect("migrate");

        let state = CarromState::new(pool.clone(), b"carrom-ws-test", Duration::ZERO);
        server::carrom::live::spawn_caretaker(state.clone());
        let app = axum::Router::new().nest("/carrom/v1", server::carrom::api::router(state));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            base,
            pool,
            db_name,
        }
    }

    async fn post(
        &self,
        path: &str,
        token: Option<&str>,
        body: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        let mut request = reqwest::Client::new()
            .post(format!("http://{}/carrom/v1{path}", self.base))
            .json(&body);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.expect("request");
        let status = response.status().as_u16();
        (
            status,
            response.json().await.unwrap_or(serde_json::Value::Null),
        )
    }

    async fn get(&self, path: &str, token: &str) -> (u16, serde_json::Value) {
        let response = reqwest::Client::new()
            .get(format!("http://{}/carrom/v1{path}", self.base))
            .bearer_auth(token)
            .send()
            .await
            .expect("request");
        let status = response.status().as_u16();
        (
            status,
            response.json().await.unwrap_or(serde_json::Value::Null),
        )
    }

    /// A new guest's access token.
    async fn guest(&self, name: &str) -> String {
        let (status, body) = self
            .post(
                "/auth/exchange",
                None,
                serde_json::json!({
                    "provider": "device",
                    "token": format!("carrom-ws-{}", Uuid::new_v4().simple()),
                    "age_bracket": "adult",
                    "display_name": name,
                }),
            )
            .await;
        assert_eq!(status, 200, "guest sign-in: {body}");
        body["access_token"].as_str().unwrap().to_owned()
    }

    async fn socket(&self, token: &str) -> Socket {
        let (ws, _) = tokio_tungstenite::connect_async(format!(
            "ws://{}/carrom/v1/ws?token={token}",
            self.base
        ))
        .await
        .expect("socket upgrade");
        Socket(ws)
    }

    async fn stop(self) {
        self.pool.close().await;
        let drop: &'static str = Box::leak(
            format!(r#"drop database if exists "{}" with (force)"#, self.db_name).into_boxed_str(),
        );
        if let Ok(mut admin) = PgConnection::connect(ADMIN_URL).await {
            let _ = admin.execute(drop).await;
        }
    }
}

struct Socket(
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
);

impl Socket {
    async fn send(&mut self, msg: &ClientMsg) {
        self.0
            .send(Message::Text(serde_json::to_string(msg).unwrap().into()))
            .await
            .expect("send");
    }

    /// The next server message matching `want`, skipping the rest.
    async fn until(&mut self, what: &str, want: impl Fn(&ServerMsg) -> bool) -> ServerMsg {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let frame = tokio::time::timeout_at(deadline, self.0.next())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
                .unwrap_or_else(|| panic!("socket ended waiting for {what}"))
                .expect("frame");
            if let Message::Text(text) = frame {
                let msg: ServerMsg =
                    serde_json::from_str(&text).expect("server speaks carrom_core::wire");
                if want(&msg) {
                    return msg;
                }
            }
        }
    }

    async fn close_code(&mut self) -> Option<u16> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while let Ok(Some(frame)) = tokio::time::timeout_at(deadline, self.0.next()).await {
            if let Ok(Message::Close(frame)) = frame {
                return frame.map(|f| u16::from(f.code));
            }
        }
        None
    }
}

const BREAK: ShotInput = ShotInput {
    place: 0,
    dir_x: 0,
    dir_y: 1000,
    power: 1000,
};

#[tokio::test]
async fn two_players_queue_play_a_shot_and_the_winner_is_paid() {
    let server = Server::start().await;
    let (a, b) = (server.guest("Ada").await, server.guest("Bo").await);
    let (mut sa, mut sb) = (server.socket(&a).await, server.socket(&b).await);

    let queue = ClientMsg::QueueJoin {
        mode: Mode::Freestyle,
        players: 2,
    };
    sa.send(&queue).await;
    // The first to queue is seated first, so wait for the queue to hold it.
    tokio::time::sleep(Duration::from_millis(100)).await;
    sb.send(&queue).await;

    let ServerMsg::MatchFound {
        you,
        state: opening,
        players,
        ..
    } = sa
        .until("match_found", |m| matches!(m, ServerMsg::MatchFound { .. }))
        .await
    else {
        unreachable!()
    };
    assert_eq!(you, 0, "first in the queue shoots first");
    assert_eq!(players[1].name, "Bo", "the opponent is introduced by name");
    sb.until("match_found", |m| {
        matches!(m, ServerMsg::MatchFound { you: 1, .. })
    })
    .await;
    let turn = sa
        .until("turn", |m| matches!(m, ServerMsg::Turn { .. }))
        .await;
    assert!(
        matches!(turn, ServerMsg::Turn { turn: 0, player: 0, remaining_ms } if remaining_ms > 15_000),
        "the first turn is announced with its clock: {turn:?}"
    );

    sa.send(&ClientMsg::Shoot {
        turn: 0,
        shot: BREAK,
    })
    .await;
    let result = sb
        .until("shot_result", |m| matches!(m, ServerMsg::ShotResult { .. }))
        .await;
    let ServerMsg::ShotResult { state, hash, .. } = &result else {
        unreachable!()
    };
    let mut replay = opening.clone();
    apply_shot(&mut replay, &BREAK, |_, _| {}).unwrap();
    assert_eq!(
        *state, replay,
        "the opponent's copy is what the rules produce from the opening"
    );
    assert_eq!(
        *hash,
        state_hash(&replay),
        "and its hash lets a client check its own replay"
    );

    let first = sa
        .until("shot_result", |m| matches!(m, ServerMsg::ShotResult { .. }))
        .await;
    sa.send(&ClientMsg::Shoot {
        turn: 0,
        shot: BREAK,
    })
    .await;
    let again = sa
        .until("repeated shot_result", |m| {
            matches!(m, ServerMsg::ShotResult { .. })
        })
        .await;
    assert_eq!(
        again, first,
        "a duplicate shoot is answered with the stored result, not a second shot"
    );

    sb.send(&ClientMsg::Resign).await;
    let over = sa
        .until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
        .await;
    let ServerMsg::GameOver {
        winners,
        reason,
        rewards,
        ..
    } = over
    else {
        unreachable!()
    };
    assert_eq!((winners, reason), (vec![0], EndReason::Resigned));
    assert_eq!(
        rewards.map(|r| r.coins),
        Some(50),
        "the winner's game_over carries the win coins"
    );
    let wallet = sa
        .until("wallet_update", |m| {
            matches!(m, ServerMsg::WalletUpdate { .. })
        })
        .await;
    // The win also levels the player up and reaches a division, which pay
    // too; what the socket reports must be what the ledger holds.
    let (_, ledger) = server.get("/wallet", &a).await;
    assert_eq!(
        wallet,
        ServerMsg::WalletUpdate {
            coins: ledger["coins"].as_i64().unwrap(),
            room_cards: ledger["room_cards"].as_i64().unwrap(),
        },
        "and the balance follows, from the ledger"
    );
    assert!(
        ledger["coins"].as_i64().unwrap() >= 50,
        "the win coins are in it: {ledger}"
    );
    let loser = sb
        .until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
        .await;
    assert!(
        matches!(loser, ServerMsg::GameOver { rewards: None, .. }),
        "the resigner is told, unpaid"
    );

    let (recorded,): (i64,) = sqlx::query_as("select count(*) from matches")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(recorded, 1, "the finished match is archived once");
    server.stop().await;
}

#[tokio::test]
async fn a_room_charges_one_card_at_its_first_start_and_deals_both_players() {
    let server = Server::start().await;
    let (host, guest) = (server.guest("Host").await, server.guest("Guest").await);
    let (status, _) = server
        .post("/daily/claim", Some(&host), serde_json::json!({}))
        .await;
    assert_eq!(status, 200, "the daily bonus is the host's room card");
    let mut sh = server.socket(&host).await;
    let mut sg = server.socket(&guest).await;

    let (status, room) = server
        .post(
            "/rooms",
            Some(&host),
            serde_json::json!({"seats": 2, "mode": "classic"}),
        )
        .await;
    assert_eq!(status, 200, "create room: {room}");
    let code = room["code"].as_str().unwrap().to_owned();
    let room_id = room["room_id"].as_str().unwrap().to_owned();
    let (status, joined) = server
        .post(
            "/rooms/join",
            Some(&guest),
            serde_json::json!({"code": code}),
        )
        .await;
    assert_eq!(status, 200, "join room: {joined}");

    let update = sh
        .until("full room_update", |m| {
            matches!(m, ServerMsg::RoomUpdate { seats, .. } if seats.iter().all(|s| s.player.is_some()))
        })
        .await;
    let ServerMsg::RoomUpdate {
        host: host_seat, ..
    } = update
    else {
        unreachable!()
    };
    assert_eq!(host_seat, 0);

    sh.send(&ClientMsg::RoomStart { room_id }).await;
    let found = sg
        .until("match_found", |m| matches!(m, ServerMsg::MatchFound { .. }))
        .await;
    assert!(
        matches!(&found, ServerMsg::MatchFound { room_code: Some(c), .. } if *c == code),
        "a room's match carries its code: {found:?}"
    );
    let wallet = sh
        .until("wallet_update", |m| {
            matches!(m, ServerMsg::WalletUpdate { .. })
        })
        .await;
    assert!(
        matches!(wallet, ServerMsg::WalletUpdate { room_cards: 0, .. }),
        "starting the room spent the host's one card: {wallet:?}"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_second_socket_for_the_same_account_closes_the_first_with_4005() {
    let server = Server::start().await;
    let token = server.guest("Twice").await;
    let mut first = server.socket(&token).await;
    first.send(&ClientMsg::Ping).await;
    first.until("pong", |m| *m == ServerMsg::Pong).await;

    let mut second = server.socket(&token).await;
    assert_eq!(
        first.close_code().await,
        Some(close_code::REPLACED),
        "the old socket is told it was replaced, not merely dropped"
    );
    second.send(&ClientMsg::Ping).await;
    second
        .until("pong on the new socket", |m| *m == ServerMsg::Pong)
        .await;
    server.stop().await;
}

#[tokio::test]
async fn a_token_for_another_app_cannot_open_the_carrom_socket() {
    let server = Server::start().await;
    let chess = server::auth::jwt::Jwt::new(b"carrom-ws-test")
        .issue_access(
            Uuid::new_v4(),
            server::auth::jwt::AgeBracket::Adult,
            true,
            chrono::Utc::now(),
        )
        .unwrap();
    let mut socket = server.socket(&chess).await;
    assert_eq!(
        socket.close_code().await,
        Some(close_code::SESSION_EXPIRED),
        "a chess session, even under the same secret, is refused"
    );
    server.stop().await;
}

#[tokio::test]
async fn an_outdated_build_is_told_to_update_by_close_code_not_a_failed_handshake() {
    let server = Server::start().await;
    let token = server.guest("Old build").await;
    let (ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://{}/carrom/v1/ws?token={token}&platform=android&build=0",
        server.base
    ))
    .await
    .expect("the upgrade must succeed so the client can read the close code");
    let mut socket = Socket(ws);
    assert_eq!(
        socket.close_code().await,
        Some(close_code::UPDATE_REQUIRED),
        "a build below the floor gets 4001, which the client turns into an update prompt"
    );
    server.stop().await;
}
