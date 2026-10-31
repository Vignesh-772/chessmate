//! Carrom over real sockets on a fresh database: sign in over HTTP, queue or
//! use a room, play a shot, finish, get paid.
//!
//!     docker compose -f infra/docker-compose.yml up -d postgres

use std::time::Duration;

use carrom_core::params::{PARAMS, RULES_VERSION};
use carrom_core::rules::{GameState, ShotOutcome};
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
    state: CarromState,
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
        let app =
            axum::Router::new().nest("/carrom/v1", server::carrom::api::router(state.clone()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            base,
            pool,
            db_name,
            state,
        }
    }

    /// What a deploy does to the hub: every lobby, match and count it held
    /// is gone. The database is untouched.
    async fn restart_hub(&self) {
        *self.state.live.hub.lock().await = server::carrom::hub::CarromHub::default();
    }

    /// A POST from an app on the newest rules, as every test plays unless it
    /// says otherwise.
    async fn post(
        &self,
        path: &str,
        token: Option<&str>,
        body: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        self.post_on(path, token, body, Some(RULES_VERSION)).await
    }

    /// A POST from an app on rules version `rules` (`None`: a build from
    /// before versions, which sends none).
    async fn post_on(
        &self,
        path: &str,
        token: Option<&str>,
        body: serde_json::Value,
        rules: Option<u32>,
    ) -> (u16, serde_json::Value) {
        let mut request = reqwest::Client::new()
            .post(format!("http://{}/carrom/v1{path}", self.base))
            .json(&body);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(rules) = rules {
            request = request.header("x-client-rules", rules.to_string());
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

    /// A socket from an app on the newest rules.
    async fn socket(&self, token: &str) -> Socket {
        self.socket_on(token, Some(RULES_VERSION)).await
    }

    /// A socket from an app on rules version `rules` (`None`: a build from
    /// before versions, which names none).
    async fn socket_on(&self, token: &str, rules: Option<u32>) -> Socket {
        let rules = rules.map(|r| format!("&rules={r}")).unwrap_or_default();
        let (ws, _) = tokio_tungstenite::connect_async(format!(
            "ws://{}/carrom/v1/ws?token={token}{rules}",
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
        self.close_frame().await.map(|(code, _)| code)
    }

    /// The close frame's code and reason.
    async fn close_frame(&mut self) -> Option<(u16, String)> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while let Ok(Some(frame)) = tokio::time::timeout_at(deadline, self.0.next()).await {
            if let Ok(Message::Close(frame)) = frame {
                return frame.map(|f| (u16::from(f.code), f.reason.to_string()));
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

/// A soft strike straight up the board from the first free spot on the
/// baseline of whoever is on turn.
fn soft_shot(state: &GameState) -> ShotInput {
    (0..=8i64)
        .flat_map(|k| [k, -k])
        .map(|k| ShotInput {
            place: PARAMS.baseline_half * k / 8,
            dir_x: 0,
            dir_y: 1000,
            power: 150,
        })
        .find(|shot| state.validate(shot).is_ok())
        .expect("some spot on the baseline is free")
}

/// Plays soft strikes, each by whoever is on turn, from `state` until
/// `seat` has taken `strikes` of them, so that leaving afterwards is a
/// resignation and not a quit. `sockets` are in seat order. Returns the
/// state after, and each strike's outcome.
async fn strike_until(
    sockets: &mut [&mut Socket],
    mut state: GameState,
    seat: u8,
    strikes: u32,
) -> (GameState, Vec<ShotOutcome>) {
    let mut taken = vec![0u32; sockets.len()];
    let mut outcomes = Vec::new();
    while taken[usize::from(seat)] < strikes {
        let (shooter, turn) = (state.turn, state.shot_number);
        let socket = &mut sockets[usize::from(shooter)];
        socket
            .send(&ClientMsg::Shoot {
                turn,
                shot: soft_shot(&state),
            })
            .await;
        let ServerMsg::ShotResult {
            state: next,
            outcome,
            ..
        } = socket
            .until(
                "the strike's shot_result",
                |m| matches!(m, ServerMsg::ShotResult { turn: t, .. } if *t == turn),
            )
            .await
        else {
            unreachable!()
        };
        state = next;
        outcomes.push(outcome);
        taken[usize::from(shooter)] += 1;
    }
    (state, outcomes)
}

/// Coins a Freestyle strike kept for its shooter: any coin, unless the
/// strike fouled or the rules put it back.
fn kept(outcome: &ShotOutcome) -> u32 {
    if outcome.foul {
        return 0;
    }
    outcome
        .pocketed
        .iter()
        .filter(|&&id| (1..=18).contains(&id) && !outcome.returned.contains(&id))
        .count() as u32
}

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

    // Bo plays three strikes, so resigning is losing a game, not quitting one.
    strike_until(&mut [&mut sa, &mut sb], replay, 1, 3).await;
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

    sh.send(&ClientMsg::RoomStart {
        room_id,
        mode: None,
    })
    .await;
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
async fn a_room_game_after_a_server_restart_is_charged_its_own_card() {
    let server = Server::start().await;
    let (host, guest) = (server.guest("Host").await, server.guest("Guest").await);
    let host_id: Uuid = server.get("/me", &host).await.1["user"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    sqlx::query(
        "insert into ledger (user_id, delta_room_cards, reason, idempotency_key) \
         values ($1, 2, 'admin', 'test:two-cards')",
    )
    .bind(host_id)
    .execute(&server.pool)
    .await
    .unwrap();
    let (_, room) = server
        .post(
            "/rooms",
            Some(&host),
            serde_json::json!({"seats": 2, "mode": "freestyle"}),
        )
        .await;
    let code = room["code"].clone();
    let room_id = room["room_id"].as_str().unwrap().to_owned();
    let full = |m: &ServerMsg| matches!(m, ServerMsg::RoomUpdate { seats, .. } if seats.iter().all(|s| s.player.is_some()));
    let play_one = |mut sh: Socket, mut sg: Socket| {
        let room_id = room_id.clone();
        async move {
            sh.until("full room_update", full).await;
            sh.send(&ClientMsg::RoomStart {
                room_id,
                mode: None,
            })
            .await;
            sg.until("match_found", |m| matches!(m, ServerMsg::MatchFound { .. }))
                .await;
            sg.send(&ClientMsg::Resign).await;
            sh.until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
                .await;
        }
    };

    let (sh, sg) = (server.socket(&host).await, server.socket(&guest).await);
    let (status, _) = server
        .post(
            "/rooms/join",
            Some(&guest),
            serde_json::json!({"code": code}),
        )
        .await;
    assert_eq!(status, 200);
    play_one(sh, sg).await;

    server.restart_hub().await;
    let (sh, sg) = (server.socket(&host).await, server.socket(&guest).await);
    // The guest's app joins again by code, which rebuilds the lobby.
    let (status, _) = server
        .post(
            "/rooms/join",
            Some(&guest),
            serde_json::json!({"code": code}),
        )
        .await;
    assert_eq!(status, 200);
    play_one(sh, sg).await;

    let (charges,): (i64,) =
        sqlx::query_as("select count(*) from ledger where user_id = $1 and reason = 'room_start'")
            .bind(host_id)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(
        charges, 2,
        "the game after the restart paid its own card; a key counted from zero again \
         would have been the first game's, and the second game would have started free"
    );
    let (_, wallet) = server.get("/wallet", &host).await;
    assert_eq!(wallet["room_cards"], 0, "two games, two cards: {wallet}");
    server.stop().await;
}

#[tokio::test]
async fn a_room_in_play_outlives_its_expiry_and_its_last_game_restarts_the_clock() {
    use server::carrom::{hub::RoomClosed, live, store};
    let server = Server::start().await;
    let (host, guest) = (server.guest("Host").await, server.guest("Guest").await);
    let (status, _) = server
        .post("/daily/claim", Some(&host), serde_json::json!({}))
        .await;
    assert_eq!(status, 200, "the host's room card");
    let mut sh = server.socket(&host).await;
    let mut sg = server.socket(&guest).await;
    let (_, room) = server
        .post(
            "/rooms",
            Some(&host),
            serde_json::json!({"seats": 2, "mode": "freestyle"}),
        )
        .await;
    let room_id: Uuid = room["room_id"].as_str().unwrap().parse().unwrap();
    server
        .post(
            "/rooms/join",
            Some(&guest),
            serde_json::json!({"code": room["code"]}),
        )
        .await;
    sh.until("full room_update", |m| {
        matches!(m, ServerMsg::RoomUpdate { seats, .. } if seats.iter().all(|s| s.player.is_some()))
    })
    .await;
    sh.send(&ClientMsg::RoomStart {
        room_id: room_id.to_string(),
        mode: None,
    })
    .await;
    sg.until("match_found", |m| matches!(m, ServerMsg::MatchFound { .. }))
        .await;

    let expire_now = || {
        sqlx::query("update rooms set expires_at = now() - interval '1 minute' where id = $1")
            .bind(room_id)
            .execute(&server.pool)
    };
    expire_now().await.unwrap();
    let in_play = server.state.live.hub.lock().await.rooms_in_play();
    assert_eq!(
        store::expire_rooms(&server.pool, &in_play).await.unwrap(),
        Vec::<Uuid>::new(),
        "a room whose game is still running is in use, whatever its expiry says"
    );

    sg.send(&ClientMsg::Resign).await;
    sh.until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
        .await;
    let mut kept_for = 0.0;
    for _ in 0..50 {
        let (minutes,): (f64,) = sqlx::query_as(
            "select extract(epoch from expires_at - now())::float8 / 60 from rooms where id = $1",
        )
        .bind(room_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
        kept_for = minutes;
        if kept_for > 0.0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        kept_for > 115.0,
        "the game ending gives the room its idle time again (120 minutes), not {kept_for:.1}"
    );

    // Left idle past it, the room expires, and its lobby is told so.
    expire_now().await.unwrap();
    assert_eq!(
        store::expire_rooms(&server.pool, &[]).await.unwrap(),
        vec![room_id]
    );
    live::run(&server.state, |hub| {
        hub.close_room(room_id, RoomClosed::Expired { idle_minutes: 120 })
    })
    .await;
    let closed = sg
        .until("room_closed", |m| matches!(m, ServerMsg::Error { .. }))
        .await;
    assert!(
        matches!(&closed, ServerMsg::Error { code, message }
            if code == "room_closed" && message.contains("expired")),
        "an idle room's members hear it expired, not that the host closed it: {closed:?}"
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

/// Two guests queued into a two-player Freestyle quick match: their tokens
/// and sockets, the first-seated player first, and the opening.
async fn quick_match(server: &Server) -> ((String, Socket), (String, Socket), GameState) {
    let (a, b) = (server.guest("Ada").await, server.guest("Bo").await);
    let (mut sa, mut sb) = (server.socket(&a).await, server.socket(&b).await);
    let queue = ClientMsg::QueueJoin {
        mode: Mode::Freestyle,
        players: 2,
    };
    sa.send(&queue).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    sb.send(&queue).await;
    let ServerMsg::MatchFound { state, .. } = sa
        .until("match_found", |m| {
            matches!(m, ServerMsg::MatchFound { you: 0, .. })
        })
        .await
    else {
        unreachable!()
    };
    sb.until("match_found", |m| {
        matches!(m, ServerMsg::MatchFound { you: 1, .. })
    })
    .await;
    ((a, sa), (b, sb), state)
}

fn game_over_parts(
    msg: ServerMsg,
) -> (
    Option<i64>,
    Option<carrom_core::wire::RatingChange>,
    Vec<carrom_core::wire::Grant>,
) {
    let ServerMsg::GameOver {
        rewards,
        rating,
        grants,
        ..
    } = msg
    else {
        panic!("not a game_over: {msg:?}")
    };
    (rewards.map(|r| r.coins), rating, grants)
}

#[tokio::test]
async fn a_ranked_game_updates_both_ratings_and_divisions() {
    let server = Server::start().await;
    let ((a, mut sa), (b, mut sb), _) = quick_match(&server).await;
    sa.send(&ClientMsg::Shoot {
        turn: 0,
        shot: BREAK,
    })
    .await;
    let ServerMsg::ShotResult { outcome, state, .. } = sa
        .until("shot_result", |m| matches!(m, ServerMsg::ShotResult { .. }))
        .await
    else {
        unreachable!()
    };
    let (_, played) = strike_until(&mut [&mut sa, &mut sb], state, 1, 3).await;
    sb.send(&ClientMsg::Resign).await;
    let (_, rating_a, grants_a) = game_over_parts(
        sa.until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
            .await,
    );
    let (_, rating_b, grants_b) = game_over_parts(
        sb.until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
            .await,
    );

    let rating_a = rating_a.expect("quick match is ranked: the winner's game_over has a rating");
    let rating_b = rating_b.expect("and so does the loser's");
    assert_eq!(
        (rating_a.before, rating_b.before),
        (1000, 1000),
        "both start at 1000"
    );
    assert!(
        rating_a.after > 1000 && rating_b.after < 1000,
        "{rating_a:?} {rating_b:?}"
    );
    assert_eq!(rating_a.division, "silver");
    assert_eq!(
        rating_b.division, "bronze",
        "below 1000 is Bronze: the loser was demoted"
    );

    let (_, pa) = server.get("/progress", &a).await;
    let (_, pb) = server.get("/progress", &b).await;
    let by = |seat: u8| played.iter().filter(move |o| o.shooter == seat);
    let own_a = kept(&outcome) + by(0).map(kept).sum::<u32>();
    let own_b: u32 = by(1).map(kept).sum();
    assert_eq!(
        (&pa["counters"]["pieces"], &pb["counters"]["pieces"]),
        (&serde_json::json!(own_a), &serde_json::json!(own_b)),
        "each player's coins are counted from the server's own results"
    );
    let table = carrom_core::progression::table();
    let xp = |won, own, p: &serde_json::Value, shots| {
        table
            .game_xp(&carrom_core::progression::GameXpInput {
                kind: carrom_core::progression::GameKind::Online,
                won,
                own_pieces: own,
                queens: p["counters"]["queens"].as_u64().unwrap() as u32,
                shots,
                first_win_today: won,
                computer_xp_today: 0,
            })
            .total
    };
    let match_grant = |grants: &[carrom_core::wire::Grant]| {
        let matched: Vec<_> = grants.iter().filter(|g| g.source == "match").collect();
        assert_eq!(matched.len(), 1, "{grants:?}");
        (matched[0].reward.xp, matched[0].reward.coins)
    };
    assert_eq!(
        match_grant(&grants_a),
        (xp(true, own_a, &pa, 1 + by(0).count() as u32), 50),
        "game_xp with the day's first-win bonus, and the win coins"
    );
    assert_eq!(
        match_grant(&grants_b),
        (xp(false, own_b, &pb, 3), 0),
        "three strikes then a resignation is a lost game, not a quit"
    );
    assert!(
        grants_a
            .iter()
            .any(|g| g.source == "division" && g.reward.coins == 100),
        "reaching Silver pays its one-time reward: {grants_a:?}"
    );
    for badge in ["online_debut", "division_silver"] {
        assert!(
            grants_a.iter().any(|g| g.badge.as_deref() == Some(badge)),
            "{badge}: {grants_a:?}"
        );
    }

    for (p, change) in [(&pa, &rating_a), (&pb, &rating_b)] {
        assert_eq!(p["ranked"]["rating"], change.after, "{p}");
        assert_eq!(p["ranked"]["division"], change.division.as_str());
        assert_eq!(p["ranked"]["games"], 1, "both played one ranked game");
    }
    assert_eq!(
        (
            &pa["counters"]["online_wins"],
            &pa["counters"]["online_streak"]
        ),
        (&serde_json::json!(1), &serde_json::json!(1))
    );
    assert_eq!(pb["counters"]["online_games"], 1, "{pb}");
    server.stop().await;
}

#[tokio::test]
async fn a_quit_at_once_pays_the_winner_nothing_and_still_costs_the_quitter() {
    let server = Server::start().await;
    let ((a, mut sa), (b, mut sb), _) = quick_match(&server).await;
    sb.send(&ClientMsg::Resign).await;
    let (coins, rating, grants) = game_over_parts(
        sa.until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
            .await,
    );
    assert_eq!(coins, Some(0), "no win coins for a game nobody played");
    assert_eq!(rating, None, "no rating either");
    assert!(
        grants.is_empty(),
        "nor XP, badges or a division: {grants:?}"
    );
    let (_, rating_b, grants_b) = game_over_parts(
        sb.until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
            .await,
    );
    assert!(
        rating_b.is_some_and(|r| r.after < r.before),
        "the quitter's loss is rated, so quitting dodges nothing"
    );
    assert!(grants_b.is_empty(), "{grants_b:?}");
    let (_, wallet) = server.get("/wallet", &a).await;
    assert_eq!(wallet["coins"], 0, "{wallet}");
    let (_, pa) = server.get("/progress", &a).await;
    assert_eq!(pa["counters"]["online_wins"], 0, "{pa}");
    assert_eq!(pa["ranked"]["games"], 0, "{pa}");
    let (_, pb) = server.get("/progress", &b).await;
    assert_eq!(pb["ranked"]["games"], 1, "a rated loss: {pb}");
    assert_eq!(pb["counters"]["online_games"], 0, "but not a game played");
    server.stop().await;
}

#[tokio::test]
async fn a_friendly_room_game_is_unrated_and_pays_and_counts_nothing() {
    let server = Server::start().await;
    let (host, guest) = (server.guest("Host").await, server.guest("Guest").await);
    let (status, _) = server
        .post("/daily/claim", Some(&host), serde_json::json!({}))
        .await;
    assert_eq!(status, 200);
    let mut sh = server.socket(&host).await;
    let mut sg = server.socket(&guest).await;
    let (_, room) = server
        .post(
            "/rooms",
            Some(&host),
            serde_json::json!({"seats": 2, "mode": "freestyle"}),
        )
        .await;
    let (status, _) = server
        .post(
            "/rooms/join",
            Some(&guest),
            serde_json::json!({"code": room["code"]}),
        )
        .await;
    assert_eq!(status, 200);
    sh.until("full room_update", |m| {
        matches!(m, ServerMsg::RoomUpdate { seats, .. } if seats.iter().all(|s| s.player.is_some()))
    })
    .await;
    sh.send(&ClientMsg::RoomStart {
        room_id: room["room_id"].as_str().unwrap().to_owned(),
        mode: None,
    })
    .await;
    let ServerMsg::MatchFound { state, .. } = sg
        .until("match_found", |m| matches!(m, ServerMsg::MatchFound { .. }))
        .await
    else {
        unreachable!()
    };
    // Three strikes each side of a resignation: a real game, not a quit, so
    // only the friendly rule can stop it paying.
    strike_until(&mut [&mut sh, &mut sg], state, 1, 3).await;
    sg.send(&ClientMsg::Resign).await;
    for (who, socket) in [("winner", &mut sh), ("loser", &mut sg)] {
        let (coins, rating, grants) = game_over_parts(
            socket
                .until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
                .await,
        );
        assert_eq!(coins, None, "the {who}'s game_over carries no win coins");
        assert_eq!(rating, None, "a friendly is unrated");
        assert!(
            grants.is_empty(),
            "the {who} gets no XP, level-up or badge: {grants:?}"
        );
    }
    let board = sh
        .until(
            "the room's scoreboard",
            |m| matches!(m, ServerMsg::RoomUpdate { scoreboard, .. } if !scoreboard.is_empty()),
        )
        .await;
    let ServerMsg::RoomUpdate { scoreboard, .. } = board else {
        unreachable!()
    };
    assert_eq!(
        scoreboard
            .iter()
            .map(|r| (r.wins, r.games))
            .collect::<Vec<_>>(),
        vec![(1, 1), (0, 1)],
        "the room's own scoreboard still counts the game"
    );
    for token in [&host, &guest] {
        let (_, p) = server.get("/progress", token).await;
        assert_eq!(p["level"]["xp_total"], 0, "{p}");
        assert_eq!(p["badges"], serde_json::json!([]), "{p}");
        assert_eq!(p["ranked"]["games"], 0, "{p}");
        for counter in [
            "games",
            "wins",
            "online_games",
            "online_wins",
            "online_streak",
        ] {
            assert_eq!(p["counters"][counter], 0, "{counter} counts nothing: {p}");
        }
    }
    let (_, wallet) = server.get("/wallet", &host).await;
    let reasons: Vec<&str> = wallet["recent"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["reason"].as_str())
        .collect();
    assert!(
        !reasons.iter().any(|r| matches!(*r, "win" | "level_up")),
        "the host's wallet moved only for the card and the daily claim: {wallet}"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_player_away_when_the_game_ends_gets_their_rating_and_grants_on_return() {
    let server = Server::start().await;
    let ((_a, mut sa), (b, mut sb), opening) = quick_match(&server).await;
    // Ada plays her three strikes, so resigning is losing, not quitting.
    strike_until(&mut [&mut sa, &mut sb], opening, 0, 3).await;
    drop(sb);
    sa.until("player_disconnected", |m| {
        matches!(m, ServerMsg::PlayerDisconnected { player: 1, .. })
    })
    .await;
    sa.send(&ClientMsg::Resign).await;
    // Bo wins while away; the match settles without them.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut back = server.socket(&b).await;
    let (coins, rating, grants) = game_over_parts(
        back.until("the missed game_over", |m| {
            matches!(m, ServerMsg::GameOver { .. })
        })
        .await,
    );
    assert_eq!(coins, Some(50), "the win coins they were paid");
    assert!(
        rating.is_some_and(|r| r.after > r.before),
        "their rating change"
    );
    assert!(
        grants.iter().any(|g| g.source == "match"),
        "and the grants it settled: {grants:?}"
    );
    server.stop().await;
}

// ---- rules versions -----------------------------------------------------

/// Two guests on `rules` (as their socket names it) queued into a two-player
/// Freestyle quick match: the first-seated player's socket, the other's, and
/// what `match_found` said.
async fn quick_match_on(server: &Server, rules: Option<u32>) -> (Socket, Socket, ServerMsg) {
    let (a, b) = (server.guest("Ada").await, server.guest("Bo").await);
    let (mut sa, mut sb) = (
        server.socket_on(&a, rules).await,
        server.socket_on(&b, rules).await,
    );
    let queue = ClientMsg::QueueJoin {
        mode: Mode::Freestyle,
        players: 2,
    };
    sa.send(&queue).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    sb.send(&queue).await;
    let found = sa
        .until("match_found", |m| {
            matches!(m, ServerMsg::MatchFound { you: 0, .. })
        })
        .await;
    sb.until("match_found", |m| {
        matches!(m, ServerMsg::MatchFound { you: 1, .. })
    })
    .await;
    (sa, sb, found)
}

/// The hash of the opening after the break, by carrom-core-v1 itself.
fn v1_break_hash() -> String {
    let mut game = carrom_core_v1::GameState::new(carrom_core_v1::GameConfig::new(
        carrom_core_v1::Mode::Freestyle,
        2,
    ));
    let shot = carrom_core_v1::ShotInput {
        place: BREAK.place,
        dir_x: BREAK.dir_x,
        dir_y: BREAK.dir_y,
        power: BREAK.power,
    };
    carrom_core_v1::apply_shot(&mut game, &shot, |_, _| {}).unwrap();
    carrom_core_v1::state_hash(&game)
}

/// The hash of the opening after the break, by carrom-core.
fn newest_break_hash() -> String {
    let mut game = GameState::new(carrom_core::GameConfig::new(Mode::Freestyle, 2));
    apply_shot(&mut game, &BREAK, |_, _| {}).unwrap();
    state_hash(&game)
}

#[tokio::test]
async fn a_socket_that_names_no_version_plays_rules_one_beside_the_newest() {
    let server = Server::start().await;
    for (named, core, hash) in [
        (None, carrom_core_v1::params::RULES_VERSION, v1_break_hash()),
        (Some(RULES_VERSION), RULES_VERSION, newest_break_hash()),
    ] {
        let (mut sa, mut sb, found) = quick_match_on(&server, named).await;
        let ServerMsg::MatchFound { rules, kind, .. } = found else {
            unreachable!()
        };
        assert_eq!(
            rules,
            Some(core),
            "a socket naming {named:?} is dealt a match on the core whose RULES_VERSION is {core}"
        );
        assert_eq!(kind, Some(carrom_core::wire::MatchKind::Quick));
        sa.send(&ClientMsg::Shoot {
            turn: 0,
            shot: BREAK,
        })
        .await;
        let ServerMsg::ShotResult { hash: sent, .. } = sb
            .until("shot_result", |m| matches!(m, ServerMsg::ShotResult { .. }))
            .await
        else {
            unreachable!()
        };
        assert_eq!(
            sent, hash,
            "the break is played by that version's own core, so a phone on it agrees"
        );
        sa.send(&ClientMsg::Resign).await;
        sb.until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
            .await;
    }
    server.stop().await;
}

#[tokio::test]
async fn a_version_the_server_does_not_play_is_closed_with_4006_and_both_numbers() {
    let server = Server::start().await;
    let token = server.guest("From the future").await;
    let mut socket = server.socket_on(&token, Some(RULES_VERSION + 1)).await;
    let (code, reason) = socket.close_frame().await.expect("a close frame");
    assert_eq!(
        code,
        close_code::RULES_UNSUPPORTED,
        "not 4001: this app is current, the server is behind"
    );
    let reason: serde_json::Value = serde_json::from_str(&reason).expect("the reason is JSON");
    assert_eq!(
        reason,
        serde_json::json!({"required": RULES_VERSION, "yours": RULES_VERSION + 1}),
        "the app reads who must update from the numbers"
    );

    let (ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://{}/carrom/v1/ws?token={token}&platform=android&build=0&rules={}",
        server.base,
        RULES_VERSION + 1
    ))
    .await
    .expect("upgraded, then closed");
    assert_eq!(
        Socket(ws).close_code().await,
        Some(close_code::UPDATE_REQUIRED),
        "a build below the floor is told to update first, whatever its version"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_three_seat_freestyle_room_deals_three_over_the_socket() {
    let server = Server::start().await;
    let host = server.guest("Host").await;
    server
        .post("/daily/claim", Some(&host), serde_json::json!({}))
        .await;
    let (two, three) = (server.guest("Two").await, server.guest("Three").await);
    let mut sh = server.socket(&host).await;
    let (status, room) = server
        .post(
            "/rooms",
            Some(&host),
            serde_json::json!({"seats": 3, "mode": "freestyle"}),
        )
        .await;
    assert_eq!(status, 200, "a three-seat Freestyle room: {room}");
    let mut guests = Vec::new();
    for token in [&two, &three] {
        guests.push(server.socket(token).await);
        let (status, joined) = server
            .post(
                "/rooms/join",
                Some(token),
                serde_json::json!({"code": room["code"]}),
            )
            .await;
        assert_eq!(status, 200, "{joined}");
    }
    sh.until("a full room_update", |m| {
        matches!(m, ServerMsg::RoomUpdate { seats, .. } if seats.len() == 3 && seats.iter().all(|s| s.player.is_some()))
    })
    .await;
    sh.send(&ClientMsg::RoomStart {
        room_id: room["room_id"].as_str().unwrap().to_owned(),
        mode: None,
    })
    .await;
    let ServerMsg::MatchFound {
        you,
        players,
        state,
        rules,
        kind,
        ..
    } = guests[1]
        .until("match_found", |m| matches!(m, ServerMsg::MatchFound { .. }))
        .await
    else {
        unreachable!()
    };
    assert_eq!(
        (you, players.len(), state.config.players),
        (2, 3, 3),
        "the third member sits third of three"
    );
    assert_eq!(rules, Some(RULES_VERSION));
    assert_eq!(kind, Some(carrom_core::wire::MatchKind::Friendly));
    server.stop().await;
}

// ---- tournament rooms (carrom-guys docs/api.md, "Tournament rooms") ---------

use carrom_core::wire::{
    Decided, MatchKind, MatchStatus, SpectateEndReason, TournamentEnded, TournamentStatus,
    TournamentView,
};

impl Server {
    /// Opens tournament rooms in the served document (every other flag is
    /// absent, which counts as on). A fresh server ships them off.
    async fn open_tournaments(&self) {
        sqlx::query(
            "insert into app_config (id, version, document) values (1, 2, $1)
             on conflict (id) do update set document = excluded.document",
        )
        .bind(serde_json::json!({"config_version": 2, "flags": {"tournaments": true}}))
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A POST from a new app: the newest rules and the tournament screens.
    async fn post_new_app(
        &self,
        path: &str,
        token: &str,
        body: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        let response = reqwest::Client::new()
            .post(format!("http://{}/carrom/v1{path}", self.base))
            .json(&body)
            .bearer_auth(token)
            .header("x-client-rules", RULES_VERSION.to_string())
            .header("x-client-features", "tournaments")
            .send()
            .await
            .expect("request");
        let status = response.status().as_u16();
        (
            status,
            response.json().await.unwrap_or(serde_json::Value::Null),
        )
    }

    async fn delete(&self, path: &str, token: &str) -> u16 {
        reqwest::Client::new()
            .delete(format!("http://{}/carrom/v1{path}", self.base))
            .bearer_auth(token)
            .send()
            .await
            .expect("request")
            .status()
            .as_u16()
    }

    /// A socket from a new app, which names the tournament screens.
    async fn socket_new_app(&self, token: &str) -> Socket {
        let (ws, _) = tokio_tungstenite::connect_async(format!(
            "ws://{}/carrom/v1/ws?token={token}&rules={RULES_VERSION}&features=tournaments",
            self.base
        ))
        .await
        .expect("socket upgrade");
        Socket(ws)
    }

    async fn public_id(&self, token: &str) -> String {
        self.get("/me", token).await.1["user"]["public_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// `n` guests in a new tournament room opened by the first, each with a
    /// socket from a new app. The host has claimed the daily bonus for a card.
    async fn tournament_of(&self, n: usize) -> Tournament {
        let mut tokens = Vec::new();
        for i in 0..n {
            tokens.push(self.guest(&format!("Player {i}")).await);
        }
        let (status, _) = self
            .post("/daily/claim", Some(&tokens[0]), serde_json::json!({}))
            .await;
        assert_eq!(status, 200);
        let (status, room) = self
            .post_new_app(
                "/rooms",
                &tokens[0],
                serde_json::json!({"seats": 8, "mode": "freestyle", "kind": "tournament"}),
            )
            .await;
        assert_eq!(status, 200, "{room}");
        assert_eq!(room["kind"], "tournament");
        let code = room["code"].as_str().unwrap().to_owned();
        for token in &tokens[1..] {
            let (status, joined) = self
                .post_new_app("/rooms/join", token, serde_json::json!({"code": code}))
                .await;
            assert_eq!(status, 200, "{joined}");
        }
        let mut sockets = Vec::new();
        let mut public_ids = Vec::new();
        for token in &tokens {
            sockets.push(self.socket_new_app(token).await);
            public_ids.push(self.public_id(token).await);
        }
        Tournament {
            room_id: room["room_id"].as_str().unwrap().to_owned(),
            code,
            tokens,
            sockets,
            public_ids,
        }
    }

    async fn room_cards(&self, token: &str) -> i64 {
        self.get("/wallet", token).await.1["room_cards"]
            .as_i64()
            .unwrap()
    }
}

struct Tournament {
    room_id: String,
    code: String,
    tokens: Vec<String>,
    sockets: Vec<Socket>,
    public_ids: Vec<String>,
}

impl Tournament {
    /// The player (an index into tokens and sockets) holding `seed`.
    fn holder(&self, view: &TournamentView, seed: u8) -> usize {
        let public_id = &view.entrants[usize::from(seed) - 1].public_id;
        self.public_ids
            .iter()
            .position(|p| p == public_id)
            .expect("every entrant is one of the room's players")
    }

    async fn start(&mut self) -> TournamentView {
        self.sockets[0]
            .send(&ClientMsg::RoomStart {
                room_id: self.room_id.clone(),
                mode: None,
            })
            .await;
        newest_cup(&mut self.sockets[0], "the draw", |v| {
            v.status == TournamentStatus::Running
        })
        .await
    }
}

/// The next `tournament_update` whose tournament passes `want`.
async fn newest_cup(
    socket: &mut Socket,
    what: &str,
    want: impl Fn(&TournamentView) -> bool,
) -> TournamentView {
    let ServerMsg::TournamentUpdate { tournament, .. } = socket
        .until(
            what,
            |m| matches!(m, ServerMsg::TournamentUpdate { tournament, .. } if want(tournament)),
        )
        .await
    else {
        unreachable!()
    };
    tournament
}

/// The open gates: match id and the two seeds.
fn open_gates(view: &TournamentView) -> Vec<(String, u8, u8)> {
    view.rounds
        .iter()
        .flatten()
        .filter(|m| m.status == MatchStatus::ReadyCheck)
        .map(|m| (m.match_id.clone().unwrap(), m.a.unwrap(), m.b.unwrap()))
        .collect()
}

async fn ready_both(t: &mut Tournament, match_id: &str, players: [usize; 2]) {
    for p in players {
        t.sockets[p]
            .send(&ClientMsg::TournamentReady {
                match_id: match_id.to_owned(),
            })
            .await;
    }
    for p in players {
        let found = t.sockets[p]
            .until("match_found", |m| matches!(m, ServerMsg::MatchFound { .. }))
            .await;
        let ServerMsg::MatchFound {
            match_id: id,
            kind,
            room_code,
            players: seated,
            ..
        } = found
        else {
            unreachable!()
        };
        assert_eq!(id, match_id, "the gate's match is the one dealt");
        assert_eq!(kind, Some(MatchKind::Tournament));
        assert_eq!(room_code.as_deref(), Some(t.code.as_str()));
        assert_eq!(seated.len(), 2, "1 against 1");
    }
}

#[tokio::test]
async fn a_tournament_is_played_on_one_card_from_its_draw_to_its_champion() {
    let server = Server::start().await;
    server.open_tournaments().await;
    let mut t = server.tournament_of(3).await;
    let cards_before = server.room_cards(&t.tokens[0]).await;
    let view = t.start().await;
    for p in 1..3 {
        newest_cup(&mut t.sockets[p], "the draw", |v| v.id == view.id).await;
    }

    let charges: Vec<(String, i64)> = sqlx::query_as(
        "select idempotency_key, delta_room_cards from ledger where reason = 'room_start'",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(
        charges,
        vec![(format!("room:{}:tournament:{}", t.room_id, view.id), -1)],
        "one card, from the host, under the tournament's own key"
    );

    // Three play: seed 1 has a bye, and 2 meets 3 at the ready gate.
    let bye = view.rounds[0]
        .iter()
        .find_map(|m| m.result.as_ref().filter(|r| r.how == Decided::Bye))
        .and_then(|r| r.winner)
        .expect("one bye");
    let gates = open_gates(&view);
    let [(semi, sa, sb)] = &gates[..] else {
        panic!("one gate: {view:?}")
    };
    let (semi, sa, sb) = (semi.clone(), *sa, *sb);
    let (a, b, watcher) = (
        t.holder(&view, sa),
        t.holder(&view, sb),
        t.holder(&view, bye),
    );
    ready_both(&mut t, &semi, [a, b]).await;

    // The player with the bye watches it, and the players see them watching.
    t.sockets[watcher]
        .send(&ClientMsg::Spectate {
            match_id: semi.clone(),
        })
        .await;
    let snapshot = t.sockets[watcher]
        .until("spectate_snapshot", |m| {
            matches!(m, ServerMsg::SpectateSnapshot { .. })
        })
        .await;
    assert!(
        matches!(&snapshot, ServerMsg::SpectateSnapshot { match_id, players, .. }
            if *match_id == semi && players.len() == 2),
        "the table as it stands, with both names: {snapshot:?}"
    );
    newest_cup(&mut t.sockets[a], "one watcher", |v| {
        v.rounds[0]
            .iter()
            .any(|m| m.match_id.as_deref() == Some(&semi) && m.watchers == 1)
    })
    .await;

    t.sockets[b].send(&ClientMsg::Resign).await;
    let over = t.sockets[a]
        .until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
        .await;
    assert!(
        matches!(over, ServerMsg::GameOver { rewards: None, rating: None, ref grants, .. } if grants.is_empty()),
        "a tournament match settles like a friendly: {over:?}"
    );
    let watched = t.sockets[watcher]
        .until("the watched game_over", |m| {
            matches!(m, ServerMsg::Spectated { event, .. } if matches!(**event, ServerMsg::GameOver { .. }))
        })
        .await;
    assert!(matches!(watched, ServerMsg::Spectated { match_id, .. } if match_id == semi));
    t.sockets[watcher]
        .until("the end of the watch", |m| {
            matches!(
                m,
                ServerMsg::SpectateEnd {
                    reason: SpectateEndReason::Over,
                    ..
                }
            )
        })
        .await;

    // The semi-final done, the final opens: the bye against its winner.
    let view = newest_cup(&mut t.sockets[watcher], "the final's gate", |v| {
        v.round == Some(1) && !open_gates(v).is_empty()
    })
    .await;
    let gates = open_gates(&view);
    let [(fin, fa, fb)] = &gates[..] else {
        panic!("one final: {view:?}")
    };
    let (fin, fa, fb) = (fin.clone(), *fa, *fb);
    let finalists = [t.holder(&view, fa), t.holder(&view, fb)];
    assert!(finalists.contains(&watcher) && finalists.contains(&a));
    ready_both(&mut t, &fin, finalists).await;
    t.sockets[a].send(&ClientMsg::Resign).await;

    let done = newest_cup(&mut t.sockets[watcher], "the result", |v| {
        v.status == TournamentStatus::Finished
    })
    .await;
    assert_eq!(
        done.champion,
        Some(bye),
        "the one who did not resign the final"
    );
    assert_eq!(
        done.standings.iter().map(|s| s.place).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );

    let champion_id: (uuid::Uuid,) = sqlx::query_as("select id from users where public_id = $1")
        .bind(&t.public_ids[watcher])
        .fetch_one(&server.pool)
        .await
        .unwrap();
    let (status, champion): (String, Option<uuid::Uuid>) =
        sqlx::query_as("select status, champion_id from tournaments where id = $1::uuid")
            .bind(&done.id)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(
        (status.as_str(), champion),
        ("finished", Some(champion_id.0)),
        "the result is written down"
    );
    let (_, me) = server.get("/me", &t.tokens[watcher]).await;
    assert_eq!(me["tournament_trophies"], 1, "the champion's trophy: {me}");

    assert_eq!(
        server.room_cards(&t.tokens[0]).await,
        cards_before - 1,
        "its matches cost nothing: the one card is the whole price"
    );
    let (paid,): (i64,) =
        sqlx::query_as("select count(*) from ledger where reason in ('win', 'match')")
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(paid, 0, "no win coins and no XP for any tournament match");
    let (played,): (i64,) = sqlx::query_as("select count(*) from matches where room_id = $1::uuid")
        .bind(&t.room_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(played, 2, "both matches are recorded");
    server.stop().await;
}

#[tokio::test]
async fn nobody_joins_a_running_tournament_and_leaving_mid_match_resigns_it() {
    let server = Server::start().await;
    server.open_tournaments().await;
    let mut t = server.tournament_of(4).await;
    let view = t.start().await;

    let late = server.guest("Late").await;
    let (status, body) = server
        .post_new_app("/rooms/join", &late, serde_json::json!({"code": t.code}))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("tournament_started")),
        "{body}"
    );

    let (match_id, sa, sb) = open_gates(&view)[0].clone();
    let (stay, leaver) = (t.holder(&view, sa), t.holder(&view, sb));
    ready_both(&mut t, &match_id, [stay, leaver]).await;
    let status = server
        .delete(&format!("/rooms/{}", t.room_id), &t.tokens[leaver])
        .await;
    assert_eq!(
        status, 204,
        "a tournament room is always left, even mid-match"
    );
    let over = t.sockets[stay]
        .until("game_over", |m| matches!(m, ServerMsg::GameOver { .. }))
        .await;
    assert!(
        matches!(&over, ServerMsg::GameOver { winners, reason: EndReason::Resigned, .. } if *winners == vec![0]),
        "the one who stayed wins, by resignation: {over:?}"
    );
    let view = newest_cup(&mut t.sockets[stay], "the leaver marked", |v| {
        v.entrants[usize::from(sb) - 1].left
    })
    .await;
    let result = view.rounds[0]
        .iter()
        .find(|m| m.match_id.as_deref() == Some(&match_id))
        .and_then(|m| m.result.clone())
        .expect("decided");
    assert_eq!(
        (result.winner, result.how, result.reason),
        (Some(sa), Decided::Played, Some(EndReason::Resigned))
    );
    server.stop().await;
}

#[tokio::test]
async fn an_older_app_in_a_tournament_room_hears_only_that_it_must_update() {
    let server = Server::start().await;
    server.open_tournaments().await;
    let t = server.tournament_of(3).await;
    drop(t.sockets);
    let mut old = server.socket(&t.tokens[1]).await;
    let first = old
        .until("anything", |m| !matches!(m, ServerMsg::Pong))
        .await;
    assert_eq!(
        first,
        ServerMsg::Error {
            code: "room_needs_update".to_owned(),
            message: "You're in a tournament room. Update Carrom Guys to play in it.".to_owned(),
        },
        "no room_update and no tournament_update, only why"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_restart_ends_a_running_tournament_gives_its_card_back_once_and_keeps_the_room() {
    let server = Server::start().await;
    server.open_tournaments().await;
    let mut t = server.tournament_of(3).await;
    let before = server.room_cards(&t.tokens[0]).await;
    let view = t.start().await;
    assert_eq!(server.room_cards(&t.tokens[0]).await, before - 1);

    drop(t.sockets);
    server.restart_hub().await;
    // What the server does at boot, before it serves anyone.
    let done = server::carrom::tournaments::end_interrupted(&server.pool)
        .await
        .unwrap();
    assert_eq!(
        (done.abandoned, done.refunded),
        (1, 1),
        "the running tournament is ended and its card given back"
    );
    let again = server::carrom::tournaments::end_interrupted(&server.pool)
        .await
        .unwrap();
    assert_eq!(
        (again.abandoned, again.refunded),
        (0, 0),
        "a second boot changes nothing"
    );
    assert_eq!(
        server.room_cards(&t.tokens[0]).await,
        before,
        "the restart cost the host nothing"
    );
    let refunds: Vec<(String, String, i64)> = sqlx::query_as(
        "select idempotency_key, reason, delta_room_cards from ledger where delta_room_cards > 0 \
         and reason = 'room_refund'",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(
        refunds,
        vec![(
            format!("room:{}:tournament:{}:refund", t.room_id, view.id),
            "room_refund".to_owned(),
            1
        )]
    );
    let (status, ended): (String, Option<String>) =
        sqlx::query_as("select status, ended from tournaments where id = $1::uuid")
            .bind(&view.id)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(
        (status.as_str(), ended.as_deref()),
        ("abandoned", Some("server_restart"))
    );

    // A member reconnecting finds the room as the database has it.
    let mut member = server.socket_new_app(&t.tokens[1]).await;
    let lobby = member
        .until("room_update", |m| matches!(m, ServerMsg::RoomUpdate { .. }))
        .await;
    assert!(matches!(
        lobby,
        ServerMsg::RoomUpdate {
            kind: Some(carrom_core::wire::RoomKind::Tournament),
            ..
        }
    ));
    let shown = newest_cup(&mut member, "the abandoned tournament", |_| true).await;
    assert_eq!(
        (shown.id.as_str(), shown.status, shown.ended),
        (
            view.id.as_str(),
            TournamentStatus::Abandoned,
            Some(TournamentEnded::ServerRestart)
        ),
        "with its results so far, and why it stopped"
    );

    // The host can start a new one, on a new card.
    let mut host = server.socket_new_app(&t.tokens[0]).await;
    host.send(&ClientMsg::RoomStart {
        room_id: t.room_id.clone(),
        mode: None,
    })
    .await;
    let next = newest_cup(&mut host, "a new tournament", |v| {
        v.status == TournamentStatus::Running
    })
    .await;
    assert_ne!(next.id, view.id);
    assert_eq!(server.room_cards(&t.tokens[0]).await, before - 1);
    server.stop().await;
}
