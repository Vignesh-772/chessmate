//! Carrom progression over REST, in process, on a fresh database per test:
//! every endpoint and error code of api.md's "Progression, Journey, career
//! and ranked", and that a grant is paid once however often, and however
//! concurrently, it is asked for.
//!
//!     docker compose -f infra/docker-compose.yml up -d postgres

use std::collections::HashMap;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, header};
use carrom_core::Mode;
use carrom_core::challenge::{ChallengeStatus, Stage, journey, replay};
use carrom_core::progression::{GameKind, GameXpInput, table};
use carrom_core::wire::EndReason;
use futures_util::future::join_all;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use server::carrom::hub::{FinishedMatch, MatchKind, SeatStats};
use server::carrom::progress::{Settled, is_void, settle_match};
use server::carrom::{CarromState, db};
use sqlx::{Connection, Executor, PgConnection, PgPool};
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_URL: &str = "postgres://chessmate:chessmate@localhost:5432/chessmate";

/// The rules version these tests' expectations are computed on: every claim
/// says it was played on carrom-core, as a current app's would.
const NEWEST: u32 = carrom_core::params::RULES_VERSION;

struct Api {
    app: axum::Router,
    pool: PgPool,
    name: String,
}

impl Api {
    async fn start() -> Self {
        let name = format!("carrom_progress_{}", Uuid::new_v4().simple());
        let url = ADMIN_URL.rsplit_once('/').unwrap().0.to_owned() + "/" + &name;
        db::ensure_database(&url).await.expect("create database");
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(20)
            .connect(&url)
            .await
            .expect("connect");
        db::migrate(&pool).await.expect("migrate");
        let state = CarromState::new(pool.clone(), b"carrom-progress-test", Duration::ZERO);
        let app = axum::Router::new().nest("/carrom/v1", server::carrom::api::router(state));
        Self { app, pool, name }
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(format!("/carrom/v1{path}"));
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let body = match body {
            Some(json) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn post(&self, path: &str, token: &str, body: Value) -> (u16, Value) {
        self.call("POST", path, Some(token), Some(body)).await
    }

    /// POSTs `body` exactly as written, which need not be JSON at all: the
    /// status, the answer's content type and the answer as JSON (null when
    /// it is not JSON).
    async fn post_raw(
        &self,
        path: &str,
        token: &str,
        content_type: Option<&str>,
        body: &'static str,
    ) -> (u16, String, Value) {
        let mut builder = Request::builder()
            .method("POST")
            .uri(format!("/carrom/v1{path}"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        if let Some(content_type) = content_type {
            builder = builder.header(header::CONTENT_TYPE, content_type);
        }
        let response = self
            .app
            .clone()
            .oneshot(builder.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let answered_as = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            answered_as,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn progress(&self, token: &str) -> Value {
        let (status, body) = self.call("GET", "/progress", Some(token), None).await;
        assert_eq!(status, 200, "{body}");
        body
    }

    async fn coins(&self, token: &str) -> i64 {
        let (_, wallet) = self.call("GET", "/wallet", Some(token), None).await;
        wallet["coins"].as_i64().unwrap()
    }

    /// A new guest: their access token and account id.
    async fn guest(&self) -> (String, Uuid) {
        let device = format!("carrom-progress-{}", Uuid::new_v4().simple());
        let (status, body) = self
            .call(
                "POST",
                "/auth/exchange",
                None,
                Some(json!({"provider": "device", "token": device, "age_bracket": "adult"})),
            )
            .await;
        assert_eq!(status, 200, "{body}");
        let id = Uuid::parse_str(body["user"]["id"].as_str().unwrap()).unwrap();
        (body["access_token"].as_str().unwrap().to_owned(), id)
    }

    /// Ledger entries under one key, which must never be more than one.
    async fn entries(&self, key: &str) -> i64 {
        let (n,): (i64,) = sqlx::query_as("select count(*) from ledger where idempotency_key = $1")
            .bind(key)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        n
    }

    /// Sets a player's XP directly, as if they had earned it before.
    async fn set_xp(&self, token: &str, user: Uuid, xp: i64) {
        // The row is made on first use; reading progress makes it.
        self.progress(token).await;
        let done = sqlx::query("update progress set xp_total = $2 where user_id = $1")
            .bind(user)
            .bind(xp)
            .execute(&self.pool)
            .await
            .unwrap();
        assert_eq!(done.rows_affected(), 1);
    }

    async fn sql(&self, statement: &'static str, user: Uuid) {
        sqlx::query(statement)
            .bind(user)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn stop(self) {
        self.pool.close().await;
        let drop: &'static str = Box::leak(
            format!(r#"drop database if exists "{}" with (force)"#, self.name).into_boxed_str(),
        );
        if let Ok(mut admin) = PgConnection::connect(ADMIN_URL).await {
            let _ = admin.execute(drop).await;
        }
    }
}

fn sources(answer: &Value) -> Vec<String> {
    answer["grants"]
        .as_array()
        .unwrap_or_else(|| panic!("no grants in {answer}"))
        .iter()
        .map(|g| g["source"].as_str().unwrap().to_owned())
        .collect()
}

fn grants_of<'a>(answer: &'a Value, source: &str) -> Vec<&'a Value> {
    answer["grants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["source"] == source)
        .collect()
}

fn shots(list: &[carrom_core::ShotInput]) -> Value {
    serde_json::to_value(list).unwrap()
}

/// The first stage whose own solution replays to three stars.
fn three_star_stage() -> &'static Stage {
    journey()
        .stages()
        .find(|s| {
            matches!(
                replay(s, &s.solution).map(|st| st.status),
                Ok(ChallengeStatus::Won { stars: 3 })
            )
        })
        .expect("journey.json has a stage whose solution earns three stars")
}

fn won_stage(id: &str) -> &'static Stage {
    let stage = journey().stage(id).unwrap();
    assert!(
        matches!(
            replay(stage, &stage.solution).map(|s| s.status),
            Ok(ChallengeStatus::Won { .. })
        ),
        "stage {id}'s own solution must win it"
    );
    stage
}

fn today() -> i64 {
    server::carrom::progress::day_number(chrono::Utc::now().date_naive())
}

// ---- reading ----------------------------------------------------------------

#[tokio::test]
async fn a_new_players_progress_has_api_mds_shape_and_starting_values() {
    let api = Api::start().await;
    let (status, body) = api.call("GET", "/progress", None, None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (401, Some("missing_token"))
    );

    let (token, _) = api.guest().await;
    let p = api.progress(&token).await;
    assert_eq!(
        p["level"],
        json!({"level": 1, "xp_total": 0, "xp_into_level": 0, "xp_for_next": 61, "rank": "Rookie"}),
        "carrom-core's curve: L1 costs 61"
    );
    assert_eq!(p["daily"]["claims"], 0);
    assert_eq!(p["daily"]["claimable"], true);
    assert!(p["daily"]["next_at"].is_string());
    assert_eq!(
        (&p["free_chest"]["banked"], &p["free_chest"]["max_banked"]),
        (&json!(1), &json!(2)),
        "a new player has a first chest to open: {p}"
    );
    assert_eq!(p["missions"]["day"], today());
    let ids: Vec<&str> = p["missions"]["list"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    let expected: Vec<&str> = table()
        .missions_for_day(today())
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(ids, expected, "today's missions are carrom-core's pick");
    assert_eq!(p["journey"], json!({"stars": {}, "checkpoints": []}));
    assert_eq!(p["career"], json!({"won": [], "trophies": []}));
    assert_eq!(
        p["ranked"],
        json!({"rating": 1000, "rd": 350, "games": 0, "division": "silver", "provisional": true}),
        "api.md's starting standing"
    );
    assert_eq!(p["badges"], json!([]));
    assert_eq!(p["counters"]["games"], 0);
    assert_eq!(p["counters"]["computer_xp_today"], 0);
    assert_eq!(
        p["counters"].as_object().unwrap().len(),
        12,
        "api.md's twelve counters: {}",
        p["counters"]
    );
    api.stop().await;
}

// ---- the daily calendar -----------------------------------------------------

#[tokio::test]
async fn the_daily_calendar_pays_the_tables_days_in_turn_once_a_day() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    let mut expected_coins = 0;
    let mut xp = 0;
    for n in 0..8i64 {
        let (status, body) = api.post("/daily/claim", &token, json!({})).await;
        assert_eq!(status, 200, "claim {n}: {body}");
        let reward = table().daily_reward(n);
        assert_eq!(
            body["granted"],
            json!({"coins": reward.coins, "room_cards": reward.room_cards}),
            "old builds still read granted; claim {n} pays day {} of the loop",
            n % 7 + 1
        );
        assert!(body["next_claim_at"].is_string(), "old field kept");
        let daily = grants_of(&body, "daily");
        assert_eq!(daily.len(), 1, "one daily grant: {body}");
        assert_eq!(daily[0]["reward"]["xp"], reward.xp);
        expected_coins += reward.coins;
        let before = table().level_for_total_xp(xp).level;
        xp += reward.xp;
        for level in before + 1..=table().level_for_total_xp(xp).level {
            expected_coins += table().level_reward(level).coins;
        }
        assert_eq!(body["wallet"]["coins"], expected_coins, "claim {n}: {body}");
        assert_eq!(body["progress"]["daily"]["claims"], n + 1);
        assert_eq!(body["progress"]["daily"]["claimable"], false);

        let (status, again) = api.post("/daily/claim", &token, json!({})).await;
        assert_eq!(
            (status, again["error"].as_str()),
            (409, Some("already_claimed")),
            "once a day"
        );
        // A day passes.
        api.sql(
            "update daily_claims set day = day - 1 where user_id = $1",
            user,
        )
        .await;
        api.sql(
            "update progress set last_claim_day = last_claim_day - 1 where user_id = $1",
            user,
        )
        .await;
    }
    assert_eq!(
        api.entries(&format!("daily:{user}:1")).await,
        1,
        "api.md's key daily:{{n}}, scoped to the account"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_claim_under_the_old_flat_bonus_counts_as_a_day_of_the_loop() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    sqlx::query("insert into daily_claims (user_id, day) values ($1, current_date - 1)")
        .bind(user)
        .execute(&api.pool)
        .await
        .unwrap();
    let (status, body) = api.post("/daily/claim", &token, json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["granted"]["coins"],
        table().daily_reward(1).coins,
        "the second claim ever pays day 2"
    );
    api.stop().await;
}

#[tokio::test]
async fn concurrent_daily_claims_pay_one_day() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let answers = join_all((0..8).map(|_| api.post("/daily/claim", &token, json!({})))).await;
    let ok = answers.iter().filter(|(s, _)| *s == 200).count();
    let refused = answers
        .iter()
        .filter(|(s, b)| *s == 409 && b["error"] == "already_claimed")
        .count();
    assert_eq!((ok, refused), (1, 7), "{answers:?}");
    assert_eq!(api.coins(&token).await, table().daily_reward(0).coins);
    api.stop().await;
}

// ---- the free chest ---------------------------------------------------------

#[tokio::test]
async fn the_free_chest_opens_what_is_banked_and_refills_on_its_clock() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    let (status, body) = api.post("/chest/free/open", &token, json!({})).await;
    assert_eq!(status, 200, "{body}");
    let chest = grants_of(&body, "free_chest");
    let contents = &table().free_chest.contents;
    assert_eq!(chest.len(), 1);
    assert_eq!(
        (&chest[0]["reward"]["coins"], &chest[0]["reward"]["xp"]),
        (&json!(contents.coins), &json!(contents.xp)),
        "the table's fixed contents"
    );
    assert_eq!(body["progress"]["free_chest"]["banked"], 0);

    let (status, body) = api.post("/chest/free/open", &token, json!({})).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("nothing_banked"))
    );

    // Three cooldowns pass: the bank fills to two and stops there.
    api.sql(
        "update progress set chest_next_at = now() - interval '17 hours' where user_id = $1",
        user,
    )
    .await;
    assert_eq!(api.progress(&token).await["free_chest"]["banked"], 2);
    for _ in 0..2 {
        let (status, body) = api.post("/chest/free/open", &token, json!({})).await;
        assert_eq!(status, 200, "{body}");
    }
    let (status, _) = api.post("/chest/free/open", &token, json!({})).await;
    assert_eq!(status, 409, "two banked, two opened");
    assert_eq!(
        api.entries(&format!("chest:{user}:3")).await,
        1,
        "api.md's key chest:{{n}}"
    );
    api.stop().await;
}

#[tokio::test]
async fn concurrent_chest_opens_open_only_what_is_banked() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let answers = join_all((0..6).map(|_| api.post("/chest/free/open", &token, json!({})))).await;
    let ok = answers.iter().filter(|(s, _)| *s == 200).count();
    assert_eq!(ok, 1, "one chest was banked: {answers:?}");
    assert_eq!(api.coins(&token).await, table().free_chest.contents.coins);
    api.stop().await;
}

// ---- missions ---------------------------------------------------------------

#[tokio::test]
async fn a_mission_pays_its_coins_and_xp_once_and_only_when_complete() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    let todays = table().missions_for_day(today());
    let mission = todays[0];
    let not_today = table()
        .mission_pool
        .iter()
        .find(|m| !todays.iter().any(|t| t.id == m.id))
        .expect("the pool is larger than a day");

    let (status, body) = api
        .post("/missions/claim", &token, json!({"id": not_today.id}))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (404, Some("no_such_mission")),
        "not one of today's"
    );
    let (status, body) = api
        .post("/missions/claim", &token, json!({"id": mission.id}))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("not_complete"))
    );

    sqlx::query(
        "insert into mission_progress (user_id, day, mission_id, progress) values ($1, $2, $3, $4)",
    )
    .bind(user)
    .bind(today() as i32)
    .bind(&mission.id)
    .bind(mission.target as i32)
    .execute(&api.pool)
    .await
    .unwrap();
    let answers =
        join_all((0..4).map(|_| api.post("/missions/claim", &token, json!({"id": mission.id}))))
            .await;
    let paid: Vec<&Value> = answers
        .iter()
        .filter(|(s, _)| *s == 200)
        .map(|(_, b)| b)
        .collect();
    assert_eq!(paid.len(), 1, "claimed at once, paid once: {answers:?}");
    assert!(
        answers
            .iter()
            .filter(|(s, _)| *s != 200)
            .all(|(s, b)| *s == 409 && b["error"] == "already_claimed"),
        "{answers:?}"
    );
    let grant = grants_of(paid[0], "mission");
    let reward = table().mission_reward(&mission.id).unwrap();
    assert_eq!(
        (&grant[0]["reward"]["coins"], &grant[0]["reward"]["xp"]),
        (&json!(reward.coins), &json!(reward.xp)),
        "its own coins plus the table's mission XP"
    );
    let listed = paid[0]["progress"]["missions"]["list"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == mission.id.as_str())
        .unwrap();
    assert_eq!(listed["claimed"], true);
    assert_eq!(
        api.entries(&format!("mission:{user}:{}:{}", today(), mission.id))
            .await,
        1,
        "api.md's key mission:{{day}}:{{id}}"
    );
    api.stop().await;
}

// ---- the Journey ------------------------------------------------------------

#[tokio::test]
async fn a_stages_real_solution_earns_three_stars_and_each_tier_pays_once() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    let stage = three_star_stage();
    let claim = json!({"stage_id": stage.id, "rules": NEWEST, "shots": shots(&stage.solution)});
    let (status, body) = api.post("/journey/verify", &token, claim.clone()).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["stars"], 3);
    let stars = grants_of(&body, "stage");
    assert_eq!(stars.len(), 3, "one grant per star tier: {body}");
    assert_eq!(
        sources(&body),
        ["stage", "stage", "stage", "level_up"],
        "120 XP from nothing is level 2, paid with the stars"
    );
    for (n, grant) in stars.iter().enumerate() {
        let reward = table().stage_star_reward(n as u32 + 1);
        assert_eq!(
            (&grant["reward"]["coins"], &grant["reward"]["xp"]),
            (&json!(reward.coins), &json!(reward.xp)),
            "star {}",
            n + 1
        );
    }
    assert_eq!(body["progress"]["journey"]["stars"][&stage.id], 3);
    assert_eq!(
        body["progress"]["level"]["xp_total"],
        (1..=3)
            .map(|n| table().stage_star_reward(n).xp)
            .sum::<i64>()
    );
    assert_eq!(
        api.entries(&format!("stage:{user}:{}:star3", stage.id))
            .await,
        1
    );

    let (status, again) = api.post("/journey/verify", &token, claim).await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["stars"], 3);
    assert!(
        grants_of(&again, "stage").is_empty(),
        "stars already held are not paid again: {again}"
    );
    api.stop().await;
}

#[tokio::test]
async fn concurrent_verifications_of_one_stage_pay_its_stars_once() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let stage = three_star_stage();
    let claim = json!({"stage_id": stage.id, "rules": NEWEST, "shots": shots(&stage.solution)});
    let answers =
        join_all((0..5).map(|_| api.post("/journey/verify", &token, claim.clone()))).await;
    assert!(answers.iter().all(|(s, _)| *s == 200), "{answers:?}");
    let paid: usize = answers
        .iter()
        .map(|(_, b)| grants_of(b, "stage").len())
        .sum();
    assert_eq!(paid, 3, "three tiers, paid once between them");
    let p = api.progress(&token).await;
    assert_eq!(
        p["level"]["xp_total"],
        (1..=3)
            .map(|n| table().stage_star_reward(n).xp)
            .sum::<i64>()
    );
    api.stop().await;
}

#[tokio::test]
async fn a_truncated_solution_earns_fewer_stars_or_is_not_won() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let stage = journey()
        .stages()
        .find(|s| s.solution.len() >= 2)
        .expect("a stage whose solution takes two strikes or more");
    let short = &stage.solution[..stage.solution.len() - 1];
    let (status, body) = api
        .post(
            "/journey/verify",
            &token,
            json!({"stage_id": stage.id, "rules": NEWEST, "shots": shots(short)}),
        )
        .await;
    match replay(stage, short).unwrap().status {
        ChallengeStatus::Won { stars } => {
            assert_eq!((status, body["stars"].as_u64()), (200, Some(stars.into())));
        }
        ChallengeStatus::Playing => assert_eq!(
            (status, body["error"].as_str(), body["reason"].as_str()),
            (422, Some("not_won"), Some("incomplete")),
            "{body}"
        ),
        ChallengeStatus::Failed { reason } => assert_eq!(
            (status, body["error"].as_str(), &body["reason"]),
            (422, Some("not_won"), &serde_json::to_value(reason).unwrap()),
            "{body}"
        ),
    }
    assert!(
        status != 200 || body["stars"].as_u64() < Some(3),
        "a truncated solution never earns full marks: {body}"
    );
    if status != 200 {
        assert_eq!(
            api.progress(&token).await["level"]["xp_total"],
            0,
            "a stage not won pays nothing"
        );
    }
    api.stop().await;
}

#[tokio::test]
async fn garbage_strikes_are_refused_with_their_index_and_reason() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let stage = journey().stages().next().unwrap();
    let garbage = json!({"place": 0, "dir_x": 0, "dir_y": -5, "power": 5000});
    let (status, body) = api
        .post(
            "/journey/verify",
            &token,
            json!({"stage_id": stage.id, "rules": NEWEST, "shots": [garbage]}),
        )
        .await;
    assert_eq!(
        (
            status,
            body["error"].as_str(),
            &body["index"],
            body["reason"].as_str()
        ),
        (422, Some("bad_shot"), &json!(0), Some("bad_power")),
        "{body}"
    );

    // A refused strike after a good one names its own index.
    let two = journey()
        .stages()
        .find(|s| {
            s.solution.len() >= 2
                && matches!(
                    replay(s, &s.solution[..1]).map(|st| st.status),
                    Ok(ChallengeStatus::Playing)
                )
        })
        .unwrap();
    let off = json!({"place": 99_999_999_999i64, "dir_x": 0, "dir_y": 1000, "power": 500});
    let (status, body) = api
        .post(
            "/journey/verify",
            &token,
            json!({"stage_id": two.id, "rules": NEWEST, "shots": [two.solution[0], off]}),
        )
        .await;
    assert_eq!(
        (
            status,
            body["error"].as_str(),
            &body["index"],
            body["reason"].as_str()
        ),
        (422, Some("bad_shot"), &json!(1), Some("off_baseline")),
        "{body}"
    );

    let (status, body) = api
        .post(
            "/journey/verify",
            &token,
            json!({"stage_id": "99-1", "rules": NEWEST, "shots": []}),
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (404, Some("no_such_stage"))
    );
    let (status, body) = api
        .post(
            "/journey/verify",
            &token,
            json!({"stage_id": stage.id, "rules": NEWEST, "shots": []}),
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str(), body["reason"].as_str()),
        (422, Some("not_won"), Some("incomplete")),
        "no strikes win nothing"
    );
    assert_eq!(api.progress(&token).await["level"]["xp_total"], 0);
    api.stop().await;
}

#[tokio::test]
async fn a_checkpoint_needs_its_stage_cleared_and_pays_once() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    for not_one in ["1-1", "99-4"] {
        let (status, body) = api
            .post("/journey/checkpoint", &token, json!({"stage_id": not_one}))
            .await;
        assert_eq!(
            (status, body["error"].as_str()),
            (404, Some("not_a_checkpoint")),
            "{not_one}"
        );
    }
    let (status, body) = api
        .post("/journey/checkpoint", &token, json!({"stage_id": "1-4"}))
        .await;
    assert_eq!((status, body["error"].as_str()), (409, Some("not_cleared")));

    let stage = won_stage("1-4");
    let (status, body) = api
        .post(
            "/journey/verify",
            &token,
            json!({"stage_id": "1-4", "rules": NEWEST, "shots": shots(&stage.solution)}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let answers = join_all(
        (0..3).map(|_| api.post("/journey/checkpoint", &token, json!({"stage_id": "1-4"}))),
    )
    .await;
    let paid: Vec<&Value> = answers
        .iter()
        .filter(|(s, _)| *s == 200)
        .map(|(_, b)| b)
        .collect();
    assert_eq!(paid.len(), 1, "{answers:?}");
    assert!(
        answers
            .iter()
            .filter(|(s, _)| *s != 200)
            .all(|(s, b)| *s == 409 && b["error"] == "already_claimed")
    );
    let checkpoint = &table().checkpoint_reward(4).unwrap().reward;
    let grant = grants_of(paid[0], "checkpoint");
    assert_eq!(
        (&grant[0]["reward"]["coins"], &grant[0]["reward"]["xp"]),
        (&json!(checkpoint.coins), &json!(checkpoint.xp))
    );
    assert_eq!(
        paid[0]["progress"]["journey"]["checkpoints"],
        json!(["1-4"])
    );
    assert_eq!(api.entries(&format!("checkpoint:{user}:1-4")).await, 1);
    api.stop().await;
}

#[tokio::test]
async fn the_last_checkpoint_of_a_chapter_unlocks_its_board() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let chapter = &journey().chapters[0];
    let last = chapter.stages.last().unwrap();
    assert!(
        table()
            .checkpoint_reward(chapter.stages.len() as u32)
            .is_some_and(|c| c.chapter_board),
        "progression.json's last checkpoint carries the chapter board"
    );
    let stage = won_stage(&last.id);
    let (status, _) = api
        .post(
            "/journey/verify",
            &token,
            json!({"stage_id": last.id, "rules": NEWEST, "shots": shots(&stage.solution)}),
        )
        .await;
    assert_eq!(status, 200);
    let (status, body) = api
        .post("/journey/checkpoint", &token, json!({"stage_id": last.id}))
        .await;
    assert_eq!(status, 200, "{body}");
    let grant = grants_of(&body, "checkpoint");
    assert!(
        grant[0]["reward"]["items"]
            .as_array()
            .unwrap()
            .contains(&json!(chapter.board)),
        "the chapter's board is granted: {body}"
    );
    let (_, me) = api.call("GET", "/me", Some(&token), None).await;
    assert!(
        me["inventory"]
            .as_array()
            .unwrap()
            .contains(&json!(chapter.board)),
        "{me}"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_chapter_board_earned_on_the_journey_can_be_worn() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    // Chapter 2's board. The chapter boards are listed as items in
    // progression.json too (so the shop's equip check knows them).
    let chapter = &journey().chapters[1];
    let last = chapter.stages.last().unwrap();
    let stage = won_stage(&last.id);
    let (status, body) = api
        .post(
            "/journey/verify",
            &token,
            json!({"stage_id": last.id, "rules": NEWEST, "shots": shots(&stage.solution)}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = api
        .post("/journey/checkpoint", &token, json!({"stage_id": last.id}))
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = api
        .post(
            "/shop/equip",
            &token,
            json!({"slot": "board", "item_id": chapter.board}),
        )
        .await;
    assert_eq!(
        status, 200,
        "a board the Journey granted is a board the player can use: {body}"
    );
    assert_eq!(body["equipped"]["board"], json!(chapter.board));
    api.stop().await;
}

// ---- offline game reports ---------------------------------------------------

fn report(local_id: &str, won: bool, pieces: i64) -> Value {
    json!({"local_id": local_id, "kind": "computer", "won": won, "pieces": pieces, "queens": 0,
           "cushion_pots": 0, "multi_pots": 0, "clean_sweep": false, "shots": 12,
           "computer_level": 4, "fouled": false})
}

#[tokio::test]
async fn computer_games_pay_xp_until_the_days_cap() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let cap = table().xp.computer_daily_cap;
    let mut earned = 0;
    for k in 0..6 {
        let (status, body) = api
            .post("/games/report", &token, report(&format!("g{k}"), true, 4))
            .await;
        assert_eq!(status, 200, "{body}");
        let xp = table().xp.computer_win + 4 * table().xp.own_piece;
        let paid = xp.min(cap - earned);
        earned += paid;
        let matched = grants_of(&body, "match");
        if paid > 0 {
            assert_eq!(matched[0]["reward"]["xp"], paid, "game {k}: {body}");
        } else {
            assert!(matched.is_empty(), "past the cap a game pays no XP: {body}");
        }
        assert_eq!(body["progress"]["counters"]["computer_xp_today"], earned);
    }
    assert_eq!(earned, cap, "six games of 50 reach the 150 cap");
    let p = api.progress(&token).await;
    assert_eq!(p["counters"]["games"], 6);
    assert_eq!(p["counters"]["wins"], 6);
    assert_eq!(p["counters"]["pieces"], 24);
    api.stop().await;
}

#[tokio::test]
async fn a_reports_counts_are_clamped_to_one_games_worth() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let wild = json!({"local_id": "wild", "kind": "computer", "won": true, "pieces": 500,
                      "queens": 9, "cushion_pots": 400, "multi_pots": 300, "clean_sweep": true,
                      "shots": 1_000_000});
    let (status, body) = api.post("/games/report", &token, wild).await;
    assert_eq!(status, 200, "{body}");
    let c = &body["progress"]["counters"];
    assert_eq!((&c["pieces"], &c["queens"]), (&json!(19), &json!(1)), "{c}");
    assert_eq!(c["cushion_pots"], 19);
    assert_eq!(c["multi_pots"], 9);
    assert_eq!(c["clean_sweeps"], 1);
    api.stop().await;
}

#[tokio::test]
async fn a_replayed_report_answers_with_its_first_grants_and_pays_nothing_more() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let (status, first) = api
        .post("/games/report", &token, report("same", true, 9))
        .await;
    assert_eq!(status, 200, "{first}");
    let coins = api.coins(&token).await;
    let (status, again) = api
        .post("/games/report", &token, report("same", true, 9))
        .await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(
        again["grants"], first["grants"],
        "the first answer's grants"
    );
    assert_eq!(
        again["progress"]["level"]["xp_total"], first["progress"]["level"]["xp_total"],
        "and no XP the second time"
    );
    assert_eq!(again["progress"]["counters"]["games"], 1);
    assert_eq!(api.coins(&token).await, coins);
    api.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_reports_of_one_game_count_it_once() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    let answers =
        join_all((0..8).map(|_| api.post("/games/report", &token, report("burst", true, 9)))).await;
    assert!(answers.iter().all(|(s, _)| *s == 200), "{answers:?}");
    let firsts: Vec<&Value> = answers.iter().map(|(_, b)| &b["grants"]).collect();
    assert!(
        firsts.iter().all(|g| *g == firsts[0]),
        "every copy answers with the one result"
    );
    let p = api.progress(&token).await;
    assert_eq!(p["counters"]["games"], 1, "counted once");
    let xp = table().xp.computer_win + table().xp.match_bonus_cap.min(9 * table().xp.own_piece);
    assert_eq!(p["level"]["xp_total"], xp);
    assert_eq!(api.entries(&format!("match:{user}:report:burst")).await, 1);
    api.stop().await;
}

#[tokio::test]
async fn a_report_moves_todays_missions() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let mut game = report("m1", true, 7);
    game["queens"] = json!(1);
    let (status, body) = api.post("/games/report", &token, game).await;
    assert_eq!(status, 200, "{body}");
    for m in body["progress"]["missions"]["list"].as_array().unwrap() {
        let def = table().mission(m["id"].as_str().unwrap()).unwrap();
        let moved: i64 = match def.metric.as_str() {
            "games" | "wins" | "queens" | "clean_wins" => 1,
            "pieces" => 7,
            _ => 0,
        };
        assert_eq!(
            m["progress"],
            moved.min(i64::from(def.target)),
            "mission {} counts {}",
            def.id,
            def.metric
        );
    }
    api.stop().await;
}

#[tokio::test]
async fn pass_and_play_is_recorded_and_pays_nothing() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let mut game = report("pp", true, 9);
    game["kind"] = json!("pass_and_play");
    let (status, body) = api.post("/games/report", &token, game).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["grants"], json!([]));
    assert_eq!(body["progress"]["counters"]["games"], 0);
    assert_eq!(body["progress"]["level"]["xp_total"], 0);
    api.stop().await;
}

#[tokio::test]
async fn a_malformed_report_is_refused() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let mut online = report("x", true, 1);
    online["kind"] = json!("online");
    let (status, body) = api.post("/games/report", &token, online).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("bad_kind")),
        "online games settle on the server"
    );
    let (status, body) = api
        .post("/games/report", &token, report("  ", true, 1))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("bad_local_id"))
    );
    let long = "x".repeat(129);
    let (status, _) = api
        .post("/games/report", &token, report(&long, true, 1))
        .await;
    assert_eq!(status, 400);
    api.stop().await;
}

#[tokio::test]
async fn a_malformed_body_is_answered_with_error_and_message() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let json = Some("application/json");
    let report = "/games/report";
    let cases: [(&str, Option<&str>, &'static str, u16); 12] = [
        (
            report,
            json,
            r#"{"local_id":"a","kind":"computer","won":true,"pieces":1e30}"#,
            422,
        ),
        (
            report,
            json,
            r#"{"local_id":"a","kind":"computer","won":true,"pieces":3.5}"#,
            422,
        ),
        (
            report,
            json,
            r#"{"local_id":"a","kind":"computer","won":true,"pieces":"19"}"#,
            422,
        ),
        (
            report,
            json,
            r#"{"local_id":"a","kind":null,"won":true}"#,
            422,
        ),
        (report, json, r#"{"local_id":"a","kind":"computer"}"#, 422),
        (report, json, "this is not json", 400),
        (
            report,
            None,
            r#"{"local_id":"a","kind":"computer","won":true}"#,
            415,
        ),
        (
            "/journey/verify",
            json,
            r#"{"stage_id":"1-1","shots":[{"place":0,"dir_y":1000,"power":500}]}"#,
            422,
        ),
        ("/missions/claim", json, "{}", 422),
        ("/career/result", json, r#"{"local_id":"a"}"#, 422),
        ("/shop/buy", json, "[", 400),
        ("/rooms", json, r#"{"seats":"two","mode":"classic"}"#, 422),
    ];
    for (path, content_type, body, expected) in cases {
        let (status, answered_as, answer) = api.post_raw(path, &token, content_type, body).await;
        assert_eq!(status, expected, "{path} {body}: {answer}");
        assert!(
            answered_as.starts_with("application/json"),
            "{path} {body}: api.md's errors are always JSON, got {answered_as:?}"
        );
        assert_eq!(
            answer["error"], "bad_request",
            "{path} {body}: every error is {{error, message}}: {answer}"
        );
        assert!(
            answer["message"].as_str().is_some_and(|m| !m.is_empty()),
            "{path} {body}: the message says what was wrong: {answer}"
        );
    }
    api.stop().await;
}

// ---- levels -----------------------------------------------------------------

#[tokio::test]
async fn a_report_that_crosses_two_levels_grants_both() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    // One XP short of level 2, with District open: a title is worth 150 XP,
    // which carries the player past both level 2 (61) and level 3 (187).
    api.set_xp(&token, user, 60).await;
    for k in 1..=6 {
        sqlx::query("insert into career_wins (user_id, event_id) values ($1, $2)")
            .bind(user)
            .bind(format!("street-{k}"))
            .execute(&api.pool)
            .await
            .unwrap();
    }
    let (status, body) = api
        .post(
            "/career/result",
            &token,
            json!({"local_id": "title-1", "event_id": "d1"}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let levels: Vec<(&Value, &Value)> = grants_of(&body, "level_up")
        .iter()
        .map(|g| (&g["title"], &g["reward"]["coins"]))
        .collect();
    assert_eq!(
        levels,
        vec![
            (&json!("Level 2!"), &json!(table().level_reward(2).coins)),
            (&json!("Level 3!"), &json!(table().level_reward(3).coins)),
        ],
        "both levels crossed are paid: {body}"
    );
    assert_eq!(body["progress"]["level"]["level"], 3);
    let (status, again) = api
        .post(
            "/career/result",
            &token,
            json!({"local_id": "title-1", "event_id": "d1"}),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        again["grants"], body["grants"],
        "a replay is the first answer"
    );
    assert_eq!(
        api.entries(&format!("levelup:{user}:3")).await,
        1,
        "api.md's key levelup:{{L}}"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_level_reward_item_can_be_equipped() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    let level = 4;
    let item = table().level_reward(level).items[0].clone();
    // One XP short of the level, then a computer win.
    api.set_xp(&token, user, table().total_xp_to_reach(level) - 1)
        .await;
    let (status, body) = api
        .post("/games/report", &token, report("lvl", true, 0))
        .await;
    assert_eq!(status, 200, "{body}");
    let up = grants_of(&body, "level_up");
    assert!(
        up.iter().any(|g| g["reward"]["items"]
            .as_array()
            .unwrap()
            .contains(&json!(item))),
        "level {level} grants {item}: {body}"
    );
    let (status, body) = api
        .post(
            "/shop/equip",
            &token,
            json!({"slot": "striker", "item_id": item}),
        )
        .await;
    assert_eq!(status, 200, "an earned cosmetic is wearable: {body}");
    assert_eq!(body["equipped"]["striker"], json!(item));
    api.stop().await;
}

// ---- the career -------------------------------------------------------------

async fn win(api: &Api, token: &str, event: &str) -> (u16, Value) {
    api.post(
        "/career/result",
        token,
        json!({"local_id": format!("run-{event}-{}", Uuid::new_v4().simple()), "event_id": event}),
    )
    .await
}

#[tokio::test]
async fn a_championship_is_refused_before_five_titles() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    let (status, body) = win(&api, &token, "district-champ").await;
    assert_eq!(
        (status, body["error"].as_str(), body["needs"].as_str()),
        (409, Some("locked"), Some("street-6")),
        "District is closed until the Street boss falls: {body}"
    );
    let (status, body) = win(&api, &token, "street-2").await;
    assert_eq!(
        (status, body["needs"].as_str()),
        (409, Some("street-1")),
        "Street matches open one after another"
    );

    for k in 1..=6 {
        let (status, body) = win(&api, &token, &format!("street-{k}")).await;
        assert_eq!(status, 200, "street-{k}: {body}");
        assert_eq!(grants_of(&body, "career").len(), 1);
    }
    let badges = api.progress(&token).await["badges"].clone();
    assert!(
        badges
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["id"] == "street_king"),
        "beating the Street boss earns its badge: {badges}"
    );
    for k in 1..=4 {
        let (status, _) = win(&api, &token, &format!("d{k}")).await;
        assert_eq!(status, 200);
    }
    let (status, body) = win(&api, &token, "district-champ").await;
    assert_eq!(
        (status, body["error"].as_str(), body["needs"].as_str()),
        (409, Some("locked"), Some("5 district titles")),
        "four titles are one short: {body}"
    );
    let (status, _) = win(&api, &token, "d8").await;
    assert_eq!(status, 200, "any five titles qualify");
    let (status, body) = win(&api, &token, "district-champ").await;
    assert_eq!(status, 200, "{body}");
    let champion = grants_of(&body, "career");
    assert_eq!(champion.len(), 1);
    assert_eq!(champion[0]["reward"]["coins"], 1000);
    assert_eq!(
        champion[0]["reward"]["items"],
        json!(["board.chennai", "striker.district"])
    );
    assert_eq!(
        champion[0]["badge"], "district_champion",
        "the championship's badge rides on its grant"
    );
    let p = &body["progress"];
    assert_eq!(p["career"]["won"].as_array().unwrap().len(), 12);
    assert_eq!(
        p["career"]["trophies"].as_array().unwrap().len(),
        6,
        "five titles and a championship; Street wins are not trophies"
    );
    assert_eq!(
        api.entries(&format!("career:{user}:district-champ")).await,
        1
    );
    assert_eq!(
        api.entries(&format!("badge:{user}:district_champion"))
            .await,
        1,
        "api.md's key badge:{{id}}"
    );
    api.stop().await;
}

#[tokio::test]
async fn an_event_already_won_answers_200_with_no_grants() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let (status, first) = api
        .post(
            "/career/result",
            &token,
            json!({"local_id": "a", "event_id": "street-1"}),
        )
        .await;
    assert_eq!(status, 200, "{first}");
    assert!(!grants_of(&first, "career").is_empty());
    let coins = api.coins(&token).await;
    let (status, repeat) = api
        .post(
            "/career/result",
            &token,
            json!({"local_id": "b", "event_id": "street-1"}),
        )
        .await;
    assert_eq!(status, 200, "{repeat}");
    assert_eq!(repeat["grants"], json!([]), "a title counts once");
    assert_eq!(api.coins(&token).await, coins);

    let (status, body) = api
        .post(
            "/career/result",
            &token,
            json!({"local_id": "c", "event_id": "no-such-event"}),
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (404, Some("no_such_event"))
    );
    let (status, body) = api
        .post(
            "/career/result",
            &token,
            json!({"local_id": "", "event_id": "street-2"}),
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("bad_local_id"))
    );
    api.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_results_for_one_event_pay_it_once() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    let answers = join_all((0..6).map(|k| {
        api.post(
            "/career/result",
            &token,
            json!({"local_id": format!("dup-{k}"), "event_id": "street-1"}),
        )
    }))
    .await;
    assert!(answers.iter().all(|(s, _)| *s == 200), "{answers:?}");
    let paid: usize = answers
        .iter()
        .map(|(_, b)| grants_of(b, "career").len())
        .sum();
    assert_eq!(paid, 1, "six phones report one win; it pays once");
    assert_eq!(api.entries(&format!("career:{user}:street-1")).await, 1);
    let reward = carrom_core::career::career()
        .grant_for("street-1", &Default::default())
        .unwrap();
    assert_eq!(api.coins(&token).await, reward.coins);
    api.stop().await;
}

// ---- online settlement ------------------------------------------------------

/// A two-seat Freestyle match `a` won against `b`, ended for `reason`, each
/// seat with its strikes and whether it left early. A quick match unless
/// `room`, which makes it a friendly room's.
fn match_between(
    a: Uuid,
    b: Uuid,
    reason: EndReason,
    seats: [(u32, bool); 2],
    room: bool,
) -> FinishedMatch {
    FinishedMatch {
        match_id: Uuid::new_v4(),
        mode: Mode::Freestyle,
        players: vec![a, b],
        winners: vec![a],
        reason,
        kind: if room {
            MatchKind::Friendly
        } else {
            MatchKind::Quick
        },
        room_id: room.then(Uuid::new_v4),
        shots: seats.iter().map(|s| s.0).sum(),
        final_hash: String::new(),
        started_at_ms: 0,
        sides: vec![0, 1],
        stats: seats
            .iter()
            .map(|&(shots, left)| SeatStats {
                shots,
                left,
                ..SeatStats::default()
            })
            .collect(),
    }
}

/// Settles `m` as the live server does: win coins for the winners unless
/// the match is void or does not pay.
async fn settle(api: &Api, m: &FinishedMatch) -> HashMap<Uuid, Settled> {
    let coins: HashMap<Uuid, i64> = if is_void(m) || !m.kind.pays() {
        HashMap::new()
    } else {
        m.winners.iter().map(|&w| (w, 50)).collect()
    };
    settle_match(&api.pool, m, &coins, chrono::Utc::now())
        .await
        .expect("settle")
}

fn online_xp(won: bool, shots: u32, first_win_today: bool) -> i64 {
    table()
        .game_xp(&GameXpInput {
            kind: GameKind::Online,
            won,
            own_pieces: 0,
            queens: 0,
            shots,
            first_win_today,
            computer_xp_today: 0,
        })
        .total
}

#[tokio::test]
async fn a_win_handed_over_by_a_quit_earns_nothing_however_often_it_is_repeated() {
    let api = Api::start().await;
    let (winner_token, winner) = api.guest().await;
    for room in [false, true] {
        for _ in 0..3 {
            let (_, feeder) = api.guest().await;
            let m = match_between(
                winner,
                feeder,
                EndReason::Resigned,
                [(0, false), (0, true)],
                room,
            );
            let settled = settle(&api, &m).await;
            let won = &settled[&winner];
            assert!(
                won.grants.is_empty(),
                "room {room}: no XP, division or badge for a win nobody played: {:?}",
                won.grants
            );
            assert_eq!(won.rating, None, "room {room}: and no rating either");
            let lost = &settled[&feeder];
            assert!(lost.grants.is_empty(), "the quitter earns nothing either");
            assert_eq!(
                lost.rating.as_ref().map(|r| r.after < r.before),
                (!room).then_some(true),
                "room {room}: a quit in quick match still costs its rating, so leaving dodges nothing"
            );
        }
    }
    let p = api.progress(&winner_token).await;
    assert_eq!(p["level"]["xp_total"], 0, "{p}");
    assert_eq!(p["ranked"]["games"], 0, "{p}");
    assert_eq!(p["ranked"]["rating"], 1000, "{p}");
    assert_eq!(p["badges"], json!([]), "{p}");
    for counter in [
        "games",
        "wins",
        "online_games",
        "online_wins",
        "online_streak",
    ] {
        assert_eq!(p["counters"][counter], 0, "{counter}: {p}");
    }
    assert_eq!(
        api.coins(&winner_token).await,
        server::carrom::config::CarromConfig::default()
            .economy
            .welcome_coins,
        "the welcome coins and nothing more: no division reward"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_resignation_after_three_strikes_is_a_loss_not_a_quit() {
    let api = Api::start().await;
    let (a_token, a) = api.guest().await;
    let (b_token, b) = api.guest().await;
    let m = match_between(a, b, EndReason::Resigned, [(3, false), (3, true)], false);
    let settled = settle(&api, &m).await;
    let xp = |user: Uuid| {
        settled[&user]
            .grants
            .iter()
            .find(|g| g.source == "match")
            .map(|g| g.reward.xp)
    };
    assert_eq!(xp(a), Some(online_xp(true, 3, true)), "the win is paid");
    assert_eq!(
        xp(b),
        Some(online_xp(false, 3, false)),
        "and the loss: three strikes is a game"
    );
    assert!(settled[&a].rating.is_some() && settled[&b].rating.is_some());
    let pb = api.progress(&b_token).await;
    assert_eq!(pb["counters"]["online_games"], 1, "{pb}");
    let pa = api.progress(&a_token).await;
    assert_eq!(pa["counters"]["online_wins"], 1, "{pa}");
    api.stop().await;
}

#[tokio::test]
async fn a_short_loss_decided_on_the_board_still_counts_as_a_game() {
    let api = Api::start().await;
    let (_, a) = api.guest().await;
    let (b_token, b) = api.guest().await;
    // b struck once and never left: a cleared the board first.
    let m = match_between(a, b, EndReason::Finished, [(9, false), (1, false)], false);
    let settled = settle(&api, &m).await;
    let p = api.progress(&b_token).await;
    assert_eq!(
        p["counters"]["online_games"], 1,
        "a game played to the end is a game played, however short: {p}"
    );
    assert!(
        p["badges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|badge| badge["id"] == "online_debut"),
        "and it is the player's debut: {p}"
    );
    assert_eq!(
        p["level"]["xp_total"],
        online_xp(false, 1, false),
        "XP is carrom-core's game_xp, which pays a loss under three strikes nothing"
    );
    assert!(
        settled[&b].rating.is_some(),
        "the loss is rated like any other"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_division_pays_once_however_often_it_is_reached() {
    let api = Api::start().await;
    let (a_token, a) = api.guest().await;
    let (_, b) = api.guest().await;
    let game = |winner: Uuid, loser: Uuid| {
        match_between(
            winner,
            loser,
            EndReason::Finished,
            [(5, false), (5, false)],
            false,
        )
    };
    let rating = |s: &HashMap<Uuid, Settled>| s[&a].rating.clone().expect("ranked").after;

    let first = settle(&api, &game(a, b)).await;
    assert!(rating(&first) >= 1000, "a first win stays in Silver");
    assert_eq!(api.entries(&format!("division:{a}:silver")).await, 1);

    let mut lost = 0;
    while rating(&settle(&api, &game(b, a)).await) >= 1000 {
        lost += 1;
        assert!(lost < 10, "losses take a player below 1000");
    }
    let p = api.progress(&a_token).await;
    assert_eq!(p["ranked"]["division"], "bronze", "{p}");

    let mut won = 0;
    loop {
        let settled = settle(&api, &game(a, b)).await;
        assert!(
            settled[&a].grants.iter().all(|g| g.source != "division"),
            "Silver was paid already: {:?}",
            settled[&a].grants
        );
        if rating(&settled) >= 1000 {
            break;
        }
        won += 1;
        assert!(won < 10, "wins bring the player back");
    }
    assert_eq!(
        api.entries(&format!("division:{a}:silver")).await,
        1,
        "back in Silver, its reward is not paid twice"
    );
    assert_eq!(api.entries(&format!("badge:{a}:division_silver")).await, 1);
    api.stop().await;
}

// ---- the ledger -------------------------------------------------------------

#[tokio::test]
async fn grants_that_move_no_money_stay_out_of_the_wallets_history() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let stage = three_star_stage();
    let (status, _) = api
        .post(
            "/journey/verify",
            &token,
            json!({"stage_id": stage.id, "rules": NEWEST, "shots": shots(&stage.solution)}),
        )
        .await;
    assert_eq!(status, 200);
    let (_, wallet) = api.call("GET", "/wallet", Some(&token), None).await;
    assert!(
        wallet["recent"]
            .as_array()
            .unwrap()
            .iter()
            .all(|line| line["delta_coins"] != 0 || line["delta_room_cards"] != 0),
        "an XP-only star is not a line of coin history: {wallet}"
    );
    api.stop().await;
}

#[tokio::test]
async fn one_strike_that_pots_two_coins_earns_sharpshooter() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let badge = table()
        .badges
        .iter()
        .find(|b| b.event == "multi_pot")
        .expect("progression.json has a multi_pot badge");
    let mut game = report("one-multi", true, 6);
    game["multi_pots"] = json!(1);
    let (status, body) = api.post("/games/report", &token, game).await;
    assert_eq!(status, 200, "{body}");
    let badges: Vec<&str> = grants_of(&body, "badge")
        .iter()
        .filter_map(|g| g["badge"].as_str())
        .collect();
    assert!(
        badges.contains(&badge.id.as_str()),
        "\"{}\" counts coins on one strike, so a single multi-pot earns {}, as the phone shows it: {body}",
        badge.text,
        badge.id
    );
    api.stop().await;
}

#[tokio::test]
async fn a_game_without_a_multi_pot_earns_no_sharpshooter() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let (status, body) = api
        .post("/games/report", &token, report("no-multi", true, 6))
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(
        grants_of(&body, "badge").is_empty(),
        "no strike kept two coins, so no multi_pot badge: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn every_account_is_welcomed_once_even_when_its_first_calls_race() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let (a, b) = tokio::join!(
        api.call("GET", "/progress", Some(&token), None),
        api.call("GET", "/progress", Some(&token), None)
    );
    assert_eq!((a.0, b.0), (200, 200), "{} {}", a.1, b.1);
    let welcomes = [&a.1, &b.1]
        .iter()
        .filter(|body| {
            body["grants"]
                .as_array()
                .is_some_and(|g| g.iter().any(|x| x["source"] == "welcome"))
        })
        .count();
    assert_eq!(
        welcomes, 1,
        "exactly one answer celebrates the welcome: {} {}",
        a.1, b.1
    );
    assert_eq!(
        api.coins(&token).await,
        server::carrom::config::CarromConfig::default()
            .economy
            .welcome_coins,
        "the welcome coins are paid once"
    );
    let (_, again) = api.call("GET", "/progress", Some(&token), None).await;
    assert!(
        again.get("grants").is_none(),
        "a later call carries no welcome: {again}"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_phone_is_welcomed_once_however_many_accounts_it_makes() {
    let api = Api::start().await;
    let phone = "ab".repeat(32);
    let mut tokens = Vec::new();
    for n in 0..2 {
        let (status, body) = api
            .call(
                "POST",
                "/auth/exchange",
                None,
                Some(json!({"provider": "device", "token": format!("reinstall-{n}-{}", Uuid::new_v4().simple()),
                            "age_bracket": "adult", "device_fingerprint": phone})),
            )
            .await;
        assert_eq!(status, 200, "{body}");
        tokens.push(body["access_token"].as_str().unwrap().to_owned());
    }
    let (_, first) = api.call("GET", "/progress", Some(&tokens[0]), None).await;
    assert!(
        first["grants"].is_array(),
        "the phone's first account is welcomed: {first}"
    );
    let (_, second) = api.call("GET", "/progress", Some(&tokens[1]), None).await;
    assert!(
        second.get("grants").is_none(),
        "a second account on the same phone is not: {second}"
    );
    assert_eq!(
        api.coins(&tokens[1]).await,
        0,
        "reinstalling farms no welcome coins"
    );
    api.stop().await;
}

// ---- friendly rooms (owner, 21 October 2026) ----------------------------------

/// Asserts a player's progress is a new player's: a friendly moved none of it.
fn assert_untouched(p: &Value, why: &str) {
    assert_eq!(p["level"]["xp_total"], 0, "{why}: no XP: {p}");
    assert_eq!(p["level"]["level"], 1, "{why}: no level-up: {p}");
    assert_eq!(p["badges"], json!([]), "{why}: no badge: {p}");
    assert_eq!(p["ranked"]["games"], 0, "{why}: unrated: {p}");
    assert_eq!(p["ranked"]["rating"], 1000, "{why}: unrated: {p}");
    for (counter, value) in p["counters"].as_object().unwrap() {
        assert_eq!(value, 0, "{why}: {counter} counts nothing: {p}");
    }
    for mission in p["missions"]["list"].as_array().unwrap() {
        assert_eq!(mission["progress"], 0, "{why}: no mission moves: {mission}");
    }
}

#[tokio::test]
async fn a_friendly_room_game_grants_no_xp_coins_or_counters() {
    let api = Api::start().await;
    for reason in [EndReason::Finished, EndReason::Resigned] {
        let (a_token, a) = api.guest().await;
        let (b_token, b) = api.guest().await;
        // A real game: both stayed for five strikes, so neither quit and the
        // match is not void. Only the friendly rule can stop it paying.
        let mut m = match_between(
            a,
            b,
            reason,
            [(5, false), (5, reason != EndReason::Finished)],
            true,
        );
        m.stats[0].own_pieces = 9;
        m.stats[0].queens = 1;
        m.stats[0].multi_pots = 2;
        assert!(!is_void(&m), "{reason:?}: a game both players played");
        // The first progress read pays the welcome; take it before measuring.
        api.progress(&a_token).await;
        api.progress(&b_token).await;
        let welcome = (api.coins(&a_token).await, api.coins(&b_token).await);

        let settled = settle(&api, &m).await;
        for user in [a, b] {
            assert_eq!(
                settled[&user],
                Settled::default(),
                "{reason:?}: a friendly pays no XP, win coins, level-up, badge or rating"
            );
        }
        assert_untouched(&api.progress(&a_token).await, "the friendly's winner");
        assert_untouched(&api.progress(&b_token).await, "the friendly's loser");
        assert_eq!(
            (api.coins(&a_token).await, api.coins(&b_token).await),
            welcome,
            "{reason:?}: nobody's coins moved"
        );
        for user in [a, b] {
            for key in [
                format!("match:{user}:{}", m.match_id),
                format!("levelup:{user}:2"),
            ] {
                assert_eq!(api.entries(&key).await, 0, "{reason:?}: no {key} entry");
            }
        }
    }
    api.stop().await;
}

#[tokio::test]
async fn a_friendly_room_game_neither_ends_a_streak_nor_spends_the_first_win_bonus() {
    let api = Api::start().await;
    let (a_token, a) = api.guest().await;
    let (_, b) = api.guest().await;
    let game = |winner, loser, room| {
        match_between(
            winner,
            loser,
            EndReason::Finished,
            [(5, false), (5, false)],
            room,
        )
    };
    // A friendly win first: it must leave the day's first-win bonus unspent.
    settle(&api, &game(a, b, true)).await;
    let ranked = settle(&api, &game(a, b, false)).await;
    let xp = ranked[&a]
        .grants
        .iter()
        .find(|g| g.source == "match")
        .map(|g| g.reward.xp);
    assert_eq!(
        xp,
        Some(online_xp(true, 5, true)),
        "the day's first quick-match win still has its bonus after a friendly win"
    );
    // A friendly loss after it must leave the streak alone.
    settle(&api, &game(b, a, true)).await;
    let p = api.progress(&a_token).await;
    assert_eq!(
        p["counters"]["online_streak"], 1,
        "a friendly loss does not end the online streak: {p}"
    );
    assert_eq!(
        (&p["counters"]["online_games"], &p["counters"]["games"]),
        (&json!(1), &json!(1)),
        "only the quick match counts as a game played: {p}"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_friendly_room_game_settles_once_and_a_late_game_over_finds_nothing_to_show() {
    let api = Api::start().await;
    let (_, a) = api.guest().await;
    let (_, b) = api.guest().await;
    let m = match_between(a, b, EndReason::Finished, [(5, false), (5, false)], true);
    assert_eq!(
        settle(&api, &m).await.len(),
        2,
        "both players are marked settled"
    );
    assert!(
        settle(&api, &m).await.is_empty(),
        "a second settlement is a no-op"
    );
    let late = server::carrom::progress::match_result(&api.pool, m.match_id, a)
        .await
        .unwrap();
    assert_eq!(
        late,
        Some(Settled::default()),
        "a player away at the end gets a game_over with no rewards, rating or grants"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_tournament_room_game_settles_like_a_friendly() {
    let api = Api::start().await;
    let (a_token, a) = api.guest().await;
    let (_, b) = api.guest().await;
    let mut m = match_between(a, b, EndReason::Finished, [(5, false), (5, false)], true);
    m.kind = MatchKind::Tournament;
    let settled = settle(&api, &m).await;
    assert_eq!(
        settled[&a],
        Settled::default(),
        "a tournament match pays like a friendly: nothing (owner, 21 October 2026)"
    );
    assert_untouched(&api.progress(&a_token).await, "a tournament match's winner");
    api.stop().await;
}

// ---- rules versions -----------------------------------------------------

const RULES_ONE: u32 = carrom_core_v1::params::RULES_VERSION;

/// A rules-1 stage the live tables also have, whose stored rules-1 solution
/// wins it on carrom-core-v1, and the stars that replay gives.
fn rules_one_win() -> (&'static carrom_core_v1::challenge::Stage, u8) {
    carrom_core_v1::challenge::journey()
        .stages()
        .filter(|s| journey().stage(&s.id).is_some())
        .find_map(
            |s| match carrom_core_v1::challenge::replay(s, &s.solution).map(|st| st.status) {
                Ok(carrom_core_v1::challenge::ChallengeStatus::Won { stars }) => Some((s, stars)),
                _ => None,
            },
        )
        .expect("rules 1 has a stage its own solution wins")
}

#[tokio::test]
async fn a_claim_that_names_no_version_is_replayed_on_rules_one() {
    let api = Api::start().await;
    let (token, user) = api.guest().await;
    let (stage, stars) = rules_one_win();
    // As a build from before versions queued it: no `rules`.
    let claim =
        json!({"stage_id": stage.id, "shots": serde_json::to_value(&stage.solution).unwrap()});
    let (status, body) = api.post("/journey/verify", &token, claim).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["rules"],
        json!(RULES_ONE),
        "replayed by carrom-core-v1, on rules 1's own layout: {body}"
    );
    assert_eq!(
        body["stars"],
        json!(stars),
        "the stars are rules 1's own replay's, never re-scored on the live stage"
    );
    assert_eq!(
        api.entries(&format!("stage:{user}:{}:star1", stage.id))
            .await,
        1,
        "and paid from the live tables, under the stage's id"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_claim_tagged_rules_one_is_replayed_on_rules_one_and_one_tagged_newest_on_the_newest() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let (stage, stars) = rules_one_win();
    let rules_one = json!({
        "stage_id": stage.id,
        "rules": RULES_ONE,
        "shots": serde_json::to_value(&stage.solution).unwrap(),
    });
    let (status, body) = api.post("/journey/verify", &token, rules_one).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        (&body["rules"], &body["stars"]),
        (&json!(RULES_ONE), &json!(stars)),
        "{body}"
    );

    let newest = three_star_stage();
    let claim = json!({"stage_id": newest.id, "rules": NEWEST, "shots": shots(&newest.solution)});
    let (status, body) = api.post("/journey/verify", &token, claim).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        (&body["rules"], &body["stars"]),
        (&json!(NEWEST), &json!(3)),
        "a claim played on the newest rules is replayed by carrom-core: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_claim_on_a_version_the_server_does_not_play_is_refused_with_both_numbers() {
    let api = Api::start().await;
    let (token, _) = api.guest().await;
    let stage = three_star_stage();
    for (yours, required) in [(NEWEST + 1, NEWEST), (0, RULES_ONE)] {
        let claim = json!({"stage_id": stage.id, "rules": yours, "shots": shots(&stage.solution)});
        let (status, body) = api.post("/journey/verify", &token, claim).await;
        assert_eq!(
            (
                status,
                body["error"].as_str(),
                body["required"].as_u64(),
                body["yours"].as_u64()
            ),
            (
                409,
                Some("rules_mismatch"),
                Some(u64::from(required)),
                Some(u64::from(yours))
            ),
            "yours above required: keep the claim for later; below: it can never be verified: {body}"
        );
    }
    assert_eq!(
        api.progress(&token).await["level"]["xp_total"],
        0,
        "nothing was paid"
    );
    api.stop().await;
}
