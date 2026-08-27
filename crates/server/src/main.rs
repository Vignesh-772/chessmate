//! ChessMate server entry point.
//!
//! Thin on purpose: everything worth testing lives in the library so the
//! integration tests can reach it.

use std::sync::Arc;
use std::time::Duration;

use server::api::{AppState, Verifiers, router};
use server::auth::jwt::Jwt;
use server::auth::verifier::DeviceVerifier;
use server::store;
use tower_http::trace::TraceLayer;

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

    let state = AppState {
        db,
        cache: redis::Client::open(valkey_url)?,
        jwt: Jwt::new(secret.as_bytes()),
        // Google and Apple need real credentials; a development instance runs
        // without them and serves guests only.
        verifiers: Arc::new(Verifiers {
            google: None,
            apple: None,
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

    let app = router(state).layer(TraceLayer::new_for_http());
    let bind = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("chessmate server listening on {bind}");
    axum::serve(listener, app).await?;
    Ok(())
}
