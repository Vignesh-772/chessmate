//! ChessMate server entry point.
//!
//! Phase 0 scope: boot, connect to Postgres and Valkey, and answer a health
//! check that tells the truth about both. Matchmaking, the WebSocket gateway
//! and the config service arrive in later phases.

use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use tower_http::trace::TraceLayer;

#[derive(Clone)]
struct AppState {
    db: sqlx::PgPool,
    cache: redis::Client,
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    version: &'static str,
    postgres: Dependency,
    valkey: Dependency,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum Dependency {
    Up { latency_ms: u128 },
    Down { error: String },
}

impl Dependency {
    fn is_up(&self) -> bool {
        matches!(self, Dependency::Up { .. })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "server=debug,tower_http=debug".into()),
        )
        .init();

    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://chessmate:chessmate@localhost:5432/chessmate".into());
    let valkey_url =
        std::env::var("VALKEY_URL").unwrap_or_else(|_| "redis://localhost:6379".into());

    // Lazy pool: the server boots even when Postgres is not up yet, and /health
    // reports the truth rather than the process refusing to start. That keeps
    // "is the server running" and "is the database reachable" separate
    // questions, which matters the first time one fails in production.
    let db = sqlx::postgres::PgPoolOptions::new()
        .max_connections(16)
        .acquire_timeout(Duration::from_secs(3))
        .connect_lazy(&database_url)?;
    let cache = redis::Client::open(valkey_url)?;

    let state = AppState { db, cache };
    let app = Router::new()
        .route("/health", get(health))
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let bind = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("chessmate server listening on {bind}");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn health(State(state): State<AppState>) -> (StatusCode, Json<Health>) {
    let postgres = time_it(sqlx::query("SELECT 1").execute(&state.db)).await;
    let valkey = time_it(async {
        let mut conn = state.cache.get_multiplexed_async_connection().await?;
        redis::cmd("PING").query_async::<String>(&mut conn).await
    })
    .await;

    let ok = postgres.is_up() && valkey.is_up();
    let body = Health {
        status: if ok { "ok" } else { "degraded" },
        version: env!("CARGO_PKG_VERSION"),
        postgres,
        valkey,
    };
    // 503 when a dependency is down, so a load balancer can act on it without
    // parsing the body.
    let code = if ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (code, Json(body))
}

async fn time_it<T, E: std::fmt::Display>(fut: impl Future<Output = Result<T, E>>) -> Dependency {
    let started = std::time::Instant::now();
    match fut.await {
        Ok(_) => Dependency::Up {
            latency_ms: started.elapsed().as_millis(),
        },
        Err(e) => Dependency::Down {
            error: e.to_string(),
        },
    }
}
