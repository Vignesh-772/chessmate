//! Verifies chess-core against the shared conformance corpus.
//!
//! The corpus is generated from chess-core, so this test is not checking that
//! chess-core agrees with itself today — it is pinning today's behaviour so a
//! shakmaty upgrade that quietly changes a result fails here rather than in
//! production. The other half of the pair lives in `app/test/conformance_test.dart`.

use std::path::PathBuf;

use chess_core::Game;
use serde_json::Value;

fn load(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../conformance")
        .join(name);
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    serde_json::from_str(&raw)
        .unwrap_or_else(|e| panic!("{} is not valid JSON: {e}", path.display()))
}

#[test]
fn chess_core_matches_the_corpus() {
    let doc = load("corpus.json");
    let cases = doc["cases"]
        .as_array()
        .expect("corpus has no `cases` array");
    assert!(!cases.is_empty(), "the corpus is empty");

    // Collect every mismatch rather than stopping at the first, so one run
    // tells you the whole story.
    let mut failures = Vec::new();

    for case in cases {
        let name = case["name"].as_str().unwrap();
        let fen = case["fen"].as_str().unwrap();
        let game = match Game::from_fen(fen) {
            Ok(g) => g,
            Err(e) => {
                failures.push(format!("{name}: FEN no longer loads: {e}"));
                continue;
            }
        };

        let expected_status = case["status"].as_str().unwrap();
        let actual_status = game.status().label();
        if actual_status != expected_status {
            failures.push(format!(
                "{name}: status is `{actual_status}`, corpus says `{expected_status}`"
            ));
        }

        let expected: Vec<String> = case["legal_moves_uci"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.as_str().unwrap().to_owned())
            .collect();
        let mut actual = game.legal_moves_uci();
        actual.sort();

        if actual != expected {
            let missing: Vec<_> = expected.iter().filter(|m| !actual.contains(m)).collect();
            let extra: Vec<_> = actual.iter().filter(|m| !expected.contains(m)).collect();
            failures.push(format!(
                "{name}: {} legal moves, corpus says {}. missing={missing:?} unexpected={extra:?}",
                actual.len(),
                expected.len()
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "chess-core diverged from the corpus in {} case(s):\n  {}\n\n\
         If the new behaviour is correct, regenerate with:\n  \
         cargo run -p chess-core --example gen_corpus",
        failures.len(),
        failures.join("\n  ")
    );
}

/// Catches the specific mistake of adding a position and forgetting to
/// regenerate, which would otherwise leave it silently untested.
#[test]
fn corpus_covers_every_authored_position() {
    let positions = load("positions.json");
    let corpus = load("corpus.json");

    let authored: Vec<&str> = positions
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    let generated: Vec<&str> = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();

    let stale: Vec<_> = authored.iter().filter(|n| !generated.contains(n)).collect();
    assert!(
        stale.is_empty(),
        "these positions are not in the corpus: {stale:?}\n\
         run: cargo run -p chess-core --example gen_corpus"
    );
    assert_eq!(
        authored.len(),
        generated.len(),
        "the corpus has entries with no authored position behind them"
    );
}
