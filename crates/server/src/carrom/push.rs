//! Push notifications through Firebase Cloud Messaging (HTTP v1).
//!
//! Off unless `CARROM_FCM_SERVICE_ACCOUNT` holds a service account's JSON (or a
//! path to it) for the `carrom-guys` Firebase project. The inbox works either
//! way; push only mirrors it to the phone. Sending never blocks a request.

use std::sync::{Arc, OnceLock};

use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::config_source::ServiceAccount;
use crate::google_auth::ServiceAccountTokens;

const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";

struct Fcm {
    tokens: ServiceAccountTokens,
    project: String,
    http: reqwest::Client,
}

fn fcm() -> Option<Arc<Fcm>> {
    static FCM: OnceLock<Option<Arc<Fcm>>> = OnceLock::new();
    FCM.get_or_init(|| {
        let raw = std::env::var("CARROM_FCM_SERVICE_ACCOUNT").ok()?;
        let json = if raw.trim_start().starts_with('{') { raw } else { std::fs::read_to_string(raw.trim()).ok()? };
        let account: ServiceAccount = match serde_json::from_str(&json) {
            Ok(a) => a,
            Err(error) => {
                tracing::error!(%error, "CARROM_FCM_SERVICE_ACCOUNT is not a service account; push is off");
                return None;
            }
        };
        let http = reqwest::Client::new();
        Some(Arc::new(Fcm {
            project: account.project_id.clone(),
            tokens: ServiceAccountTokens::new(account, SCOPE, http.clone()),
            http,
        }))
    })
    .clone()
}

/// Sends a notification to every phone this player registered. Returns at
/// once; delivery happens on a background task, and a token FCM no longer
/// knows is forgotten.
pub async fn send(pool: &PgPool, user: Uuid, title: &str, body: &str) {
    let Some(fcm) = fcm() else { return };
    let tokens: Vec<(String,)> =
        match sqlx::query_as("select token from push_tokens where user_id = $1")
            .bind(user)
            .fetch_all(pool)
            .await
        {
            Ok(t) => t,
            Err(error) => {
                tracing::warn!(%error, "could not read push tokens");
                return;
            }
        };
    if tokens.is_empty() {
        return;
    }
    let (pool, title, body) = (pool.clone(), title.to_owned(), body.to_owned());
    tokio::spawn(async move {
        let access = match fcm.tokens.get().await {
            Ok(a) => a,
            Err(error) => {
                tracing::warn!(%error, "no FCM access token");
                return;
            }
        };
        let url = format!(
            "https://fcm.googleapis.com/v1/projects/{}/messages:send",
            fcm.project
        );
        for (token,) in tokens {
            let message = json!({"message": {
                "token": token,
                "notification": {"title": title, "body": body},
                "android": {"priority": "high", "notification": {"channel_id": "carrom_general"}},
            }});
            match fcm
                .http
                .post(&url)
                .bearer_auth(&access)
                .json(&message)
                .send()
                .await
            {
                Ok(r)
                    if r.status() == reqwest::StatusCode::NOT_FOUND
                        || r.status() == reqwest::StatusCode::GONE =>
                {
                    let _ = sqlx::query("delete from push_tokens where token = $1")
                        .bind(&token)
                        .execute(&pool)
                        .await;
                }
                Ok(r) if !r.status().is_success() => {
                    tracing::warn!(status = %r.status(), "FCM refused a message")
                }
                Ok(_) => {}
                Err(error) => tracing::warn!(%error, "FCM unreachable"),
            }
        }
    });
}
