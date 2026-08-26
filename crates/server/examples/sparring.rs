//! A sparring partner: signs in as a guest, queues, and plays legal moves.
//!
//!     cargo run -p server --example sparring -- [time-control] [api-base]
//!
//! Exists so the online flow can be exercised with one device. A second
//! emulator is a more faithful test and also needs a spare four gigabytes;
//! this needs none, and it is deterministic enough to leave running.

use std::time::Duration;

use chess_core::Game;
use futures_util::{SinkExt, StreamExt};
use rand::seq::IndexedRandom;
use tokio_tungstenite::tungstenite::Message;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let time_control = args.next().unwrap_or_else(|| "3+2".to_owned());
    let api = args
        .next()
        .unwrap_or_else(|| "http://localhost:8080".to_owned());

    // A fresh guest each run, so the bot never collides with a real account.
    let device_id: String = (0..32)
        .map(|_| {
            const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
            *ALPHABET.choose(&mut rand::rng()).unwrap() as char
        })
        .collect();

    let http = reqwest::Client::new();
    let session: serde_json::Value = http
        .post(format!("{api}/v1/auth/exchange"))
        .json(&serde_json::json!({
            "provider": "device",
            "token": device_id,
            "age_bracket": "adult",
            "display_name": "Sparring bot",
        }))
        .send()
        .await?
        .json()
        .await?;

    let token = session["access_token"]
        .as_str()
        .ok_or("no access token — is the server running?")?;
    println!("signed in as {}", session["user"]["id"]);

    let ws_base = api.replacen("http", "ws", 1);
    let (mut socket, _) =
        tokio_tungstenite::connect_async(format!("{ws_base}/v1/ws?token={token}")).await?;
    println!("connected; queueing for {time_control}");

    socket
        .send(Message::Text(
            serde_json::json!({"t": "queue_join", "time_control": time_control})
                .to_string()
                .into(),
        ))
        .await?;

    let mut game = Game::new();
    let mut game_id = String::new();
    let mut my_colour = String::new();

    while let Some(Ok(message)) = socket.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let event: serde_json::Value = serde_json::from_str(&text)?;

        match event["t"].as_str() {
            Some("match_found") => {
                game = Game::new();
                game_id = event["game_id"].as_str().unwrap_or_default().to_owned();
                my_colour = event["your_colour"].as_str().unwrap_or_default().to_owned();
                println!("matched — playing {my_colour}");
                if my_colour == "white" {
                    play_a_move(&mut socket, &game, &game_id).await?;
                }
            }

            Some("move_applied") => {
                let uci = event["uci"].as_str().unwrap_or_default();
                // Replay the server's move onto our own board rather than
                // trusting the FEN blindly: if the two ever disagree we would
                // rather find out here than send an illegal move.
                if game.play_uci(uci).is_err() {
                    eprintln!("could not replay {uci}; resyncing from the server's FEN");
                    if let Some(fen) = event["fen"].as_str() {
                        game = Game::from_fen(fen)?;
                    }
                }
                let to_move = if game.side_to_move() == chess_core::Side::White {
                    "white"
                } else {
                    "black"
                };
                if to_move == my_colour {
                    play_a_move(&mut socket, &game, &game_id).await?;
                }
            }

            Some("move_rejected") => {
                eprintln!("rejected: {}", event["reason"]);
            }

            Some("game_over") => {
                println!("game over: {} ({})", event["result"], event["reason"]);
                println!("queueing again…");
                socket
                    .send(Message::Text(
                        serde_json::json!({"t": "queue_join", "time_control": time_control})
                            .to_string()
                            .into(),
                    ))
                    .await?;
            }

            _ => {}
        }
    }

    println!("disconnected");
    Ok(())
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn play_a_move(
    socket: &mut Socket,
    game: &Game,
    game_id: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let moves = game.legal_moves_uci();
    let Some(choice) = moves.choose(&mut rand::rng()).cloned() else {
        return Ok(());
    };

    // A human-ish pause. An instant reply makes the clock behave in ways that
    // are hard to eyeball while testing.
    tokio::time::sleep(Duration::from_millis(700)).await;

    socket
        .send(Message::Text(
            serde_json::json!({
                "t": "move_make",
                "game_id": game_id,
                "uci": choice,
                "seq": 1,
            })
            .to_string()
            .into(),
        ))
        .await?;
    println!("  played {choice}");
    Ok(())
}
