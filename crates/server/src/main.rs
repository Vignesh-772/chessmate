//! ChessMate server entry point.
//!
//! Thin on purpose: everything worth testing lives in the library so the
//! integration tests can reach it.

use std::sync::Arc;
use std::time::Duration;

use server::api::{AppState, Verifiers};
use server::auth::jwt::Jwt;
use server::auth::verifier::{
    self, APPLE_JWKS_URL, DeviceVerifier, GOOGLE_JWKS_URL, Jwks, OidcVerifier,
};
use server::store;
use tower_http::trace::TraceLayer;

/// Builds the Google verifier, if this deployment has been given client ids.
///
/// `GOOGLE_CLIENT_IDS` is a comma-separated list of every OAuth client id that
/// may appear in a token's `aud`, and it is a list because Android and iOS mint
/// tokens for different ones: Android for the **web** client id the app passes
/// as `serverClientId`, iOS for the **iOS** client id. Configuring only one is
/// what makes sign-in work on one platform and fail on the other.
///
/// A failure to fetch the keys is not a failure to boot. The verifier is built
/// with an empty key set and the refresher fills it in on its next pass —
/// exactly like the lazy database pool above, and for the same reason: "the
/// server is up" and "Google is reachable" are separate questions, and a server
/// that refuses to start over the second one takes offline play down with it.
///
/// `variable` names the list to read: each app has its own OAuth clients, so
/// its own list (ADR 0011).
async fn google_verifier(variable: &str) -> Option<Arc<OidcVerifier>> {
    oidc_verifier("Google", variable, GOOGLE_JWKS_URL, OidcVerifier::google).await
}

/// Builds ChessMate's Apple verifier, if this deployment has been given bundle
/// ids.
///
/// `APPLE_CLIENT_IDS` is ChessMate's bundle id (`in.vickapp.chessmate`). App
/// Review requires Sign in with Apple beside Google on iOS (guideline 4.8), so
/// a deployment serving the iOS app needs both set. Carrom's Apple sign-in is
/// not this: it checks a nonce and has its own settings (`CARROM_APPLE_*`,
/// `carrom::apple`).
async fn apple_verifier() -> Option<Arc<OidcVerifier>> {
    oidc_verifier(
        "Apple",
        "APPLE_CLIENT_IDS",
        APPLE_JWKS_URL,
        OidcVerifier::apple,
    )
    .await
}

/// The shared half of [`google_verifier`] and [`apple_verifier`].
async fn oidc_verifier(
    issuer: &str,
    variable: &str,
    jwks_url: &str,
    build: fn(Vec<String>, Jwks) -> OidcVerifier,
) -> Option<Arc<OidcVerifier>> {
    let audiences: Vec<String> = std::env::var(variable)
        .unwrap_or_default()
        .split(',')
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .collect();

    if audiences.is_empty() {
        tracing::warn!("{variable} not set — {issuer} sign-in is disabled for it");
        return None;
    }

    let keys = match verifier::fetch_jwks(&reqwest::Client::new(), jwks_url).await {
        Ok(keys) => {
            tracing::info!(
                count = keys.keys.len(),
                audiences = audiences.len(),
                "{issuer} sign-in enabled"
            );
            keys
        }
        Err(e) => {
            tracing::error!(
                %e,
                "could not fetch {issuer}'s signing keys at boot; sign-in will fail until the next refresh"
            );
            Jwks { keys: Vec::new() }
        }
    };

    Some(Arc::new(build(audiences, keys)))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "server=debug,tower_http=info".into()),
        )
        .init();

    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://chessmate:chessmate@localhost:5432/chessmate".into());
    let valkey_url =
        std::env::var("VALKEY_URL").unwrap_or_else(|_| "redis://localhost:6379".into());

    // Lazy pool: the server boots even when Postgres is not up yet, and /health
    // reports the truth rather than the process refusing to start. That keeps
    // "is the server running" and "is the database reachable" separate
    // questions, which matters the first time one of them fails in production.
    let db = sqlx::postgres::PgPoolOptions::new()
        .max_connections(16)
        .acquire_timeout(Duration::from_secs(3))
        .connect_lazy(&database_url)?;

    match store::migrate(&db).await {
        Ok(()) => tracing::info!("migrations up to date"),
        Err(e) => tracing::error!(%e, "migrations failed; /health will report it"),
    }

    let secret = std::env::var("JWT_SECRET").unwrap_or_else(|_| {
        // A fixed development secret is better than a random one: a random
        // secret silently invalidates every session on restart, which looks
        // like a bug in the client.
        tracing::warn!("JWT_SECRET is unset — using the development secret");
        "chessmate-development-secret-do-not-ship".to_owned()
    });

    // Voice stays off unless a real secret is configured. A placeholder would
    // mint tokens LiveKit rejects, which is a worse failure than an honest
    // "voice is not set up on this server".
    let livekit_url = std::env::var("LIVEKIT_URL").unwrap_or_default();
    let livekit = match (
        std::env::var("LIVEKIT_API_KEY")
            .ok()
            .filter(|k| !k.is_empty()),
        std::env::var("LIVEKIT_API_SECRET")
            .ok()
            .filter(|s| !s.is_empty() && s != "PLACEHOLDER_NOT_SET"),
    ) {
        (Some(key), Some(secret)) => {
            tracing::info!("voice enabled");
            Some(server::voice::LiveKit::new(key, secret))
        }
        _ => {
            tracing::warn!("LIVEKIT_API_SECRET not set — voice is disabled");
            None
        }
    };

    // Chosen by CONFIG_SOURCE: the database, or Firebase Remote Config.
    let config_service = server::config_source::from_env(db.clone());

    let google = google_verifier("GOOGLE_CLIENT_IDS").await;
    let apple = apple_verifier().await;

    // Signing keys rotate. Fetching them once at boot works for days and then
    // silently stops working, which is the worst shape a failure can have.
    for (verifier, url) in [
        (google.clone(), GOOGLE_JWKS_URL),
        (apple.clone(), APPLE_JWKS_URL),
    ] {
        if let Some(verifier) = verifier {
            tokio::spawn(verifier::refresh_forever(
                verifier,
                url.to_owned(),
                Duration::from_secs(60 * 60),
            ));
        }
    }

    // A config change should land without waiting for somebody to make a
    // request. See `watch_forever`: Remote Config cannot push to a server, so
    // this is a poll — made affordable by the ETag, which turns "has anything
    // changed" into a request with no body.
    {
        let config_service = config_service.clone();
        let every = std::env::var("CONFIG_WATCH_SECONDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .map_or(Duration::from_secs(30), Duration::from_secs);
        tokio::spawn(server::config_source::watch_forever(config_service, every));
    }

    // Deleted accounts are erased an hour at a time rather than on a timer set
    // per account: a sweep is idempotent, survives a restart mid-grace-period,
    // and cannot leave a row behind because a process died at the wrong moment.
    //
    // Without this the "deletion" is a flag that never becomes a deletion,
    // which is the one outcome the feature must not have.
    {
        let db = db.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60 * 60));
            // Said once, because the sweep itself is silent when there is
            // nothing to erase — which is almost always. Without this line a
            // task that never spawned and a task with no work to do look
            // exactly the same in the logs, and the first you would know is
            // accounts piling up unerased.
            tracing::info!(
                grace_hours = server::store::DELETION_GRACE.num_hours(),
                "sweeping deleted accounts hourly"
            );
            loop {
                tick.tick().await;
                match server::store::purge_expired_deletions(&db).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(count = n, "erased accounts past their grace period"),
                    // A sweep that cannot run is not a reason to stop serving
                    // chess. The next tick tries again.
                    Err(error) => tracing::error!(%error, "could not sweep deleted accounts"),
                }
            }
        });
    }

    let state = AppState {
        db,
        cache: redis::Client::open(valkey_url)?,
        jwt: Jwt::new(secret.as_bytes()),
        // Google and Apple need real credentials; a development instance runs
        // without them and serves guests only.
        verifiers: Arc::new(Verifiers {
            google,
            apple,
            device: DeviceVerifier,
        }),
        live: server::ws::Live::default(),
        // Absent unless deliberately set. Configuration stays read-only on any
        // server that has not been given a secret for it.
        admin_token: std::env::var("ADMIN_TOKEN").ok().filter(|t| t.len() >= 16),
        config: config_service,
        livekit: Arc::new(livekit),
        livekit_url,
    };

    // Flagging, abandonment and queue fallbacks are driven from here: none of
    // them can be triggered by an incoming request, because the whole point of
    // each is that nothing is arriving.
    server::ws::spawn_caretaker(state.clone());

    let carrom = carrom_state(state.admin_token.clone()).await;
    let app = server::platform::router(state, Some(carrom)).layer(TraceLayer::new_for_http());
    let bind = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("chessmate server listening on {bind}");
    // With the peer's address: carrom's link codes count wrong guesses per
    // address, and a request that did not come through Caddy has no
    // X-Forwarded-For to say it.
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

/// Carrom Guys: its own database, secret and Google clients (ADR 0011).
///
/// Nothing here can stop the server booting. The pool is lazy and a missing
/// database or failed migration is logged and reported by
/// `/carrom/v1/health`, as chess's are by `/health`.
async fn carrom_state(admin_token: Option<String>) -> server::carrom::CarromState {
    use server::carrom::{CarromState, db};

    let url = std::env::var("DATABASE_URL_CARROM").unwrap_or_else(|_| db::DEFAULT_URL.to_owned());
    if let Err(error) = db::ensure_database(&url).await {
        tracing::error!(%error, "could not create the carrom database; create it by hand");
    }
    let pool = db::lazy_pool(&url).unwrap_or_else(|error| {
        tracing::error!(%error, "DATABASE_URL_CARROM is not usable; falling back to the local default");
        db::lazy_pool(db::DEFAULT_URL).expect("the default url parses")
    });
    match db::migrate(&pool).await {
        Ok(()) => tracing::info!("carrom migrations up to date"),
        Err(e) => tracing::error!(%e, "carrom migrations failed; /carrom/v1/health will report it"),
    }
    // Before the hub serves anyone: a tournament still running in the
    // database was running in the hub this restart emptied. It ends,
    // abandoned, and its host gets the card back (carrom-guys ADR 0007).
    match server::carrom::tournaments::end_interrupted(&pool).await {
        Ok(done) if done.abandoned > 0 || done.refunded > 0 => tracing::warn!(
            abandoned = done.abandoned,
            refunded = done.refunded,
            "a restart ended carrom tournaments in progress; their hosts' cards were given back"
        ),
        Ok(_) => {}
        Err(error) => {
            tracing::error!(%error, "could not end the carrom tournaments a restart interrupted");
        }
    }

    // Its own secret: a leaked chess key must not mint carrom sessions.
    let secret = std::env::var("JWT_SECRET_CARROM").unwrap_or_else(|_| {
        tracing::warn!("JWT_SECRET_CARROM is unset — using the development secret");
        "carrom-development-secret-do-not-ship".to_owned()
    });

    let mut state = CarromState::new(pool.clone(), secret.as_bytes(), Duration::from_secs(60));
    let google = google_verifier("CARROM_GOOGLE_CLIENT_IDS").await;
    if let Some(verifier) = google.clone() {
        tokio::spawn(verifier::refresh_forever(
            verifier,
            GOOGLE_JWKS_URL.to_owned(),
            Duration::from_secs(60 * 60),
        ));
    }
    state.verifiers = Arc::new(Verifiers {
        google,
        apple: None,
        device: DeviceVerifier,
    });
    state.admin_token = admin_token;
    state.admin_origins =
        server::carrom::admin::origins(std::env::var("CARROM_ADMIN_ORIGINS").ok().as_deref());
    // Play Games codes are checked with Google per sign-in, so there are no
    // keys to fetch or refresh here, just the web client's id and secret.
    state.play_games = server::carrom::play_games::PlayGames::from_env().map(Arc::new);
    state.voice = server::carrom::voice::Voice::from_env().map(Arc::new);
    state.store_verifier = store_verifier();
    state.ads = ssv_verifier();
    // Sign in with Apple: keys fetched now and hourly after (and on a key id
    // we do not hold), as Google's are.
    state.apple = server::carrom::apple::Apple::from_env().await.map(Arc::new);
    if let Some(apple) = state.apple.clone() {
        tokio::spawn(verifier::refresh_forever(
            apple.verifier(),
            apple.keys_url().to_owned(),
            Duration::from_secs(60 * 60),
        ));
    }

    // The same deletion promise as chess, on carrom's own accounts, with
    // Apple's tokens revoked first.
    {
        let state = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60 * 60));
            loop {
                tick.tick().await;
                match state.sweep_deletions().await {
                    Ok(0) => {}
                    Ok(n) => {
                        tracing::info!(count = n, "erased carrom accounts past their grace period")
                    }
                    Err(error) => {
                        tracing::error!(%error, "could not sweep deleted carrom accounts")
                    }
                }
            }
        });
    }

    server::carrom::live::spawn_caretaker(state.clone());
    state
}

/// `STORE_MODE=play` checks purchases with Google Play and needs
/// `PLAY_PACKAGE_NAME` and `PLAY_SERVICE_ACCOUNT_JSON`. Anything else, or a
/// Play setup that cannot be read, is the fake store, which only ever accepts
/// `test-` tokens, so a misconfiguration cannot turn into free coins.
fn store_verifier() -> Arc<dyn server::carrom::iap::StoreVerifier> {
    use server::carrom::iap::{FakeStore, PlayStore};
    if std::env::var("STORE_MODE").as_deref() != Ok("play") {
        tracing::warn!("STORE_MODE is not play — purchases use the fake store (test- tokens only)");
        return Arc::new(FakeStore);
    }
    let package = std::env::var("PLAY_PACKAGE_NAME").unwrap_or_default();
    let account = std::env::var("PLAY_SERVICE_ACCOUNT_JSON").unwrap_or_default();
    match PlayStore::new(package, &account) {
        Ok(play) => Arc::new(play),
        Err(error) => {
            tracing::error!(%error, "PLAY_SERVICE_ACCOUNT_JSON is unusable — falling back to the fake store");
            Arc::new(FakeStore)
        }
    }
}

/// `ADS_SSV_MODE=insecure-dev` accepts unsigned AdMob callbacks, for local runs
/// only. Otherwise the keys are fetched now and hourly after (a minute after a
/// failure), and whenever a callback names a key id we do not hold.
fn ssv_verifier() -> Arc<server::carrom::ads::SsvVerifier> {
    use server::carrom::ads::{SsvMode, SsvVerifier, refresh_forever};
    if std::env::var("ADS_SSV_MODE").as_deref() == Ok("insecure-dev") {
        tracing::warn!("ADS_SSV_MODE=insecure-dev — AdMob callbacks are NOT verified");
        return Arc::new(SsvVerifier::new(SsvMode::InsecureDev));
    }
    let verifier = Arc::new(SsvVerifier::new(SsvMode::Verify));
    tokio::spawn(refresh_forever(
        verifier.clone(),
        Duration::from_secs(60 * 60),
    ));
    verifier
}
