//! Google Play Games sign-in (the contract of 3 October 2026, §4).
//!
//! The app signs in with Play Games Services v2 and asks for a one-time
//! server auth code for the carrom-guys web client. We trade the code for an
//! access token, ask Games who that token belongs to, and the player id is
//! the identity: provider `play_games`, subject `playerId`.
//!
//! Unlike a Google id token, a code cannot be checked offline: both steps are
//! calls to Google. That is why this lives beside the shared `Verifiers`
//! rather than in them; carrom's sign-in handlers verify first and hand the
//! accounts code an identity.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::auth::verifier::VerifiedIdentity;

/// The provider name a client sends, and the identity's provider.
pub const PROVIDER: &str = "play_games";

/// Where a server auth code is exchanged.
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// Who an access token belongs to, as Games sees them.
pub const PLAYER_URL: &str = "https://games.googleapis.com/games/v1/players/me";

#[derive(Debug, thiserror::Error)]
pub enum PlayGamesError {
    /// Google would not take the code: expired, already used, or not a code.
    /// The player can try again with a fresh one.
    #[error("google refused the server auth code: {0}")]
    Refused(String),
    /// Google could not be asked, or refused us rather than the code (a wrong
    /// client secret, the Games API switched off). Nothing the player can fix.
    #[error("play games could not be reached: {0}")]
    Unavailable(String),
}

/// How long a code spent on a sign-in that stopped at the age gate stays good
/// for the retry that answers it.
const AGE_GATE_GRACE: Duration = Duration::from_secs(10 * 60);
/// A ceiling on remembered codes, so a flood of new sign-ins that never
/// answer the age gate cannot grow the map without bound.
const AGE_GATE_MAX: usize = 10_000;

/// Verifies Play Games server auth codes for one OAuth client.
pub struct PlayGames {
    client_id: String,
    client_secret: String,
    token_url: String,
    player_url: String,
    http: reqwest::Client,
    /// Codes Google has already redeemed for a sign-in that stopped at
    /// `age_bracket_required`, by their hash. Google redeems a code once, so
    /// without this the app's natural retry (ask the age, send the same
    /// request again) would fail as a bad code.
    awaiting_age: Mutex<HashMap<[u8; 32], (VerifiedIdentity, Instant)>>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Player {
    #[serde(default)]
    player_id: String,
    #[serde(default)]
    display_name: Option<String>,
}

impl PlayGames {
    #[must_use]
    pub fn new(client_id: String, client_secret: String) -> Self {
        Self {
            client_id,
            client_secret,
            token_url: TOKEN_URL.to_owned(),
            player_url: PLAYER_URL.to_owned(),
            // A sign-in waiting on Google must not hold the request forever;
            // the app shows a spinner for the whole of it.
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
            awaiting_age: Mutex::new(HashMap::new()),
        }
    }

    fn key(code: &str) -> [u8; 32] {
        Sha256::digest(code.trim().as_bytes()).into()
    }

    /// Keeps a verified identity for the retry that answers the age gate.
    pub fn await_age(&self, code: &str, identity: VerifiedIdentity) {
        let mut map = self.awaiting_age.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (_, at)| at.elapsed() < AGE_GATE_GRACE);
        if map.len() < AGE_GATE_MAX {
            map.insert(Self::key(code), (identity, Instant::now()));
        }
    }

    /// The identity a code was verified as on a sign-in that stopped at the
    /// age gate, taken out so the code cannot sign in twice.
    pub fn take_awaiting_age(&self, code: &str) -> Option<VerifiedIdentity> {
        let mut map = self.awaiting_age.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(&Self::key(code))
            .filter(|(_, at)| at.elapsed() < AGE_GATE_GRACE)
            .map(|(identity, _)| identity)
    }

    /// Points both calls somewhere else: a local stand-in for Google, in
    /// tests and on a development machine.
    #[must_use]
    pub fn with_endpoints(mut self, token_url: String, player_url: String) -> Self {
        self.token_url = token_url;
        self.player_url = player_url;
        self
    }

    /// From `CARROM_PLAY_GAMES_CLIENT_ID` and `CARROM_PLAY_GAMES_CLIENT_SECRET`.
    /// Either one unset means the provider is not configured. The endpoints
    /// can be moved with `CARROM_PLAY_GAMES_TOKEN_URL` and
    /// `CARROM_PLAY_GAMES_PLAYER_URL`, for a local mock; production leaves
    /// them unset.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let (Some(id), Some(secret)) = (
            var("CARROM_PLAY_GAMES_CLIENT_ID"),
            var("CARROM_PLAY_GAMES_CLIENT_SECRET"),
        ) else {
            tracing::warn!(
                "CARROM_PLAY_GAMES_CLIENT_ID or _SECRET not set — Play Games sign-in is disabled"
            );
            return None;
        };
        let play = Self::new(id, secret).with_endpoints(
            var("CARROM_PLAY_GAMES_TOKEN_URL").unwrap_or_else(|| TOKEN_URL.to_owned()),
            var("CARROM_PLAY_GAMES_PLAYER_URL").unwrap_or_else(|| PLAYER_URL.to_owned()),
        );
        tracing::info!("Play Games sign-in enabled");
        Some(play)
    }

    /// Who a server auth code belongs to.
    ///
    /// # Errors
    /// [`PlayGamesError::Refused`] when Google refuses the code itself,
    /// [`PlayGamesError::Unavailable`] for anything else.
    pub async fn verify(&self, code: &str) -> Result<VerifiedIdentity, PlayGamesError> {
        let code = code.trim();
        if code.is_empty() {
            return Err(PlayGamesError::Refused("empty code".to_owned()));
        }
        let response = self
            .http
            .post(&self.token_url)
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
                // Play Games codes are minted for no redirect at all, and
                // Google wants that said as an empty value, not left out.
                ("redirect_uri", ""),
            ])
            .send()
            .await
            .map_err(|e| PlayGamesError::Unavailable(e.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            // 400 is the code (invalid_grant: used, expired or made up). A 401
            // is our client id or secret, which no fresh code will fix.
            return Err(if status == reqwest::StatusCode::BAD_REQUEST {
                PlayGamesError::Refused(body)
            } else {
                tracing::error!(%status, %body, "Google refused the Play Games client");
                PlayGamesError::Unavailable(format!("token endpoint answered {status}"))
            });
        }
        let token: TokenResponse = response
            .json()
            .await
            .map_err(|e| PlayGamesError::Unavailable(e.to_string()))?;

        let response = self
            .http
            .get(&self.player_url)
            .bearer_auth(&token.access_token)
            .send()
            .await
            .map_err(|e| PlayGamesError::Unavailable(e.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            tracing::error!(%status, %body, "Games would not say who signed in");
            return Err(PlayGamesError::Unavailable(format!(
                "players/me answered {status}"
            )));
        }
        let player: Player = response
            .json()
            .await
            .map_err(|e| PlayGamesError::Unavailable(e.to_string()))?;
        if player.player_id.trim().is_empty() {
            return Err(PlayGamesError::Unavailable(
                "players/me named no player".to_owned(),
            ));
        }
        Ok(VerifiedIdentity {
            provider: PROVIDER.to_owned(),
            subject: player.player_id,
            display_name: player.display_name.filter(|n| !n.trim().is_empty()),
        })
    }
}
