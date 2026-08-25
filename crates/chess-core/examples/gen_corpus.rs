//! Regenerates `conformance/corpus.json` from `conformance/positions.json`.
//!
//! The positions are hand-authored; the expectations are generated from
//! shakmaty, which is the authoritative implementation. The corpus then pins
//! that behaviour for two readers:
//!
//!   * `crates/chess-core/tests/conformance.rs` — catches a shakmaty upgrade
//!     that quietly changes results.
//!   * `app/test/conformance_test.dart` — catches dartchess drifting away from
//!     the server's idea of the rules.
//!
//! Run with: `cargo run -p chess-core --example gen_corpus`

use std::path::PathBuf;

use chess_core::Game;
use serde_json::{Value, json};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let positions: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(
        root.join("conformance/positions.json"),
    )?)?;

    let mut cases = Vec::new();
    for p in &positions {
        let name = p["name"].as_str().ok_or("position is missing `name`")?;
        let fen = p["fen"].as_str().ok_or("position is missing `fen`")?;
        let game = Game::from_fen(fen)?;

        // Sorted so the file is diffable and both readers can compare directly
        // without worrying about generation order.
        let mut moves = game.legal_moves_uci();
        moves.sort();

        cases.push(json!({
            "name": name,
            "why": p["why"],
            "fen": fen,
            "status": game.status().label(),
            "legal_move_count": moves.len(),
            "legal_moves_uci": moves,
        }));
    }

    let doc = json!({
        "generated_by": "cargo run -p chess-core --example gen_corpus",
        "authority": "shakmaty via chess-core, CastlingMode::Standard",
        "note": "Castling is `e1g1`/`e1c1`. dartchess emits the Chess960 rook-square form (`e1h1`) and must normalise before comparing.",
        "cases": cases,
    });

    let out = root.join("conformance/corpus.json");
    std::fs::write(&out, format!("{}\n", serde_json::to_string_pretty(&doc)?))?;
    println!("wrote {} cases to {}", positions.len(), out.display());
    Ok(())
}
