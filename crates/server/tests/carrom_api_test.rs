//! Carrom's REST surface, in process, on a fresh database per test.
//!
//!     docker compose -f infra/docker-compose.yml up -d postgres

use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::http::{Request, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use server::carrom::{CarromState, db};
use sqlx::{Connection, Executor, PgConnection, PgPool};
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_URL: &str = "postgres://chessmate:chessmate@localhost:5432/chessmate";

const VOICE_SECRET: &str = "a-livekit-secret-long-enough-for-tests";

/// The claims of a LiveKit token minted with [`VOICE_SECRET`].
fn voice_claims(token: &str) -> serde_json::Value {
    let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::HS256);
    validation.validate_aud = false;
    server::auth::jwt_crypto::decode::<serde_json::Value>(
        token,
        &jsonwebtoken::DecodingKey::from_secret(VOICE_SECRET.as_bytes()),
        &validation,
    )
    .expect("a token signed with the project's secret")
    .claims
}

struct Api {
    app: axum::Router,
    pool: PgPool,
    name: String,
}

impl Api {
    async fn start() -> Self {
        let name = format!("carrom_api_{}", Uuid::new_v4().simple());
        let url = ADMIN_URL.rsplit_once('/').unwrap().0.to_owned() + "/" + &name;
        db::ensure_database(&url).await.expect("create database");
        let pool = PgPool::connect(&url).await.expect("connect");
        db::migrate(&pool).await.expect("migrate");
        let state = CarromState::new(pool.clone(), b"carrom-api-test", Duration::ZERO);
        let app = axum::Router::new().nest("/carrom/v1", server::carrom::api::router(state));
        Self { app, pool, name }
    }

    /// As `start`, with the admin dashboard switched on.
    async fn start_with_admin(token: &str) -> Self {
        let api = Self::start().await;
        let mut state = CarromState::new(api.pool.clone(), b"carrom-api-test", Duration::ZERO);
        state.admin_token = Some(token.to_owned());
        let app = axum::Router::new().nest("/carrom/v1", server::carrom::api::router(state));
        Self { app, ..api }
    }

    async fn admin(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(format!("/carrom/v1{path}"))
            .header("x-admin-token", token);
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

    /// As `start`, with friendly-room voice on a fake LiveKit project.
    async fn start_with_voice() -> Self {
        let api = Self::start().await;
        let mut state = CarromState::new(api.pool.clone(), b"carrom-api-test", Duration::ZERO);
        state.voice = Some(std::sync::Arc::new(server::carrom::voice::Voice::new(
            "wss://voice.example",
            "carrom-key",
            VOICE_SECRET,
        )));
        let app = axum::Router::new().nest("/carrom/v1", server::carrom::api::router(state));
        Self { app, ..api }
    }

    async fn guest(&self) -> String {
        self.guest_aged("adult").await
    }

    async fn guest_aged(&self, age_bracket: &str) -> String {
        let device = format!("carrom-api-{}", Uuid::new_v4().simple());
        let (status, body) = self
            .call(
                "POST",
                "/auth/exchange",
                None,
                Some(json!({"provider": "device", "token": device, "age_bracket": age_bracket})),
            )
            .await;
        assert_eq!(status, 200, "{body}");
        body["access_token"].as_str().unwrap().to_owned()
    }

    /// Sends a request as built, for tests that read headers.
    async fn raw(&self, request: Request<Body>) -> axum::response::Response {
        self.app.clone().oneshot(request).await.unwrap()
    }

    /// The account behind a token. Reads `/me`, which also runs the refill.
    async fn user_id(&self, token: &str) -> Uuid {
        let (_, me) = self.call("GET", "/me", Some(token), None).await;
        me["user"]["id"].as_str().unwrap().parse().unwrap()
    }

    /// Moves a player's refill clock into the past, as if they had been away
    /// for `minutes` since it started.
    async fn age_refill_clock(&self, user: Uuid, minutes: i64) {
        sqlx::query(
            "update wallets set cards_refill_at = now() - make_interval(mins => $2::int) where user_id = $1",
        )
        .bind(user)
        .bind(i32::try_from(minutes).unwrap())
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

#[tokio::test]
async fn a_new_carrom_account_answers_the_age_gate_and_starts_with_its_kit() {
    let api = Api::start().await;
    let first = json!({"provider": "device", "token": "carrom-api-age-gate-device"});
    let (status, body) = api.call("POST", "/auth/exchange", None, Some(first)).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("age_bracket_required")),
        "no default age: {body}"
    );

    let token = api.guest().await;
    let (status, me) = api.call("GET", "/me", Some(&token), None).await;
    assert_eq!(status, 200, "{me}");
    assert_eq!(me["user"]["guest"], true, "api.md's user shape: {me}");
    assert!(me["user"]["name"].is_string() && me["user"]["public_id"].is_string());
    assert_eq!(me["wallet"]["coins"], 0);
    assert_eq!(me["wallet"]["room_cards"], 0);
    assert!(
        me["wallet"]["next_card_at"].is_string(),
        "at zero cards the free refill clock runs and says when the top-up comes: {me}"
    );
    assert_eq!(
        me["equipped"],
        json!({"striker": "striker.classic", "board": "board.classic", "coins": "coins.classic"}),
        "a new account has something in every slot"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_chess_token_at_a_carrom_route_is_wrong_app() {
    let api = Api::start().await;
    let chess = server::auth::jwt::Jwt::new(b"any-chess-secret")
        .issue_access(
            Uuid::new_v4(),
            server::auth::jwt::AgeBracket::Adult,
            false,
            chrono::Utc::now(),
        )
        .unwrap();
    let (status, body) = api.call("GET", "/wallet", Some(&chess), None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (401, Some("wrong_app")),
        "{body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn the_daily_bonus_pays_once_a_day() {
    let api = Api::start().await;
    let token = api.guest().await;
    let (status, body) = api.call("POST", "/daily/claim", Some(&token), None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        json!({"coins": body["wallet"]["coins"], "room_cards": body["wallet"]["room_cards"]}),
        json!({"coins": 100, "room_cards": 1}),
        "api.md's daily amounts"
    );
    assert!(body["next_claim_at"].is_string());
    let (status, body) = api.call("POST", "/daily/claim", Some(&token), None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("already_claimed"))
    );
    api.stop().await;
}

#[tokio::test]
async fn buying_needs_the_coins_and_a_replayed_key_charges_once() {
    let api = Api::start().await;
    let token = api.guest().await;
    api.call("POST", "/daily/claim", Some(&token), None).await;

    let dear = json!({"item_id": "striker.ember", "idempotency_key": "k1"});
    let (status, body) = api
        .call("POST", "/shop/buy", Some(&token), Some(dear))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (402, Some("insufficient_funds")),
        "100 coins cannot buy 500"
    );

    let card = json!({"room_cards": 1, "idempotency_key": "k2"});
    let (status, body) = api
        .call("POST", "/shop/buy", Some(&token), Some(card.clone()))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        json!({"coins": body["wallet"]["coins"], "room_cards": body["wallet"]["room_cards"]}),
        json!({"coins": 0, "room_cards": 2})
    );
    let (status, body) = api
        .call("POST", "/shop/buy", Some(&token), Some(card))
        .await;
    assert_eq!(status, 200, "a replay answers rather than failing: {body}");
    assert_eq!(
        json!({"coins": body["wallet"]["coins"], "room_cards": body["wallet"]["room_cards"]}),
        json!({"coins": 0, "room_cards": 2}),
        "and charges nothing the second time"
    );

    let owned = json!({"item_id": "striker.classic", "idempotency_key": "k3"});
    let (status, body) = api
        .call("POST", "/shop/buy", Some(&token), Some(owned))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("already_owned"))
    );
    api.stop().await;
}

#[tokio::test]
async fn a_player_out_of_room_cards_is_topped_up_to_ten_after_thirty_minutes_and_only_once() {
    let api = Api::start().await;
    let token = api.guest().await;
    let id = api.user_id(&token).await;
    let (_, wallet) = api.call("GET", "/wallet", Some(&token), None).await;
    assert_eq!(wallet["room_cards"], 0, "{wallet}");
    assert!(
        wallet["next_card_at"].is_string(),
        "at zero the clock runs and says when the top-up comes: {wallet}"
    );

    api.age_refill_clock(id, 29).await;
    let (_, wallet) = api.call("GET", "/wallet", Some(&token), None).await;
    assert_eq!(
        wallet["room_cards"], 0,
        "nothing before 30 minutes: {wallet}"
    );

    api.age_refill_clock(id, 31).await;
    let (_, wallet) = api.call("GET", "/wallet", Some(&token), None).await;
    assert_eq!(
        wallet["room_cards"], 10,
        "the owner's rule: the whole top-up to 10 in one step: {wallet}"
    );
    assert!(
        wallet.get("next_card_at").is_none(),
        "holding cards, no refill runs, so next_card_at is absent: {wallet}"
    );
    let (_, wallet) = api.call("GET", "/wallet", Some(&token), None).await;
    assert_eq!(wallet["room_cards"], 10, "a second read pays nothing more");
    let (refills,): (i64,) =
        sqlx::query_as("select count(*) from ledger where user_id = $1 and reason = 'refill'")
            .bind(id)
            .fetch_one(&api.pool)
            .await
            .unwrap();
    assert_eq!(refills, 1, "one tick, one ledger entry");
    api.stop().await;
}

#[tokio::test]
async fn a_player_holding_a_room_card_gets_no_free_refill() {
    let api = Api::start().await;
    let token = api.guest().await;
    let id = api.user_id(&token).await;
    api.call("POST", "/daily/claim", Some(&token), None).await;
    let (_, me) = api.call("GET", "/me", Some(&token), None).await;
    assert_eq!(me["wallet"]["room_cards"], 1, "{me}");
    assert!(
        me["wallet"].get("next_card_at").is_none(),
        "one card is enough to stop the refill: {me}"
    );

    // A clock left running from before cannot pay out while they hold a card.
    sqlx::query(
        "update wallets set cards_refill_at = now() - interval '10 hours' where user_id = $1",
    )
    .bind(id)
    .execute(&api.pool)
    .await
    .unwrap();
    let (_, wallet) = api.call("GET", "/wallet", Some(&token), None).await;
    assert_eq!(
        wallet["room_cards"], 1,
        "no refill while holding 1 or more cards: {wallet}"
    );
    let (clock,): (Option<chrono::DateTime<chrono::Utc>>,) =
        sqlx::query_as("select cards_refill_at from wallets where user_id = $1")
            .bind(id)
            .fetch_one(&api.pool)
            .await
            .unwrap();
    assert_eq!(clock, None, "and the stale clock is stopped");
    api.stop().await;
}

#[tokio::test]
async fn the_refill_and_the_card_price_follow_the_served_config() {
    let api = Api::start_with_admin("carrom-admin-token-for-tests").await;
    // The rule before the owner's: a card every 30 minutes while below 4,
    // at 30 coins a card.
    let old_rule = json!({"room_cards": {
        "refill_when_below": 4, "refill_to": 4, "refill_step": 1, "price_coins": 30
    }});
    let (status, saved) = api
        .admin(
            "PUT",
            "/app-config",
            "carrom-admin-token-for-tests",
            Some(old_rule),
        )
        .await;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(
        saved["room_cards"]["refill_minutes"], 30,
        "a partial section keeps the defaults it leaves out: {saved}"
    );

    let (_, catalog) = api.call("GET", "/catalog", None, None).await;
    assert_eq!(
        catalog["room_card_price_coins"], 30,
        "the catalog serves the configured price: {catalog}"
    );

    let token = api.guest().await;
    let id = api.user_id(&token).await;
    api.call("POST", "/daily/claim", Some(&token), None).await;
    let buy = json!({"room_cards": 2, "idempotency_key": "two"});
    let (status, body) = api.call("POST", "/shop/buy", Some(&token), Some(buy)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        json!({"coins": body["wallet"]["coins"], "room_cards": body["wallet"]["room_cards"]}),
        json!({"coins": 40, "room_cards": 3}),
        "two cards at the configured 30 coins each"
    );
    assert!(
        body["wallet"]["next_card_at"].is_string(),
        "below 4 under this rule, the clock runs: {body}"
    );

    api.age_refill_clock(id, 65).await;
    let (_, wallet) = api.call("GET", "/wallet", Some(&token), None).await;
    assert_eq!(
        wallet["room_cards"], 4,
        "one card a tick, and never past refill_to: {wallet}"
    );
    api.stop().await;
}

#[tokio::test]
async fn equipping_needs_ownership_and_the_right_slot() {
    let api = Api::start().await;
    let token = api.guest().await;
    let (status, body) = api
        .call(
            "POST",
            "/shop/equip",
            Some(&token),
            Some(json!({"slot": "striker", "item_id": "striker.royal"})),
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("not_owned")),
        "{body}"
    );
    let (status, _) = api
        .call(
            "POST",
            "/shop/equip",
            Some(&token),
            Some(json!({"slot": "striker", "item_id": "board.teak"})),
        )
        .await;
    assert_eq!(status, 400, "a board does not go in the striker slot");
    api.stop().await;
}

#[tokio::test]
async fn only_a_member_of_an_open_room_gets_its_voice_and_only_its_voice() {
    let api = Api::start_with_voice().await;
    let (host, friend, stranger) = (api.guest().await, api.guest().await, api.guest().await);
    let (_, room) = api
        .call(
            "POST",
            "/rooms",
            Some(&host),
            Some(json!({"seats": 2, "mode": "freestyle"})),
        )
        .await;
    let room_id = room["room_id"].as_str().unwrap().to_owned();
    let (status, _) = api
        .call(
            "POST",
            "/rooms/join",
            Some(&friend),
            Some(json!({"code": room["code"]})),
        )
        .await;
    assert_eq!(status, 200);
    let path = format!("/rooms/{room_id}/voice");

    let (status, voice) = api.call("POST", &path, Some(&friend), None).await;
    assert_eq!(status, 200, "{voice}");
    assert_eq!(voice["url"], "wss://voice.example");
    assert_eq!(voice["room"], format!("carrom-room-{room_id}"));
    let claims = voice_claims(voice["token"].as_str().unwrap());
    let (_, me) = api.call("GET", "/me", Some(&friend), None).await;
    assert_eq!(
        claims["sub"], me["user"]["public_id"],
        "the identity is the public id the room's members already see: {claims}"
    );
    assert_eq!(
        claims["video"]["room"], voice["room"],
        "the token opens this room's voice and no other: {claims}"
    );
    assert_eq!(
        (
            &claims["video"]["canPublishSources"],
            &claims["video"]["canPublishData"]
        ),
        (&json!(["microphone"]), &json!(false)),
        "a microphone and nothing else: {claims}"
    );

    let (status, body) = api.call("POST", &path, Some(&stranger), None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (404, Some("no_such_room")),
        "someone outside the room must not be able to listen in: {body}"
    );

    api.call("DELETE", &format!("/rooms/{room_id}"), Some(&friend), None)
        .await;
    let (status, _) = api.call("POST", &path, Some(&friend), None).await;
    assert_eq!(status, 404, "leaving the room ends the right to its voice");
    api.stop().await;
}

#[tokio::test]
async fn voice_is_refused_to_under_13s_and_when_switched_off_or_not_set_up() {
    let api = Api::start_with_voice().await;
    let kid = api.guest_aged("under_13").await;
    let (_, room) = api
        .call(
            "POST",
            "/rooms",
            Some(&kid),
            Some(json!({"seats": 2, "mode": "freestyle"})),
        )
        .await;
    let path = format!("/rooms/{}/voice", room["room_id"].as_str().unwrap());
    let (status, body) = api.call("POST", &path, Some(&kid), None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (403, Some("voice_not_permitted")),
        "under-13 accounts get no voice, whatever the app asks: {body}"
    );

    let adult = api.guest().await;
    let (_, room) = api
        .call(
            "POST",
            "/rooms",
            Some(&adult),
            Some(json!({"seats": 2, "mode": "freestyle"})),
        )
        .await;
    let path = format!("/rooms/{}/voice", room["room_id"].as_str().unwrap());
    sqlx::query(
        "insert into app_config (id, version, document) values (1, 2, $1)
         on conflict (id) do update set document = excluded.document",
    )
    .bind(json!({"config_version": 2, "flags": {"voice": false}}))
    .execute(&api.pool)
    .await
    .unwrap();
    let (status, body) = api.call("POST", &path, Some(&adult), None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (403, Some("feature_disabled")),
        "the voice flag is a kill switch for every new token: {body}"
    );
    api.stop().await;

    let api = Api::start().await;
    let adult = api.guest().await;
    let (_, room) = api
        .call(
            "POST",
            "/rooms",
            Some(&adult),
            Some(json!({"seats": 2, "mode": "freestyle"})),
        )
        .await;
    let path = format!("/rooms/{}/voice", room["room_id"].as_str().unwrap());
    let (status, body) = api.call("POST", &path, Some(&adult), None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (503, Some("voice_not_configured")),
        "a server without LiveKit says so instead of minting a useless token: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_room_is_free_to_create_and_has_only_its_seats() {
    let api = Api::start().await;
    let (host, guest, third) = (api.guest().await, api.guest().await, api.guest().await);
    let two = json!({"seats": 2, "mode": "freestyle"});
    let (status, room) = api.call("POST", "/rooms", Some(&host), Some(two)).await;
    assert_eq!(status, 200, "{room}");
    let (status, _) = api
        .call(
            "POST",
            "/rooms/join",
            Some(&guest),
            Some(json!({"code": "ZZZZZ"})),
        )
        .await;
    assert_eq!(status, 404, "an unknown code");
    let code = json!({"code": room["code"]});
    let (status, _) = api
        .call("POST", "/rooms/join", Some(&guest), Some(code.clone()))
        .await;
    assert_eq!(status, 200);
    let (status, body) = api
        .call("POST", "/rooms/join", Some(&third), Some(code))
        .await;
    assert_eq!((status, body["error"].as_str()), (409, Some("room_full")));
    let wallet = api.call("GET", "/wallet", Some(&host), None).await.1;
    assert_eq!(
        wallet["room_cards"], 0,
        "a host with no cards can still open a room: only starting a match spends one"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_build_below_the_floor_is_refused() {
    let api = Api::start().await;
    let (status, body) = api
        .call("GET", "/catalog?platform=android&build=0", None, None)
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (426, Some("update_required")),
        "{body}"
    );
    let (status, _) = api
        .call("GET", "/catalog?platform=android&build=1", None, None)
        .await;
    assert_eq!(status, 200, "at the floor is allowed");
    api.stop().await;
}

#[tokio::test]
async fn a_store_order_is_granted_exactly_once_and_only_to_its_buyer() {
    let api = Api::start().await;
    // In-app purchases ship switched off until the store opens; this test is about
    // what happens when they are on.
    let configs =
        server::carrom::config::CarromConfigService::new(api.pool.clone(), Duration::ZERO);
    let mut config = configs.current().await;
    config.flags.insert("iap".into(), true);
    configs.save(&config).await.expect("switch iap on");
    let (buyer, other) = (api.guest().await, api.guest().await);
    let order = json!({"product_id": "coins_1000", "purchase_token": "test-token-1", "order_id": "GPA.0001"});

    let (status, body) = api
        .call(
            "POST",
            "/store/play/verify",
            Some(&buyer),
            Some(order.clone()),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["wallet"]["coins"], 1000, "the pack's coins arrive");
    assert_eq!(body["granted"]["coins"], 1000);

    let (status, body) = api
        .call(
            "POST",
            "/store/play/verify",
            Some(&buyer),
            Some(order.clone()),
        )
        .await;
    assert_eq!(
        status, 200,
        "a replayed order answers with its first grant: {body}"
    );
    assert_eq!(body["wallet"]["coins"], 1000, "and grants nothing more");

    let (status, body) = api
        .call("POST", "/store/play/verify", Some(&other), Some(order))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("order_owned_by_other")),
        "{body}"
    );

    let forged =
        json!({"product_id": "coins_1000", "purchase_token": "made-up", "order_id": "GPA.0002"});
    let (status, body) = api
        .call("POST", "/store/play/verify", Some(&other), Some(forged))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("purchase_invalid")),
        "the fake store only pays test- tokens"
    );
    api.stop().await;
}

const ADMIN: &str = "carrom-admin-token-for-tests";

/// As `Api::start`, with AdMob's signature check off, as `ADS_SSV_MODE=insecure-dev`
/// does, and the admin token [`ADMIN`] for editing the config.
async fn api_with_unsigned_ads() -> Api {
    let api = Api::start().await;
    let mut state = CarromState::new(api.pool.clone(), b"carrom-api-test", Duration::ZERO);
    state.ads = std::sync::Arc::new(server::carrom::ads::SsvVerifier::new(
        server::carrom::ads::SsvMode::InsecureDev,
    ));
    state.admin_token = Some(ADMIN.to_owned());
    Api {
        app: axum::Router::new().nest("/carrom/v1", server::carrom::api::router(state)),
        pool: api.pool,
        name: api.name,
    }
}

#[tokio::test]
async fn an_ad_reward_is_credited_once_per_transaction_and_capped_per_day() {
    let api = api_with_unsigned_ads().await;
    let token = api.guest().await;
    let (status, body) = api
        .call(
            "POST",
            "/ads/ticket",
            Some(&token),
            Some(json!({"reward": "coins"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let ticket = body["ticket"].as_str().unwrap().to_owned();

    let callback = format!(
        "/ads/ssv?ad_network=1&ad_unit=u1&custom_data={ticket}&reward_amount=1&reward_item=coins&timestamp=1&transaction_id=tx-1"
    );
    let (status, body) = api.call("GET", &callback, None, None).await;
    assert_eq!((status, &body["credited"]), (200, &json!(true)), "{body}");
    let (status, body) = api.call("GET", &callback, None, None).await;
    assert_eq!(
        (status, &body["credited"]),
        (200, &json!(false)),
        "AdMob retries; the second delivery pays nothing: {body}"
    );
    let other_tx = callback.replace("tx-1", "tx-2");
    let (_, body) = api.call("GET", &other_tx, None, None).await;
    assert_eq!(
        body["credited"], false,
        "one ticket is one reward, whatever the transaction id"
    );
    let wallet = api.call("GET", "/wallet", Some(&token), None).await.1;
    assert_eq!(wallet["coins"], 50, "exactly one ad_coins credit");

    // One credited today; nine more outstanding tickets reach the cap of ten.
    for _ in 0..9 {
        let (status, _) = api
            .call(
                "POST",
                "/ads/ticket",
                Some(&token),
                Some(json!({"reward": "room_card"})),
            )
            .await;
        assert_eq!(status, 200);
    }
    let (status, body) = api
        .call(
            "POST",
            "/ads/ticket",
            Some(&token),
            Some(json!({"reward": "coins"})),
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (429, Some("ad_cap_reached")),
        "banked tickets count against the cap"
    );
    api.stop().await;
}

async fn ad_ticket(api: &Api, token: &str) -> (u16, Value) {
    api.call(
        "POST",
        "/ads/ticket",
        Some(token),
        Some(json!({"reward": "coins"})),
    )
    .await
}

fn ad_callback(ticket: &str, transaction_id: &str, ad_unit: &str) -> String {
    format!(
        "/ads/ssv?ad_network=1&ad_unit={ad_unit}&custom_data={ticket}&reward_amount=1&reward_item=coins&timestamp=1&transaction_id={transaction_id}"
    )
}

#[tokio::test]
async fn an_ad_callback_from_a_unit_not_ours_credits_nothing_and_keeps_the_ticket() {
    let api = api_with_unsigned_ads().await;
    let ours = json!({"ads": {"rewarded_ad_units": ["ca-app-pub-3940256099942544/5224354917"]}});
    let (status, saved) = api.admin("PUT", "/app-config", ADMIN, Some(ours)).await;
    assert_eq!(status, 200, "{saved}");
    let token = api.guest().await;
    let ticket = ad_ticket(&api, &token).await.1["ticket"]
        .as_str()
        .unwrap()
        .to_owned();

    let theirs = ad_callback(&ticket, "tx-theirs", "9999999999");
    let (status, body) = api.call("GET", &theirs, None, None).await;
    assert_eq!(
        (status, &body["credited"], body["reason"].as_str()),
        (200, &json!(false), Some("unknown_ad_unit")),
        "Google signs every publisher's callbacks: an ad on someone else's unit pays nothing, \
         and 200 so AdMob does not retry it: {body}"
    );
    let wallet = api.call("GET", "/wallet", Some(&token), None).await.1;
    assert_eq!(wallet["coins"], 0, "{wallet}");

    let (_, body) = api
        .call(
            "GET",
            &ad_callback(&ticket, "tx-ours", "5224354917"),
            None,
            None,
        )
        .await;
    assert_eq!(
        body["credited"], true,
        "the ticket is still good for an ad on our own unit: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn an_expired_ad_ticket_is_neither_counted_nor_credited() {
    let api = api_with_unsigned_ads().await;
    let token = api.guest().await;
    let user = api.user_id(&token).await;
    let cap = server::carrom::config::CarromConfig::default()
        .economy
        .ad_daily_cap;
    let mut banked = Vec::new();
    for _ in 0..cap {
        let (status, body) = ad_ticket(&api, &token).await;
        assert_eq!(status, 200, "{body}");
        banked.push(body["ticket"].as_str().unwrap().to_owned());
    }
    assert_eq!(
        ad_ticket(&api, &token).await.0,
        429,
        "outstanding tickets fill the cap"
    );

    // An hour on, all of them unused: banked to redeem later.
    sqlx::query(
        "update ad_tickets set expires_at = now() - interval '1 second' where user_id = $1",
    )
    .bind(user)
    .execute(&api.pool)
    .await
    .unwrap();
    assert_eq!(
        ad_ticket(&api, &token).await.0,
        200,
        "an expired ticket stops counting against the cap"
    );
    for (n, ticket) in banked.iter().enumerate() {
        let (status, body) = api
            .call(
                "GET",
                &ad_callback(ticket, &format!("tx-late-{n}"), "u1"),
                None,
                None,
            )
            .await;
        assert_eq!(
            (status, &body["credited"], body["reason"].as_str()),
            (200, &json!(false), Some("expired")),
            "so it can no longer be credited either: one horizon, or banked tickets beat the cap: {body}"
        );
    }
    let wallet = api.call("GET", "/wallet", Some(&token), None).await.1;
    assert_eq!(wallet["coins"], 0, "{wallet}");
    api.stop().await;
}

#[tokio::test]
async fn a_ticket_issued_before_midnight_counts_against_the_next_days_cap() {
    let api = api_with_unsigned_ads().await;
    let token = api.guest().await;
    let user = api.user_id(&token).await;
    let cap = server::carrom::config::CarromConfig::default()
        .economy
        .ad_daily_cap;
    for _ in 0..cap {
        assert_eq!(ad_ticket(&api, &token).await.0, 200);
    }
    // Issued yesterday, still within their hour.
    sqlx::query("update ad_tickets set created_at = now() - interval '1 day' where user_id = $1")
        .bind(user)
        .execute(&api.pool)
        .await
        .unwrap();
    assert_eq!(
        ad_ticket(&api, &token).await.0,
        429,
        "a ticket that can still be redeemed today counts today, or a full stack \
         taken at 23:59 would be redeemed past the new day's cap"
    );
    api.stop().await;
}

#[tokio::test]
async fn an_unsigned_ad_callback_is_refused_when_verification_is_on() {
    let api = Api::start().await;
    let (status, body) = api
        .call(
            "GET",
            "/ads/ssv?custom_data=x&transaction_id=forged",
            None,
            None,
        )
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (403, Some("bad_signature")),
        "{body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_problem_report_is_stored_checked_and_rate_limited() {
    let api = Api::start().await;
    let token = api.guest().await;
    let report = json!({"category": "bug", "message": "The striker stuck to the cushion", "app_version": "0.1.0", "log": "x".repeat(40_000)});
    let (status, body) = api
        .call(
            "POST",
            "/support/reports",
            Some(&token),
            Some(report.clone()),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    assert!(body["id"].is_i64(), "the report gets an id: {body}");
    let (status, _) = api
        .call(
            "POST",
            "/support/reports",
            Some(&token),
            Some(json!({"category": "rant", "message": "x"})),
        )
        .await;
    assert_eq!(status, 400, "an unknown category is refused");
    for _ in 1..server::carrom::support::DAILY_LIMIT {
        api.call(
            "POST",
            "/support/reports",
            Some(&token),
            Some(report.clone()),
        )
        .await;
    }
    let (status, body) = api
        .call("POST", "/support/reports", Some(&token), Some(report))
        .await;
    assert_eq!(status, 429, "more than the day's limit is refused: {body}");
    api.stop().await;
}

#[tokio::test]
async fn a_player_can_rename_themself_and_pick_an_avatar() {
    let api = Api::start().await;
    let token = api.guest().await;
    let (status, body) = api
        .call(
            "PATCH",
            "/me",
            Some(&token),
            Some(json!({"display_name": "Kasimedu Kid", "avatar": "avatar_07"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (_, me) = api.call("GET", "/me", Some(&token), None).await;
    assert_eq!(me["user"]["name"], "Kasimedu Kid", "{me}");
    assert_eq!(me["avatar"], "avatar_07", "{me}");
    let (status, _) = api
        .call(
            "PATCH",
            "/me",
            Some(&token),
            Some(json!({"display_name": "x"})),
        )
        .await;
    assert_eq!(status, 400, "a one-letter name is refused");
    let (status, _) = api
        .call(
            "PATCH",
            "/me",
            Some(&token),
            Some(json!({"avatar": "mentor"})),
        )
        .await;
    assert_eq!(status, 400, "only the shipped avatars can be picked");
    api.stop().await;
}

#[tokio::test]
async fn a_room_outlives_its_host_hands_over_on_request_and_closes_when_empty() {
    let api = Api::start().await;
    let (host, friend, third) = (api.guest().await, api.guest().await, api.guest().await);
    let (status, room) = api
        .call(
            "POST",
            "/rooms",
            Some(&host),
            Some(json!({"seats": 4, "mode": "freestyle"})),
        )
        .await;
    assert_eq!(status, 200, "creating a room is free: {room}");
    let (id, code) = (
        room["room_id"].as_str().unwrap().to_owned(),
        room["code"].as_str().unwrap().to_owned(),
    );
    for who in [&friend, &third] {
        let (status, body) = api
            .call(
                "POST",
                "/rooms/join",
                Some(who),
                Some(json!({"code": code})),
            )
            .await;
        assert_eq!(status, 200, "{body}");
    }
    let public_id = |token: &str| {
        let api = &api;
        let token = token.to_owned();
        async move {
            api.call("GET", "/me", Some(&token), None).await.1["user"]["public_id"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let (friend_id, third_id) = (public_id(&friend).await, public_id(&third).await);

    let (status, _) = api
        .call(
            "POST",
            &format!("/rooms/{id}/host"),
            Some(&friend),
            Some(json!({"public_id": third_id})),
        )
        .await;
    assert_eq!(status, 403, "only the host can hand the room over");
    let (status, _) = api
        .call(
            "POST",
            &format!("/rooms/{id}/host"),
            Some(&host),
            Some(json!({"public_id": friend_id})),
        )
        .await;
    assert_eq!(status, 204, "the host hands the room to a member");

    let (status, _) = api
        .call("DELETE", &format!("/rooms/{id}"), Some(&friend), None)
        .await;
    assert_eq!(status, 204, "the new host leaves");
    let (status, _) = api
        .call(
            "POST",
            &format!("/rooms/{id}/host"),
            Some(&host),
            Some(json!({"public_id": third_id})),
        )
        .await;
    assert_eq!(
        status, 204,
        "the next member in seat order (the first host) is host again, and can hand over"
    );

    for who in [&host, &third] {
        let (status, _) = api
            .call("DELETE", &format!("/rooms/{id}"), Some(who), None)
            .await;
        assert_eq!(status, 204);
    }
    let (status, _) = api
        .call(
            "POST",
            "/rooms/join",
            Some(&friend),
            Some(json!({"code": code})),
        )
        .await;
    assert_ne!(status, 200, "the last one out closed the room");
    api.stop().await;
}

#[tokio::test]
async fn the_admin_dashboard_needs_its_token_and_its_grants_pay_once() {
    let api = Api::start_with_admin("s3cret-admin").await;
    let player = api.guest().await;
    let (_, me) = api.call("GET", "/me", Some(&player), None).await;
    let id = me["user"]["id"].as_str().unwrap().to_owned();

    let (status, _) = api.admin("GET", "/admin/overview", "wrong", None).await;
    assert_eq!(status, 401, "a wrong token is refused");
    // The page itself is on Firebase Hosting now; see
    // an_old_admin_bookmark_is_sent_to_the_hosted_dashboard.

    let (status, overview) = api
        .admin("GET", "/admin/overview", "s3cret-admin", None)
        .await;
    assert_eq!(status, 200, "{overview}");
    assert!(overview["users"].as_i64().unwrap() >= 1, "{overview}");

    let (status, found) = api
        .admin("GET", &format!("/admin/users?q={id}"), "s3cret-admin", None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        found["users"][0]["id"], id,
        "a player is found by account id"
    );

    let grant = json!({"coins": 250, "room_cards": 3, "reason": "make-good for a bug", "idempotency_key": "click-1"});
    for _ in 0..2 {
        let (status, body) = api
            .admin(
                "POST",
                &format!("/admin/users/{id}/grant"),
                "s3cret-admin",
                Some(grant.clone()),
            )
            .await;
        assert_eq!(status, 200, "{body}");
    }
    let wallet = api.call("GET", "/wallet", Some(&player), None).await.1;
    assert_eq!(
        (wallet["coins"].as_i64(), wallet["room_cards"].as_i64()),
        (Some(250), Some(3)),
        "a double click pays once: {wallet}"
    );
    let (_, log) = api
        .admin("GET", "/admin/actions", "s3cret-admin", None)
        .await;
    assert_eq!(
        log["actions"].as_array().map(Vec::len),
        Some(1),
        "the grant is in the audit log once: {log}"
    );
    api.stop().await;
}

#[tokio::test]
async fn the_dashboard_edits_the_served_config_and_a_stale_edit_is_refused() {
    let api = Api::start_with_admin("s3cret-admin").await;
    let (status, live) = api
        .admin("GET", "/admin/config", "s3cret-admin", None)
        .await;
    assert_eq!(status, 200, "{live}");
    let version = live["config_version"].as_i64().unwrap();

    let mut edited = live.clone();
    edited["room_cards"]["refill_minutes"] = json!(45);
    let (status, saved) = api
        .admin("PUT", "/admin/config", "s3cret-admin", Some(edited.clone()))
        .await;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["config_version"], version + 1, "{saved}");

    let (_, served) = api.call("GET", "/app-config", None, None).await;
    assert_eq!(
        served["room_cards"]["refill_minutes"], 45,
        "the app is served the edit at once, not after the cache runs out: {served}"
    );

    // A second editor still holding the old version.
    edited["turn_seconds"] = json!(30);
    let (status, body) = api
        .admin("PUT", "/admin/config", "s3cret-admin", Some(edited))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("stale_config")),
        "saving over an edit the editor never saw would silently undo it: {body}"
    );
    let (_, served) = api.call("GET", "/app-config", None, None).await;
    assert_eq!(
        served["turn_seconds"], 20,
        "the refused edit changed nothing"
    );

    let (_, log) = api
        .admin("GET", "/admin/actions", "s3cret-admin", None)
        .await;
    assert_eq!(
        (
            log["actions"][0]["action"].as_str(),
            &log["actions"][0]["detail"]["changed"]
        ),
        (Some("config"), &json!(["room_cards"])),
        "the audit log names the section that changed: {log}"
    );
    api.stop().await;
}

#[tokio::test]
async fn friends_are_added_by_code_and_invited_to_rooms_through_the_inbox() {
    let api = Api::start().await;
    let (asha, bala) = (api.guest().await, api.guest().await);
    let code = |token: String| {
        let api = &api;
        async move {
            api.call("GET", "/me", Some(&token), None).await.1["user"]["public_id"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let (asha_code, bala_code) = (code(asha.clone()).await, code(bala.clone()).await);

    let (status, body) = api
        .call(
            "POST",
            "/friends/requests",
            Some(&asha),
            Some(json!({"public_id": bala_code})),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    let (status, _) = api
        .call(
            "POST",
            "/friends/requests",
            Some(&asha),
            Some(json!({"public_id": bala_code})),
        )
        .await;
    assert_eq!(status, 409, "one request at a time");

    let (_, inbox) = api.call("GET", "/notifications", Some(&bala), None).await;
    assert_eq!(inbox["unread"], 1, "{inbox}");
    assert_eq!(inbox["notifications"][0]["kind"], "friend_request");
    let (_, friends) = api.call("GET", "/friends", Some(&bala), None).await;
    let request = friends["requests_in"][0]["id"]
        .as_i64()
        .expect("the request waits for Bala");
    let (status, _) = api
        .call(
            "POST",
            &format!("/friends/requests/{request}/accept"),
            Some(&bala),
            None,
        )
        .await;
    assert_eq!(status, 204);
    let (_, friends) = api.call("GET", "/friends", Some(&asha), None).await;
    assert_eq!(
        friends["friends"][0]["public_id"], bala_code,
        "they are friends now: {friends}"
    );

    let (_, room) = api
        .call(
            "POST",
            "/rooms",
            Some(&asha),
            Some(json!({"seats": 2, "mode": "freestyle"})),
        )
        .await;
    let room_id = room["room_id"].as_str().unwrap();
    let (status, _) = api
        .call(
            "POST",
            &format!("/rooms/{room_id}/invite"),
            Some(&asha),
            Some(json!({"public_id": bala_code})),
        )
        .await;
    assert_eq!(status, 204, "a friend can be invited to the room");
    let (_, inbox) = api.call("GET", "/notifications", Some(&bala), None).await;
    let invite = inbox["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "room_invite")
        .cloned()
        .expect("the invite is in the inbox");
    assert_eq!(invite["data"]["code"], room["code"], "with the room's code");
    let (status, _) = api
        .call("POST", "/notifications/read", Some(&bala), None)
        .await;
    assert_eq!(status, 204);
    assert_eq!(
        api.call("GET", "/notifications", Some(&bala), None).await.1["unread"],
        0
    );
    let _ = asha_code;
    api.stop().await;
}

// ---- Play Games sign-in ------------------------------------------------------

/// A stand-in for Google's token endpoint and Games' `players/me`.
///
/// A code `good:<n>:<nonce>` belongs to player `player-<n>`, shown as
/// `Player <n>` (`good:short:<nonce>` is shown as `Q`, too short for a carrom
/// name). Each code redeems once, as Google's do. A wrong client id or secret
/// is `401 invalid_client`, as Google answers it. `google:<status>:<error>`
/// is answered with that status and OAuth error, to stand in for Google's
/// other refusals. Anything else is `400 invalid_grant`, with Google's
/// description, which must never reach a client.
async fn mock_google() -> String {
    use axum::extract::Form;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};

    let spent = Arc::new(Mutex::new(HashSet::<String>::new()));
    let app = axum::Router::new()
        .route(
            "/token",
            post(move |Form(form): Form<HashMap<String, String>>| {
                let spent = spent.clone();
                async move {
                    let field = |k: &str| form.get(k).map(String::as_str);
                    let client_ok = field("grant_type") == Some("authorization_code")
                        && field("client_id") == Some("test-client")
                        && field("client_secret") == Some("test-secret")
                        && field("redirect_uri") == Some("");
                    let code = field("code").unwrap_or_default().to_owned();
                    if !client_ok {
                        return (
                            StatusCode::UNAUTHORIZED,
                            Json(json!({"error": "invalid_client", "error_description": "The OAuth client was not found."})),
                        )
                            .into_response();
                    }
                    if let Some((status, error)) = code
                        .strip_prefix("google:")
                        .and_then(|rest| rest.split_once(':'))
                    {
                        let status = StatusCode::from_u16(status.parse().unwrap()).unwrap();
                        return (status, Json(json!({"error": error, "error_description": "said by the stand-in"})))
                            .into_response();
                    }
                    let player = code
                        .strip_prefix("good:")
                        .and_then(|rest| rest.split(':').next())
                        .map(str::to_owned);
                    match player {
                        Some(player) if spent.lock().unwrap().insert(code) => {
                            Json(json!({"access_token": format!("at:{player}"), "expires_in": 3599, "token_type": "Bearer"}))
                                .into_response()
                        }
                        _ => (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error": "invalid_grant", "error_description": "Malformed auth code."})),
                        )
                            .into_response(),
                    }
                }
            }),
        )
        .route(
            "/players/me",
            get(|headers: HeaderMap| async move {
                let player = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.strip_prefix("Bearer at:"))
                    .map(str::to_owned);
                match player {
                    Some(player) => {
                        let name = if player == "short" {
                            "Q".to_owned()
                        } else {
                            format!("Player {player}")
                        };
                        Json(json!({"kind": "games#player", "playerId": format!("player-{player}"), "displayName": name}))
                            .into_response()
                    }
                    None => StatusCode::UNAUTHORIZED.into_response(),
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// As `Api::start`, with Play Games sign-in pointed at `base`.
async fn api_with_play_games(base: &str) -> Api {
    api_with_play_games_client(base, "test-secret").await
}

/// As `api_with_play_games`, with the client secret given.
async fn api_with_play_games_client(base: &str, secret: &str) -> Api {
    let api = Api::start().await;
    let mut state = CarromState::new(api.pool.clone(), b"carrom-api-test", Duration::ZERO);
    state.play_games = Some(std::sync::Arc::new(
        server::carrom::play_games::PlayGames::new("test-client".into(), secret.into())
            .with_endpoints(format!("{base}/token"), format!("{base}/players/me")),
    ));
    Api {
        app: axum::Router::new().nest("/carrom/v1", server::carrom::api::router(state)),
        ..api
    }
}

#[tokio::test]
async fn play_games_signs_in_a_new_player_and_the_same_player_again() {
    let api = api_with_play_games(&mock_google().await).await;
    let first = json!({"provider": "play_games", "token": "good:1:a"});
    let (status, body) = api
        .call("POST", "/auth/exchange", None, Some(first.clone()))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("age_bracket_required")),
        "a new account answers the age gate, as device and google do: {body}"
    );

    // The same code again, now with the age: Google has already spent it, so
    // the server must remember what it said.
    let mut answered = first.clone();
    answered["age_bracket"] = json!("adult");
    let (status, body) = api
        .call("POST", "/auth/exchange", None, Some(answered.clone()))
        .await;
    assert_eq!(
        status, 200,
        "the retry that answers the age gate signs in: {body}"
    );
    let id = body["user"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        body["user"]["name"], "Player 1",
        "a new account with no name sent takes its Play Games name: {body}"
    );
    assert_eq!(body["user"]["guest"], false, "{body}");
    assert!(body["access_token"].is_string() && body["refresh_token"].is_string());

    let (status, body) = api
        .call("POST", "/auth/exchange", None, Some(answered))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (401, Some("bad_identity")),
        "a code signs in once: {body}"
    );

    let again = json!({"provider": "play_games", "token": "good:1:b"});
    let (status, body) = api.call("POST", "/auth/exchange", None, Some(again)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["user"]["id"], id,
        "the same Play Games player is the same account, with no age asked: {body}"
    );

    let named = json!({"provider": "play_games", "token": "good:2:a", "age_bracket": "adult", "display_name": "Chennai Ace"});
    let (_, body) = api.call("POST", "/auth/exchange", None, Some(named)).await;
    assert_eq!(
        body["user"]["name"], "Chennai Ace",
        "a name the app sends wins over the Play Games one: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_play_games_name_is_used_only_when_carrom_would_allow_it() {
    let api = api_with_play_games(&mock_google().await).await;
    let child = json!({"provider": "play_games", "token": "good:3:a", "age_bracket": "under_13"});
    let (status, body) = api.call("POST", "/auth/exchange", None, Some(child)).await;
    assert_eq!(status, 200, "{body}");
    assert_ne!(
        body["user"]["name"], "Player 3",
        "a child's account keeps a name the game gives it, never free text: {body}"
    );
    let short = json!({"provider": "play_games", "token": "good:short:a", "age_bracket": "adult"});
    let (status, body) = api.call("POST", "/auth/exchange", None, Some(short)).await;
    assert_eq!(status, 200, "{body}");
    assert_ne!(
        body["user"]["name"], "Q",
        "a Play Games name that breaks carrom's name rules is not used: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn play_games_links_to_a_guest_and_never_takes_a_player_from_another_account() {
    let api = api_with_play_games(&mock_google().await).await;
    let ada = api.guest().await;
    let ada_id = api.user_id(&ada).await;
    let link = |code: &str| json!({"provider": "play_games", "token": code});

    let (status, body) = api
        .call("POST", "/auth/link", Some(&ada), Some(link("good:5:a")))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["user"]["id"],
        ada_id.to_string(),
        "returns {{user}}: {body}"
    );

    let (status, body) = api
        .call("POST", "/auth/exchange", None, Some(link("good:5:b")))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["user"]["id"],
        ada_id.to_string(),
        "signing in with the linked player reaches the guest's account and its progress: {body}"
    );

    let (status, _) = api
        .call("POST", "/auth/link", Some(&ada), Some(link("good:5:c")))
        .await;
    assert_eq!(status, 200, "linking a player already ours is fine");

    let bo = api.guest().await;
    let (status, body) = api
        .call("POST", "/auth/link", Some(&bo), Some(link("good:5:d")))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("identity_taken")),
        "a player who belongs to another account is refused, not moved: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_play_games_code_google_refuses_is_a_bad_identity_on_each_endpoint() {
    let api = api_with_play_games(&mock_google().await).await;
    let bad = json!({"provider": "play_games", "token": "made-up", "age_bracket": "adult"});
    let (status, body) = api
        .call("POST", "/auth/exchange", None, Some(bad.clone()))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (401, Some("bad_identity")),
        "exchange answers a refused code as it answers a bad Google token: {body}"
    );
    assert_never_googles_words(&body);
    let token = api.guest().await;
    let (status, body) = api
        .call("POST", "/auth/link", Some(&token), Some(bad))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (401, Some("bad_identity_token")),
        "link answers it as it answers a bad Google token: {body}"
    );
    assert_never_googles_words(&body);
    api.stop().await;
}

/// Google's answer goes to the log, never to the app.
fn assert_never_googles_words(body: &Value) {
    let message = body["message"].as_str().unwrap_or_default();
    for google in [
        "invalid_",
        "unauthorized_client",
        "Malformed",
        "stand-in",
        "OAuth client",
    ] {
        assert!(
            !message.contains(google),
            "the client must not be shown Google's answer ({google}): {body}"
        );
    }
}

#[tokio::test]
async fn google_refusing_this_servers_client_is_unavailable_not_a_bad_code() {
    let mock = mock_google().await;
    let wrong_secret = api_with_play_games_client(&mock, "not-the-secret").await;
    let code = json!({"provider": "play_games", "token": "good:8:a", "age_bracket": "adult"});
    let (status, body) = wrong_secret
        .call("POST", "/auth/exchange", None, Some(code))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (503, Some("provider_unavailable")),
        "401 invalid_client is our secret, which no fresh code fixes: {body}"
    );
    assert_never_googles_words(&body);
    wrong_secret.stop().await;

    let api = api_with_play_games(&mock).await;
    let token = api.guest().await;
    for refusal in [
        "google:400:unauthorized_client",
        "google:400:invalid_request",
        "google:400:redirect_uri_mismatch",
    ] {
        let code = json!({"provider": "play_games", "token": refusal, "age_bracket": "adult"});
        let (status, body) = api
            .call("POST", "/auth/exchange", None, Some(code.clone()))
            .await;
        assert_eq!(
            (status, body["error"].as_str()),
            (503, Some("provider_unavailable")),
            "{refusal}: Google answers 400 for this, but it is the server's problem, \
             and calling it the player's code would hide it behind \"try again\": {body}"
        );
        assert_never_googles_words(&body);
        let (status, body) = api
            .call("POST", "/auth/link", Some(&token), Some(code))
            .await;
        assert_eq!(
            (status, body["error"].as_str()),
            (503, Some("provider_unavailable")),
            "{refusal} on link: {body}"
        );
    }
    api.stop().await;
}

#[tokio::test]
async fn google_failing_is_a_retry_not_a_bad_code() {
    let api = api_with_play_games(&mock_google().await).await;
    for failure in [
        "google:500:server_error",
        "google:503:temporarily_unavailable",
    ] {
        let code = json!({"provider": "play_games", "token": failure, "age_bracket": "adult"});
        let (status, body) = api.call("POST", "/auth/exchange", None, Some(code)).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (503, Some("provider_unavailable")),
            "{failure}: {body}"
        );
        assert_never_googles_words(&body);
    }
    api.stop().await;
}

#[tokio::test]
async fn play_games_unreachable_is_a_retry_not_a_bad_code() {
    // Nothing listens on the discard port, so the connection is refused.
    let api = api_with_play_games("http://127.0.0.1:9").await;
    let code = json!({"provider": "play_games", "token": "good:6:a", "age_bracket": "adult"});
    let (status, body) = api.call("POST", "/auth/exchange", None, Some(code)).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (503, Some("provider_unavailable")),
        "Google being down is not the player's code being bad: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn play_games_without_a_client_secret_is_an_unconfigured_provider() {
    let api = Api::start().await;
    let code = json!({"provider": "play_games", "token": "good:7:a", "age_bracket": "adult"});
    let (status, body) = api
        .call("POST", "/auth/exchange", None, Some(code.clone()))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("unknown_provider")),
        "exchange answers as it does for Google with no client ids: {body}"
    );
    let token = api.guest().await;
    let (status, body) = api
        .call("POST", "/auth/link", Some(&token), Some(code))
        .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (501, Some("provider_not_configured")),
        "link answers as it does for Google with no client ids: {body}"
    );
    api.stop().await;
}

// ---- the hosted admin dashboard ------------------------------------------------

#[tokio::test]
async fn the_admin_api_answers_cors_for_the_dashboards_origins_and_no_others() {
    let api = Api::start_with_admin("carrom-admin-token-for-tests").await;
    let preflight = |origin: &str| {
        Request::builder()
            .method("OPTIONS")
            .uri("/carrom/v1/admin/overview")
            .header(header::ORIGIN, origin)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "x-admin-token")
            .body(Body::empty())
            .unwrap()
    };

    let allowed = api
        .raw(preflight("https://carrom-guys-admin.web.app"))
        .await;
    assert!(allowed.status().is_success(), "{:?}", allowed.status());
    assert_eq!(
        allowed
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("https://carrom-guys-admin.web.app"),
        "the hosted dashboard may call the admin API, by name and never by wildcard"
    );
    let headers = allowed
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    assert!(
        headers.contains("x-admin-token"),
        "the dashboard sends its token in x-admin-token: {headers}"
    );
    let methods = allowed
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_METHODS)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        methods.contains("GET") && methods.contains("POST"),
        "{methods}"
    );

    let other = api.raw(preflight("https://evil.example")).await;
    assert_eq!(
        other.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN),
        None,
        "any other origin gets no CORS grant, so a browser refuses it"
    );

    let call = Request::builder()
        .uri("/carrom/v1/admin/overview")
        .header(header::ORIGIN, "https://carrom-guys-admin.firebaseapp.com")
        .header("x-admin-token", "carrom-admin-token-for-tests")
        .body(Body::empty())
        .unwrap();
    let answered = api.raw(call).await;
    assert_eq!(answered.status(), 200);
    assert_eq!(
        answered
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("https://carrom-guys-admin.firebaseapp.com"),
        "the real call carries the grant too, for both hosting origins"
    );

    let player = Request::builder()
        .method("OPTIONS")
        .uri("/carrom/v1/wallet")
        .header(header::ORIGIN, "https://carrom-guys-admin.web.app")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        api.raw(player)
            .await
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN),
        None,
        "CORS covers the admin API only, not the player API"
    );
    api.stop().await;
}

#[tokio::test]
async fn an_old_admin_bookmark_is_sent_to_the_hosted_dashboard() {
    let api = Api::start().await;
    let response = api
        .raw(
            Request::builder()
                .uri("/carrom/v1/admin")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(
        response.status(),
        302,
        "the page moved; the old address forwards"
    );
    assert_eq!(
        response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some("https://carrom-guys-admin.web.app/"),
        "to the first configured origin"
    );
    api.stop().await;
}

// ---- rules versions -----------------------------------------------------

/// A request from an app on rules version `rules` (`None`: a build from
/// before versions, which names none).
fn on_rules(
    method: &str,
    path: &str,
    token: &str,
    body: Value,
    rules: Option<u32>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("/carrom/v1{path}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(rules) = rules {
        builder = builder.header("x-client-rules", rules.to_string());
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

async fn answer(response: axum::response::Response) -> (u16, Value) {
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

const NEWEST: u32 = carrom_core::params::RULES_VERSION;
const RULES_ONE: u32 = carrom_core_v1::params::RULES_VERSION;

#[tokio::test]
async fn a_rules_one_app_cannot_join_a_newer_room_and_is_told_both_numbers() {
    let api = Api::start().await;
    let (host, old, new) = (api.guest().await, api.guest().await, api.guest().await);
    let two = json!({"seats": 2, "mode": "classic"});
    let (status, room) = answer(
        api.raw(on_rules("POST", "/rooms", &host, two, Some(NEWEST)))
            .await,
    )
    .await;
    assert_eq!(status, 200, "{room}");
    let code = json!({"code": room["code"]});

    let (status, body) = answer(
        api.raw(on_rules("POST", "/rooms/join", &old, code.clone(), None))
            .await,
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("rules_mismatch")),
        "an app that names no version plays rules 1: {body}"
    );
    assert_eq!(
        (body["required"].as_u64(), body["yours"].as_u64()),
        (Some(u64::from(NEWEST)), Some(u64::from(RULES_ONE))),
        "the room's version and the caller's, so the app can say who must update"
    );
    assert!(
        body["message"].as_str().unwrap().contains("Update the app"),
        "the message reads right on its own, for apps that ignore the numbers: {body}"
    );

    let (status, _) = answer(
        api.raw(on_rules("POST", "/rooms/join", &new, code, Some(NEWEST)))
            .await,
    )
    .await;
    assert_eq!(
        status, 200,
        "the refused app took no seat: the newer one still finds one free"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_room_opened_by_an_app_that_names_no_version_is_rules_one() {
    let api = Api::start().await;
    let (host, new) = (api.guest().await, api.guest().await);
    let (status, room) = api
        .call(
            "POST",
            "/rooms",
            Some(&host),
            Some(json!({"seats": 4, "mode": "freestyle"})),
        )
        .await;
    assert_eq!(status, 200, "{room}");
    let (status, body) = answer(
        api.raw(on_rules(
            "POST",
            "/rooms/join",
            &new,
            json!({"code": room["code"]}),
            Some(NEWEST),
        ))
        .await,
    )
    .await;
    assert_eq!(
        (status, body["required"].as_u64(), body["yours"].as_u64()),
        (409, Some(u64::from(RULES_ONE)), Some(u64::from(NEWEST))),
        "a newer app is told the room is on rules 1: {body}"
    );
    assert!(
        body["message"].as_str().unwrap().contains("host"),
        "here it is the host's app that is behind: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn three_seat_rooms_are_freestyle_only_and_only_from_rules_two() {
    let api = Api::start().await;
    let host = api.guest().await;
    let create = |mode: &str, rules: Option<u32>| {
        on_rules(
            "POST",
            "/rooms",
            &host,
            json!({"seats": 3, "mode": mode}),
            rules,
        )
    };
    let (status, body) = answer(api.raw(create("freestyle", Some(NEWEST))).await).await;
    assert_eq!(status, 200, "three play Freestyle: {body}");
    for mode in ["classic", "disc_pool"] {
        let (status, body) = answer(api.raw(create(mode, Some(NEWEST))).await).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (400, Some("bad_seats")),
            "{mode} is white against black: three would be two against one: {body}"
        );
    }
    let (status, body) = answer(api.raw(create("freestyle", None)).await).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("bad_seats")),
        "rules 1 has no three-player game: {body}"
    );
    let (status, body) = answer(
        api.raw(on_rules(
            "POST",
            "/rooms",
            &host,
            json!({"seats": 5, "mode": "freestyle"}),
            Some(NEWEST),
        ))
        .await,
    )
    .await;
    assert_eq!((status, body["error"].as_str()), (400, Some("bad_seats")));
    api.stop().await;
}

#[tokio::test]
async fn a_version_the_server_does_not_play_cannot_open_a_room() {
    let api = Api::start().await;
    let host = api.guest().await;
    let two = json!({"seats": 2, "mode": "freestyle"});
    let (status, body) = answer(
        api.raw(on_rules(
            "POST",
            "/rooms",
            &host,
            two.clone(),
            Some(NEWEST + 1),
        ))
        .await,
    )
    .await;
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
            Some(u64::from(NEWEST)),
            Some(u64::from(NEWEST + 1))
        ),
        "an app ahead of the server is told the server's newest: {body}"
    );
    let request = on_rules("POST", "/rooms?rules=x", &host, two, None);
    let (status, body) = answer(api.raw(request).await).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("bad_rules")),
        "{body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn health_and_app_config_say_which_rules_versions_are_played() {
    let api = Api::start().await;
    let every = json!([RULES_ONE, NEWEST]);
    let (status, health) = api.call("GET", "/health", None, None).await;
    assert_eq!(status, 200);
    assert_eq!(health["rules"], every, "{health}");
    let response = api
        .raw(
            Request::builder()
                .uri("/carrom/v1/app-config")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    let etag = response.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    let (_, config) = answer(response).await;
    assert_eq!(
        config["rules"], every,
        "an app holds its Journey claims while its version is not listed: {config}"
    );
    assert!(
        etag.contains(&format!("rules-{RULES_ONE}.{NEWEST}")),
        "the ETag changes with the versions, or an app would keep a list from before: {etag}"
    );
    let unchanged = api
        .raw(
            Request::builder()
                .uri("/carrom/v1/app-config")
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(unchanged.status().as_u16(), 304);
    api.stop().await;
}

// ---- tournament rooms (carrom-guys docs/api.md, "Tournament rooms") ---------

/// Opens or closes tournament rooms in the served document. Every other flag
/// is absent, which counts as on.
async fn tournaments_flag(pool: &PgPool, open: bool) {
    sqlx::query(
        "insert into app_config (id, version, document) values (1, 2, $1)
         on conflict (id) do update set document = excluded.document",
    )
    .bind(json!({"config_version": 2, "flags": {"tournaments": open}}))
    .execute(pool)
    .await
    .unwrap();
}

/// A request from an app on `rules` that names `features` in
/// `x-client-features` (`None`: a build from before tournament rooms).
fn from_app(
    method: &str,
    path: &str,
    token: &str,
    body: Value,
    rules: Option<u32>,
    features: Option<&str>,
) -> Request<Body> {
    let mut request = on_rules(method, path, token, body, rules);
    if let Some(features) = features {
        request
            .headers_mut()
            .insert("x-client-features", features.parse().unwrap());
    }
    request
}

const SCREENS: Option<&str> = Some("tournaments");

/// A tournament room opened by `host` on the newest rules, with `seats`.
async fn tournament_room(api: &Api, host: &str, seats: u8) -> (String, String) {
    let (status, room) = answer(
        api.raw(from_app(
            "POST",
            "/rooms",
            host,
            json!({"seats": seats, "mode": "freestyle", "kind": "tournament"}),
            Some(NEWEST),
            SCREENS,
        ))
        .await,
    )
    .await;
    assert_eq!(status, 200, "{room}");
    (
        room["room_id"].as_str().unwrap().to_owned(),
        room["code"].as_str().unwrap().to_owned(),
    )
}

async fn join_from(
    api: &Api,
    token: &str,
    code: &str,
    rules: Option<u32>,
    features: Option<&str>,
) -> (u16, Value) {
    answer(
        api.raw(from_app(
            "POST",
            "/rooms/join",
            token,
            json!({"code": code}),
            rules,
            features,
        ))
        .await,
    )
    .await
}

#[tokio::test]
async fn a_tournament_room_seats_three_to_eight_and_says_its_kind() {
    let api = Api::start().await;
    tournaments_flag(&api.pool, true).await;
    let host = api.guest().await;
    let create = |body: Value| {
        let api = &api;
        let host = host.clone();
        async move {
            answer(
                api.raw(from_app(
                    "POST",
                    "/rooms",
                    &host,
                    body,
                    Some(NEWEST),
                    SCREENS,
                ))
                .await,
            )
            .await
        }
    };
    for seats in [3, 8] {
        let (status, room) =
            create(json!({"seats": seats, "mode": "classic", "kind": "tournament"})).await;
        assert_eq!(status, 200, "{seats} seats is a tournament: {room}");
        assert_eq!(room["kind"], "tournament", "the answer says what was made");
    }
    for seats in [2, 9] {
        let (status, body) =
            create(json!({"seats": seats, "mode": "freestyle", "kind": "tournament"})).await;
        assert_eq!(
            (status, body["error"].as_str(), body["message"].as_str()),
            (
                400,
                Some("bad_seats"),
                Some("a tournament has 3 to 8 players")
            ),
            "{seats} seats: {body}"
        );
    }
    let (status, body) = create(json!({"seats": 4, "mode": "freestyle", "kind": "league"})).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (400, Some("bad_kind")),
        "{body}"
    );
    let (status, room) = create(json!({"seats": 2, "mode": "freestyle"})).await;
    assert_eq!(
        (status, room["kind"].as_str()),
        (200, Some("friendly")),
        "no kind is a friendly room, as it always was: {room}"
    );
    let (status, room) = answer(
        api.raw(from_app(
            "POST",
            "/rooms",
            &host,
            json!({"seats": 5, "mode": "disc_pool", "kind": "tournament"}),
            None,
            SCREENS,
        ))
        .await,
    )
    .await;
    assert_eq!(status, 200, "1-against-1 is every version's game: {room}");
    let (kind, seats, rules): (String, i16, i32) =
        sqlx::query_as("select kind, seats, rules from rooms where id = $1")
            .bind(Uuid::parse_str(room["room_id"].as_str().unwrap()).unwrap())
            .fetch_one(&api.pool)
            .await
            .unwrap();
    assert_eq!(
        (kind.as_str(), seats, rules),
        ("tournament", 5, i32::try_from(RULES_ONE).unwrap()),
        "the creator's rules version, as for any room"
    );
    api.stop().await;
}

#[tokio::test]
async fn tournament_rooms_stay_shut_until_the_flag_opens_them() {
    let api = Api::start().await;
    let host = api.guest().await;
    let tournament = json!({"seats": 4, "mode": "freestyle", "kind": "tournament"});
    let (status, body) = answer(
        api.raw(from_app(
            "POST",
            "/rooms",
            &host,
            tournament.clone(),
            Some(NEWEST),
            SCREENS,
        ))
        .await,
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (403, Some("feature_disabled")),
        "a fresh server ships them off: {body}"
    );
    let (status, friendly) = api
        .call(
            "POST",
            "/rooms",
            Some(&host),
            Some(json!({"seats": 2, "mode": "freestyle"})),
        )
        .await;
    assert_eq!(status, 200, "friendly rooms are not behind it: {friendly}");

    tournaments_flag(&api.pool, true).await;
    let (_, code) = tournament_room(&api, &host, 4).await;
    tournaments_flag(&api.pool, false).await;
    let guest = api.guest().await;
    let (status, body) = join_from(&api, &guest, &code, Some(NEWEST), SCREENS).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (403, Some("feature_disabled")),
        "joining one is shut too: {body}"
    );
    api.stop().await;
}

#[tokio::test]
async fn an_older_app_is_told_to_update_before_any_other_refusal_of_a_tournament_join() {
    let api = Api::start().await;
    tournaments_flag(&api.pool, true).await;
    let host = api.guest().await;
    let (_, code) = tournament_room(&api, &host, 3).await;

    let old = api.guest().await;
    let (status, body) = join_from(&api, &old, &code, None, None).await;
    assert_eq!(
        (status, body["error"].as_str(), body["message"].as_str()),
        (
            409,
            Some("room_needs_update"),
            Some("This is a tournament room. Update Carrom Guys to join it.")
        ),
        "before rules_mismatch, because an update fixes both: {body}"
    );
    let (status, body) = join_from(&api, &old, &code, None, SCREENS).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("rules_mismatch")),
        "with the screens, the version is the next thing wrong: {body}"
    );

    for _ in 0..2 {
        let guest = api.guest().await;
        let (status, joined) = join_from(&api, &guest, &code, Some(NEWEST), SCREENS).await;
        assert_eq!(status, 200, "{joined}");
        assert_eq!(joined["kind"], "tournament", "the join says what it joined");
    }
    let (status, body) = join_from(&api, &old, &code, Some(NEWEST), None).await;
    assert_eq!(
        body["error"].as_str(),
        Some("room_needs_update"),
        "a full room still tells an older app to update first ({status})"
    );
    let late = api.guest().await;
    let (status, body) = join_from(&api, &late, &code, Some(NEWEST), SCREENS).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (409, Some("room_full")),
        "{body}"
    );
    let (status, body) = answer(
        api.raw(on_rules(
            "POST",
            "/rooms/join?features=tournaments",
            &late,
            json!({"code": code}),
            Some(NEWEST),
        ))
        .await,
    )
    .await;
    assert_eq!(
        body["error"].as_str(),
        Some("room_full"),
        "the features may come as a query parameter too ({status})"
    );
    api.stop().await;
}

#[tokio::test]
async fn a_tournament_room_is_left_like_any_room_and_its_invite_says_what_it_is() {
    let api = Api::start().await;
    tournaments_flag(&api.pool, true).await;
    let (host, friend) = (api.guest().await, api.guest().await);
    let code_of = |token: String| {
        let api = &api;
        async move {
            api.call("GET", "/me", Some(&token), None).await.1["user"]["public_id"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let (host_code, friend_code) = (code_of(host.clone()).await, code_of(friend.clone()).await);
    for (from, to) in [(&host, &friend_code), (&friend, &host_code)] {
        let (status, body) = api
            .call(
                "POST",
                "/friends/requests",
                Some(from),
                Some(json!({"public_id": to})),
            )
            .await;
        assert!(status == 201 || status == 200, "{body}");
    }
    let (id, code) = tournament_room(&api, &host, 4).await;
    let (status, _) = api
        .call(
            "POST",
            &format!("/rooms/{id}/invite"),
            Some(&host),
            Some(json!({"public_id": friend_code})),
        )
        .await;
    assert_eq!(status, 204);
    let (_, inbox) = api.call("GET", "/notifications", Some(&friend), None).await;
    let invite = inbox["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "room_invite")
        .expect("the invite is in the inbox");
    assert_eq!(
        (
            invite["data"]["code"].as_str(),
            invite["data"]["kind"].as_str()
        ),
        (Some(code.as_str()), Some("tournament")),
        "the app can say tournament before it follows the invite: {invite}"
    );

    let (status, _) = join_from(&api, &friend, &code, Some(NEWEST), SCREENS).await;
    assert_eq!(status, 200);
    let (status, _) = api
        .call("DELETE", &format!("/rooms/{id}"), Some(&friend), None)
        .await;
    assert_eq!(status, 204, "leaving a tournament room always works");
    api.stop().await;
}

#[tokio::test]
async fn every_member_of_a_tournament_room_gets_its_one_voice_channel() {
    let api = Api::start_with_voice().await;
    tournaments_flag(&api.pool, true).await;
    let host = api.guest().await;
    let (id, code) = tournament_room(&api, &host, 8).await;
    let mut members = vec![host];
    for _ in 0..2 {
        let guest = api.guest().await;
        let (status, _) = join_from(&api, &guest, &code, Some(NEWEST), SCREENS).await;
        assert_eq!(status, 200);
        members.push(guest);
    }
    let mut rooms = std::collections::BTreeSet::new();
    for token in &members {
        let (status, body) = api
            .call("POST", &format!("/rooms/{id}/voice"), Some(token), None)
            .await;
        assert_eq!(status, 200, "every member, whatever they are doing: {body}");
        rooms.insert(body["room"].as_str().unwrap().to_owned());
    }
    assert_eq!(
        rooms.into_iter().collect::<Vec<_>>(),
        vec![format!("carrom-room-{id}")],
        "one channel for the whole room"
    );
    api.stop().await;
}

#[tokio::test]
async fn trophies_are_counted_from_finished_tournaments_on_me_and_on_friends() {
    let api = Api::start().await;
    let (champ, friend) = (api.guest().await, api.guest().await);
    let champ_id = api.user_id(&champ).await;
    let (_, me) = api.call("GET", "/me", Some(&champ), None).await;
    assert_eq!(me["tournament_trophies"], 0, "none won yet: {me}");
    for (status, champion) in [
        ("finished", Some(champ_id)),
        ("finished", Some(champ_id)),
        ("finished", None),
        ("abandoned", None),
        ("running", None),
    ] {
        sqlx::query(
            "insert into tournaments (id, room_id, host_id, rules, mode, entrants, status, ended, \
                                      bracket, view, champion_id, version, started_at, finished_at) \
             values ($1, $2, $3, 2, 'freestyle', array[$3]::uuid[], $4, \
                     case when $4 = 'abandoned' then 'closed' end, '{}', '{}', $5, 1, now(), \
                     case when $4 = 'running' then null else now() end)",
        )
        .bind(Uuid::new_v4())
        .bind(Uuid::new_v4())
        .bind(champ_id)
        .bind(status)
        .bind(champion)
        .execute(&api.pool)
        .await
        .unwrap();
    }
    let (_, me) = api.call("GET", "/me", Some(&champ), None).await;
    assert_eq!(
        me["tournament_trophies"], 2,
        "one per finished tournament won, and nothing for one abandoned or running: {me}"
    );
    let champ_code = me["user"]["public_id"].as_str().unwrap().to_owned();
    let friend_code = api.call("GET", "/me", Some(&friend), None).await.1["user"]["public_id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (from, to) in [(&champ, &friend_code), (&friend, &champ_code)] {
        api.call(
            "POST",
            "/friends/requests",
            Some(from),
            Some(json!({"public_id": to})),
        )
        .await;
    }
    let (_, friends) = api.call("GET", "/friends", Some(&friend), None).await;
    assert_eq!(
        friends["friends"][0]["tournament_trophies"], 2,
        "a friend's trophies show on the friends list: {friends}"
    );
    api.stop().await;
}

#[tokio::test]
async fn the_dashboard_lists_each_rooms_kind() {
    let api = Api::start_with_admin("s3cret-admin").await;
    tournaments_flag(&api.pool, true).await;
    let host = api.guest().await;
    let (id, _) = tournament_room(&api, &host, 4).await;
    let (status, body) = api.admin("GET", "/admin/rooms", "s3cret-admin", None).await;
    assert_eq!(status, 200, "{body}");
    let room = body["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id.as_str())
        .expect("listed");
    assert_eq!(room["kind"], "tournament");
    assert_eq!(
        body["tournaments_running"], 0,
        "a deploy can see that none is running: {body}"
    );
    api.stop().await;
}
