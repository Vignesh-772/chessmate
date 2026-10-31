//! A carrom sparring bot: signs in as a device guest, gets into a game by
//! quick match or room code, and plays legal random shots until game over.
//!
//! Two of them against a local server play a whole game end to end:
//!
//!     cargo run -p server                                   # terminal 1
//!     cargo run -p server --example carrom_sparring -- --queue   # terminal 2
//!     cargo run -p server --example carrom_sparring -- --queue   # terminal 3
//!
//! or through a room (the host needs a room card, which the daily bonus gives):
//!
//!     cargo run -p server --example carrom_sparring -- --host --code-file /tmp/code
//!     cargo run -p server --example carrom_sparring -- --join "$(cat /tmp/code)"
//!
//! Flags: --server URL (default http://localhost:8080), --mode freestyle|classic|disc_pool,
//! --players 2|3|4 (3: Freestyle rooms only), --name NAME, --max-shots N (resign after N of its own shots).
//! Exits 0 on game over and prints the result.

use std::time::Duration;

use carrom_core::fixed::V2;
use carrom_core::layout::{BODY_COUNT, striker_position, world_to_seat};
use carrom_core::params::{PARAMS, RULES_VERSION};
use carrom_core::rules::{DIR_LIMIT, GameState};
use carrom_core::wire::{ClientMsg, ServerMsg};
use carrom_core::{Mode, ShotInput};
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use tokio_tungstenite::tungstenite::Message;

struct Args {
    server: String,
    mode: Mode,
    players: u8,
    name: String,
    how: How,
    code_file: Option<String>,
    max_shots: u32,
}

enum How {
    Queue,
    Host,
    Join(String),
}

fn args() -> Args {
    let mut args = Args {
        server: "http://localhost:8080".to_owned(),
        mode: Mode::Freestyle,
        players: 2,
        name: format!("Sparring {}", rand::rng().random_range(100..1000)),
        how: How::Queue,
        code_file: None,
        max_shots: 2_000,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().unwrap_or_else(|| panic!("{flag} needs a value"));
        match flag.as_str() {
            "--server" => args.server = value().trim_end_matches('/').to_owned(),
            "--mode" => {
                args.mode = serde_json::from_value(serde_json::json!(value())).expect("mode")
            }
            "--players" => args.players = value().parse().expect("2 or 4"),
            "--name" => args.name = value(),
            "--queue" => args.how = How::Queue,
            "--host" => args.how = How::Host,
            "--join" => args.how = How::Join(value()),
            "--code-file" => args.code_file = Some(value()),
            "--max-shots" => args.max_shots = value().parse().expect("a number"),
            other => panic!("unknown flag {other}; see the file header"),
        }
    }
    args
}

async fn post(
    http: &reqwest::Client,
    url: String,
    token: Option<&str>,
    body: serde_json::Value,
) -> (u16, serde_json::Value) {
    // The bot plays carrom-core's rules, so it says so: rooms take the version.
    let mut request = http
        .post(url)
        .header("x-client-rules", RULES_VERSION.to_string())
        .json(&body);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.expect("server reachable");
    let status = response.status().as_u16();
    (
        status,
        response.json().await.unwrap_or(serde_json::Value::Null),
    )
}

/// A legal shot, aimed at a coin where one can be aimed at: random placement
/// on the baseline, random power. Falls back to anything the rules accept.
fn choose_shot(state: &GameState, you: u8, rng: &mut impl Rng) -> ShotInput {
    let seat = state.seat_of(you);
    for attempt in 0..400 {
        let place = rng.random_range(-PARAMS.baseline_half..=PARAMS.baseline_half);
        if state.check_placement(place).is_err() {
            continue;
        }
        let power = rng.random_range(350..=1000);
        let (dir_x, dir_y) = if attempt < 300 {
            let coins: Vec<usize> = (1..BODY_COUNT)
                .filter(|&id| state.pieces[id].on_board)
                .collect();
            let Some(&target) = coins.get(rng.random_range(0..coins.len().max(1))) else {
                continue;
            };
            let at = striker_position(seat, place);
            let world = V2::new(state.pieces[target].x, state.pieces[target].y).sub(at);
            let local = world_to_seat(seat, world);
            let (mut x, mut y) = (local.x, local.y);
            while x.abs() > DIR_LIMIT || y.abs() > DIR_LIMIT {
                x /= 2;
                y /= 2;
            }
            (x, y)
        } else {
            (rng.random_range(-1000..=1000), rng.random_range(1..=1000))
        };
        let shot = ShotInput {
            place,
            dir_x,
            dir_y,
            power,
        };
        if state.validate(&shot).is_ok() {
            return shot;
        }
    }
    ShotInput {
        place: 0,
        dir_x: 0,
        dir_y: 1000,
        power: 600,
    }
}

#[tokio::main]
async fn main() {
    let args = args();
    let http = reqwest::Client::new();
    let api = format!("{}/carrom/v1", args.server);

    let device = format!("sparring-{}", uuid::Uuid::new_v4().simple());
    let (status, session) = post(
        &http,
        format!("{api}/auth/exchange"),
        None,
        serde_json::json!({"provider": "device", "token": device, "age_bracket": "adult", "display_name": args.name}),
    )
    .await;
    assert_eq!(status, 200, "sign-in failed: {session}");
    let token = session["access_token"].as_str().unwrap().to_owned();
    println!(
        "{}: signed in as {}",
        args.name, session["user"]["public_id"]
    );

    let ws_url = format!(
        "{}/ws?token={token}&rules={RULES_VERSION}",
        api.replacen("http", "ws", 1)
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(ws_url)
        .await
        .expect("socket");
    let send = |msg: &ClientMsg| Message::Text(serde_json::to_string(msg).unwrap().into());

    let mut room_id = None;
    match &args.how {
        How::Queue => {
            socket
                .send(send(&ClientMsg::QueueJoin {
                    mode: args.mode,
                    players: args.players,
                }))
                .await
                .unwrap();
            println!(
                "{}: queued for {:?} with {}",
                args.name, args.mode, args.players
            );
        }
        How::Host => {
            let _ = post(
                &http,
                format!("{api}/daily/claim"),
                Some(&token),
                serde_json::json!({}),
            )
            .await;
            let (status, room) = post(
                &http,
                format!("{api}/rooms"),
                Some(&token),
                serde_json::json!({"seats": args.players, "mode": args.mode}),
            )
            .await;
            assert_eq!(status, 200, "could not create a room: {room}");
            let code = room["code"].as_str().unwrap().to_owned();
            room_id = room["room_id"].as_str().map(str::to_owned);
            println!("ROOM CODE: {code}");
            if let Some(path) = &args.code_file {
                std::fs::write(path, &code).expect("write code file");
            }
        }
        How::Join(code) => {
            for attempt in 0.. {
                let (status, body) = post(
                    &http,
                    format!("{api}/rooms/join"),
                    Some(&token),
                    serde_json::json!({"code": code}),
                )
                .await;
                if status == 200 {
                    println!("{}: joined room {code}", args.name);
                    break;
                }
                assert!(attempt < 20, "could not join {code}: {body}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }

    let mut rng = rand::rng();
    let mut state: Option<GameState> = None;
    let mut you = 0u8;
    let mut shots = 0u32;
    let mut ping = tokio::time::interval(Duration::from_secs(15));
    loop {
        let frame = tokio::select! {
            _ = ping.tick() => {
                socket.send(send(&ClientMsg::Ping)).await.expect("ping");
                continue;
            }
            frame = socket.next() => frame,
        };
        let Some(Ok(frame)) = frame else {
            eprintln!("{}: socket closed before the game ended", args.name);
            std::process::exit(1);
        };
        let text = match frame {
            Message::Text(text) => text,
            Message::Close(close) => {
                eprintln!("{}: closed by server: {close:?}", args.name);
                std::process::exit(1);
            }
            _ => continue,
        };
        let Ok(msg) = serde_json::from_str::<ServerMsg>(&text) else {
            continue;
        };
        match msg {
            ServerMsg::RoomUpdate { seats, .. } => {
                let full = seats.iter().all(|s| s.player.is_some() && s.ready);
                if full && let Some(id) = room_id.take() {
                    println!("{}: room full, starting", args.name);
                    socket
                        .send(send(&ClientMsg::RoomStart {
                            room_id: id,
                            mode: None,
                        }))
                        .await
                        .unwrap();
                }
            }
            ServerMsg::MatchFound {
                you: seat,
                state: s,
                players,
                ..
            } => {
                you = seat;
                state = Some(s);
                let names: Vec<_> = players.iter().map(|p| p.name.as_str()).collect();
                println!("{}: match found, seat {seat}, players {names:?}", args.name);
            }
            ServerMsg::StateResume {
                you: seat,
                state: s,
                ..
            } => {
                you = seat;
                state = Some(s);
            }
            ServerMsg::ShotResult { state: s, .. } | ServerMsg::TurnSkipped { state: s, .. } => {
                state = Some(s)
            }
            ServerMsg::Turn { turn, player, .. } if player == you => {
                shoot_on(&mut socket, &args, &state, you, turn, &mut shots, &mut rng).await;
            }
            // Only the rules' own refusals are worth another try; a stale or
            // out-of-turn answer means the moment has passed.
            ServerMsg::ShotRejected { turn, reason }
                if ["bad_power", "bad_direction", "off_baseline", "overlap"]
                    .contains(&reason.as_str()) =>
            {
                eprintln!("{}: shot refused ({reason}), trying another", args.name);
                shoot_on(&mut socket, &args, &state, you, turn, &mut shots, &mut rng).await;
            }
            ServerMsg::GameOver {
                winners,
                reason,
                rewards,
                rating,
                grants,
                ..
            } => {
                let won = winners.contains(&you);
                println!(
                    "{}: GAME OVER after {} of my shots: winners {winners:?}, reason {reason:?}, I {}, rewards {rewards:?}",
                    args.name,
                    shots,
                    if won { "won" } else { "did not win" }
                );
                match rating {
                    Some(r) => println!(
                        "{}: rating {} -> {} ({})",
                        args.name, r.before, r.after, r.division
                    ),
                    None => println!("{}: unrated", args.name),
                }
                for g in grants {
                    println!(
                        "{}: granted [{}] {}: {} coins, {} room cards, {} XP{}{}",
                        args.name,
                        g.source,
                        g.title,
                        g.reward.coins,
                        g.reward.room_cards,
                        g.reward.xp,
                        if g.reward.items.is_empty() {
                            String::new()
                        } else {
                            format!(", items {:?}", g.reward.items)
                        },
                        g.badge.map(|b| format!(", badge {b}")).unwrap_or_default()
                    );
                }
                let _ = socket.close(None).await;
                return;
            }
            ServerMsg::Error { code, message } => {
                eprintln!("{}: server error {code}: {message}", args.name)
            }
            _ => {}
        }
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn shoot_on(
    socket: &mut Socket,
    args: &Args,
    state: &Option<GameState>,
    you: u8,
    turn: u32,
    shots: &mut u32,
    rng: &mut impl Rng,
) {
    let Some(current) = state else { return };
    let msg = if *shots >= args.max_shots {
        println!("{}: {shots} shots is enough, resigning", args.name);
        ClientMsg::Resign
    } else {
        *shots += 1;
        ClientMsg::Shoot {
            turn,
            shot: choose_shot(current, you, rng),
        }
    };
    socket
        .send(Message::Text(serde_json::to_string(&msg).unwrap().into()))
        .await
        .expect("send");
}
