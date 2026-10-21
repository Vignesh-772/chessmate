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

/// Why a sign-in code did not become an identity. The messages are what a
/// client may be shown, so they never carry Google's own answer: that goes
/// to the log, with the classification, where an operator can act on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PlayGamesError {
    /// Google would not take the code (`invalid_grant`): expired, already
    /// used, or not a code. The player can try again with a fresh one.
    #[error("play games did not accept that sign-in code; ask play games for a fresh one")]
    Refused,
    /// Google refused us rather than the code: our client id or secret
    /// (`invalid_client`, `unauthorized_client`), a request it calls
    /// malformed, or the Games API switched off. No fresh code fixes this;
    /// the server's configuration must change.
    #[error("play games sign-in is not available on this server right now")]
    Misconfigured,
    /// Google could not be asked or failed itself (a timeout, a 5xx, an
    /// answer we cannot read). A retry later may work.
    #[error("play games could not be reached; try again in a minute")]
    Unavailable,
}

impl PlayGamesError {
    /// The log's name for the class.
    #[must_use]
    pub const fn class(self) -> &'static str {
        match self {
            Self::Refused => "code_refused",
            Self::Misconfigured => "client_rejected",
            Self::Unavailable => "google_unavailable",
        }
    }
}

/// An OAuth error answer (RFC 6749 §5.2), as Google's token endpoint sends it.
#[derive(Debug, Default, Deserialize)]
struct OAuthError {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

/// Reads a failed answer from the token endpoint by Google's `error` field,
/// not its status: Google answers 400 for a code that is the player's
/// problem (`invalid_grant`) and for requests that are ours
/// (`invalid_request`, `unauthorized_client`), and calling every 400 the
/// player's would hide a broken server behind "try again".
fn classify_token_failure(status: u16, error: &str) -> PlayGamesError {
    match error {
        "invalid_grant" => PlayGamesError::Refused,
        "invalid_client"
        | "unauthorized_client"
        | "invalid_request"
        | "redirect_uri_mismatch"
        | "invalid_scope"
        | "unsupported_grant_type" => PlayGamesError::Misconfigured,
        _ if status == 429 || status >= 500 => PlayGamesError::Unavailable,
        // A 401 or 403 is about our client whatever the body says.
        _ if status == 401 || status == 403 => PlayGamesError::Misconfigured,
        // Any other refusal we cannot read: not provably the player's code.
        _ => PlayGamesError::Unavailable,
    }
}

/// Google's own words, cut short for a log line.
fn clipped(text: &str) -> &str {
    let end = text
        .char_indices()
        .nth(200)
        .map_or(text.len(), |(at, _)| at);
    &text[..end]
}

/// The `reason` a Google API error names (`accessNotConfigured`,
/// `SERVICE_DISABLED`), or its status, for the log.
fn api_error_reason(body: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let error = &value["error"];
    error["errors"][0]["reason"]
        .as_str()
        .or_else(|| error["status"].as_str())
        .unwrap_or_default()
        .to_owned()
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

    /// Who a server auth code belongs to. Every failure is logged with its
    /// class and what Google said; the code itself never is.
    ///
    /// # Errors
    /// [`PlayGamesError::Refused`] when Google refuses the code itself,
    /// [`PlayGamesError::Misconfigured`] when it refuses this server, and
    /// [`PlayGamesError::Unavailable`] when it cannot be asked.
    pub async fn verify(&self, code: &str) -> Result<VerifiedIdentity, PlayGamesError> {
        let code = code.trim();
        if code.is_empty() {
            return Err(PlayGamesError::Refused);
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
            .map_err(|error| {
                tracing::warn!(
                    step = "token",
                    class = PlayGamesError::Unavailable.class(),
                    %error,
                    "could not reach Google's token endpoint"
                );
                PlayGamesError::Unavailable
            })?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let said: OAuthError = serde_json::from_str(&body).unwrap_or_default();
            let failure = classify_token_failure(status.as_u16(), &said.error);
            let (class, google_error) = (failure.class(), said.error.as_str());
            let description = clipped(&said.error_description);
            match failure {
                PlayGamesError::Refused => tracing::warn!(
                    step = "token", class, %status, google_error, description,
                    "Google refused a Play Games sign-in code"
                ),
                PlayGamesError::Misconfigured => tracing::error!(
                    step = "token", class, %status, google_error, description,
                    "Google refused this server's Play Games client: check \
                     CARROM_PLAY_GAMES_CLIENT_ID and _SECRET against the web client"
                ),
                PlayGamesError::Unavailable => tracing::warn!(
                    step = "token", class, %status, google_error, description,
                    "Google's token endpoint failed"
                ),
            }
            return Err(failure);
        }
        let token: TokenResponse = response.json().await.map_err(|error| {
            tracing::warn!(
                step = "token",
                class = PlayGamesError::Unavailable.class(),
                %error,
                "Google's token answer could not be read"
            );
            PlayGamesError::Unavailable
        })?;

        let response = self
            .http
            .get(&self.player_url)
            .bearer_auth(&token.access_token)
            .send()
            .await
            .map_err(|error| {
                tracing::warn!(
                    step = "player",
                    class = PlayGamesError::Unavailable.class(),
                    %error,
                    "could not reach Games' players/me"
                );
                PlayGamesError::Unavailable
            })?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let reason = api_error_reason(&body);
            // A token Google just issued being refused is this server's
            // project (the Games API switched off, `accessNotConfigured`),
            // unless Games itself is failing.
            let failure = if status.as_u16() == 429 || status.is_server_error() {
                PlayGamesError::Unavailable
            } else {
                PlayGamesError::Misconfigured
            };
            tracing::error!(
                step = "player",
                class = failure.class(),
                %status,
                google_reason = %reason,
                "Games would not say who signed in: is the Google Play Games \
                 Services API enabled for the web client's project?"
            );
            return Err(failure);
        }
        let player: Player = response.json().await.map_err(|error| {
            tracing::warn!(
                step = "player",
                class = PlayGamesError::Unavailable.class(),
                %error,
                "Games' players/me answer could not be read"
            );
            PlayGamesError::Unavailable
        })?;
        if player.player_id.trim().is_empty() {
            tracing::error!(
                step = "player",
                class = PlayGamesError::Unavailable.class(),
                "Games' players/me named no player"
            );
            return Err(PlayGamesError::Unavailable);
        }
        Ok(VerifiedIdentity {
            provider: PROVIDER.to_owned(),
            subject: player.player_id,
            display_name: player.display_name.filter(|n| !n.trim().is_empty()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_invalid_grant_is_the_players_code() {
        assert_eq!(
            classify_token_failure(400, "invalid_grant"),
            PlayGamesError::Refused,
            "a used, expired or made-up code: a fresh one fixes it"
        );
        for ours in [
            "invalid_request",
            "unauthorized_client",
            "redirect_uri_mismatch",
            "invalid_scope",
            "unsupported_grant_type",
        ] {
            assert_eq!(
                classify_token_failure(400, ours),
                PlayGamesError::Misconfigured,
                "Google answers 400 {ours} for a problem of ours; blaming the player's code \
                 would hide a broken server behind \"try again\""
            );
        }
        assert_eq!(
            classify_token_failure(401, "invalid_client"),
            PlayGamesError::Misconfigured,
            "a wrong client id or secret"
        );
    }

    #[test]
    fn google_failing_is_unavailable_and_an_unreadable_refusal_is_not_the_players_fault() {
        for status in [500, 503, 429] {
            assert_eq!(
                classify_token_failure(status, ""),
                PlayGamesError::Unavailable,
                "{status}: worth a retry later"
            );
        }
        assert_eq!(
            classify_token_failure(503, "temporarily_unavailable"),
            PlayGamesError::Unavailable
        );
        assert_eq!(
            classify_token_failure(400, ""),
            PlayGamesError::Unavailable,
            "a 400 with no error field cannot be shown to be the code's"
        );
        assert_eq!(
            classify_token_failure(403, ""),
            PlayGamesError::Misconfigured
        );
    }

    #[test]
    fn what_a_client_is_told_never_carries_googles_answer() {
        for error in [
            PlayGamesError::Refused,
            PlayGamesError::Misconfigured,
            PlayGamesError::Unavailable,
        ] {
            let shown = error.to_string();
            assert!(
                !shown.contains("invalid_") && !shown.contains('{'),
                "a fixed sentence, never Google's body: {shown}"
            );
        }
    }

    #[test]
    fn a_google_api_error_names_its_reason_for_the_log() {
        let body = r#"{"error":{"code":403,"message":"Games API has not been used","status":"PERMISSION_DENIED","errors":[{"reason":"accessNotConfigured"}]}}"#;
        assert_eq!(api_error_reason(body), "accessNotConfigured");
        assert_eq!(
            api_error_reason(r#"{"error":{"status":"PERMISSION_DENIED"}}"#),
            "PERMISSION_DENIED"
        );
        assert_eq!(api_error_reason("not json"), "");
        assert_eq!(
            clipped(&"x".repeat(500)).len(),
            200,
            "a log line, not a dump"
        );
    }
}
