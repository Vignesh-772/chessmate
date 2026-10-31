//! Voice rooms.
//!
//! Audio never touches our infrastructure: LiveKit carries it, and all we do is
//! mint a short-lived token saying who may join which room and what they may do
//! there. That is also why swapping LiveKit for something else later is a
//! contained change — see ADR 0001's note on avoiding a proprietary SDK.

use chrono::{Duration, Utc};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};

use crate::auth::jwt::AgeBracket;
use crate::auth::jwt_crypto::encode;

/// What a participant may do in a room.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VideoGrant {
    pub room: String,
    #[serde(rename = "roomJoin")]
    pub room_join: bool,
    #[serde(rename = "canPublish")]
    pub can_publish: bool,
    #[serde(rename = "canSubscribe")]
    pub can_subscribe: bool,
    /// Data channels are off: chat goes through our own server so it can be
    /// filtered and retained for moderation, which a peer-to-peer data channel
    /// could not be.
    #[serde(rename = "canPublishData")]
    pub can_publish_data: bool,
    /// Microphone only. Nothing in a chess game needs a camera, and asking for
    /// the permission would be both alarming and useless.
    #[serde(rename = "canPublishSources")]
    pub can_publish_sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    /// LiveKit uses this as the display name.
    name: String,
    exp: i64,
    nbf: i64,
    video: VideoGrant,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum VoiceError {
    #[error("voice is switched off")]
    Disabled,
    #[error("this account may not use voice")]
    NotPermitted,
    #[error("could not mint a token")]
    Minting,
}

/// Tokens are short-lived: they are used once, at join time, and a long-lived
/// one is just a credential waiting to be shared.
const TOKEN_TTL: Duration = Duration::minutes(10);

pub struct LiveKit {
    api_key: String,
    api_secret: String,
}

impl LiveKit {
    #[must_use]
    pub fn new(api_key: impl Into<String>, api_secret: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            api_secret: api_secret.into(),
        }
    }

    /// Mints a join token for one player in one game.
    ///
    /// # Errors
    /// As [`LiveKit::room_token`].
    pub fn token(
        &self,
        game_id: &str,
        identity: &str,
        display_name: &str,
        age: AgeBracket,
        voice_enabled: bool,
    ) -> Result<String, VoiceError> {
        self.room_token(
            &room_name(game_id),
            identity,
            display_name,
            age,
            voice_enabled,
        )
    }

    /// Mints a join token for one player in the LiveKit room `room`. Each app
    /// names its own rooms, so two apps sharing one LiveKit project cannot meet.
    ///
    /// # Errors
    /// [`VoiceError::NotPermitted`] for an account that may not use voice at
    /// all, and [`VoiceError::Disabled`] when the kill switch is off. Both are
    /// checked here rather than in the client: an old build must not be able to
    /// decide for itself that a thirteen-year-old may talk to strangers.
    pub fn room_token(
        &self,
        room: &str,
        identity: &str,
        display_name: &str,
        age: AgeBracket,
        voice_enabled: bool,
    ) -> Result<String, VoiceError> {
        if !voice_enabled {
            return Err(VoiceError::Disabled);
        }
        if !age.may_use_voice() {
            return Err(VoiceError::NotPermitted);
        }

        let now = Utc::now();
        let claims = Claims {
            iss: self.api_key.clone(),
            sub: identity.to_owned(),
            name: display_name.to_owned(),
            nbf: now.timestamp(),
            exp: (now + TOKEN_TTL).timestamp(),
            video: VideoGrant {
                room: room.to_owned(),
                room_join: true,
                can_publish: true,
                can_subscribe: true,
                can_publish_data: false,
                can_publish_sources: vec!["microphone".to_owned()],
            },
        };

        encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(self.api_secret.as_bytes()),
        )
        .map_err(|_| VoiceError::Minting)
    }
}

/// One room per game, named so it cannot collide with anything else we host.
#[must_use]
pub fn room_name(game_id: &str) -> String {
    format!("chessmate-game-{game_id}")
}

/// Whether voice should start switched on for this account.
///
/// Under-18 accounts may use voice but it does not start on: an affirmative
/// action is a much better default than discovering afterwards that a stranger
/// could hear you.
#[must_use]
pub fn defaults_on(age: AgeBracket) -> bool {
    age.voice_defaults_on()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    fn livekit() -> LiveKit {
        LiveKit::new("test-api-key", "test-api-secret-which-is-long-enough")
    }

    fn payload(token: &str) -> serde_json::Value {
        let segment = token.split('.').nth(1).expect("a jwt has three parts");
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(segment).unwrap()).unwrap()
    }

    #[test]
    fn an_adult_gets_a_microphone_only_grant() {
        let token = livekit()
            .token("game-1", "user-1", "Ada", AgeBracket::Adult, true)
            .unwrap();
        let claims = payload(&token);

        assert_eq!(claims["iss"], "test-api-key");
        assert_eq!(claims["sub"], "user-1");
        assert_eq!(claims["video"]["room"], "chessmate-game-game-1");
        assert_eq!(claims["video"]["roomJoin"], true);
        assert_eq!(claims["video"]["canPublishSources"][0], "microphone");
        assert_eq!(
            claims["video"]["canPublishData"], false,
            "chat goes through our server so it can be filtered and retained"
        );
    }

    #[test]
    fn an_under_13_account_gets_no_token_at_all() {
        // COPPA. This is not a setting they can turn on, and it is checked here
        // rather than in the client for exactly that reason.
        assert_eq!(
            livekit().token("g", "u", "n", AgeBracket::Under13, true),
            Err(VoiceError::NotPermitted)
        );
    }

    #[test]
    fn the_kill_switch_stops_tokens_being_issued() {
        // A flag the client can ignore is not a kill switch. Turning voice off
        // has to mean nobody can join a room, not that the button is hidden.
        assert_eq!(
            livekit().token("g", "u", "n", AgeBracket::Adult, false),
            Err(VoiceError::Disabled)
        );
    }

    #[test]
    fn an_under_18_account_may_talk_but_does_not_start_switched_on() {
        assert!(
            livekit()
                .token("g", "u", "n", AgeBracket::Under18, true)
                .is_ok()
        );
        assert!(!defaults_on(AgeBracket::Under18));
        assert!(defaults_on(AgeBracket::Adult));
    }

    #[test]
    fn tokens_are_short_lived() {
        let token = livekit()
            .token("g", "u", "n", AgeBracket::Adult, true)
            .unwrap();
        let claims = payload(&token);
        let lifetime = claims["exp"].as_i64().unwrap() - claims["nbf"].as_i64().unwrap();
        assert_eq!(lifetime, TOKEN_TTL.num_seconds());
        assert!(
            lifetime <= 900,
            "a long-lived join token is a shared credential"
        );
    }

    #[test]
    fn each_game_gets_its_own_room() {
        assert_ne!(room_name("a"), room_name("b"));
        assert!(room_name("a").starts_with("chessmate-game-"));
    }

    #[test]
    fn the_token_is_signed_with_the_api_secret() {
        use crate::auth::jwt_crypto::decode;
        use jsonwebtoken::{DecodingKey, Validation};
        let token = livekit()
            .token("g", "u", "n", AgeBracket::Adult, true)
            .unwrap();

        let mut validation = Validation::new(Algorithm::HS256);
        validation.validate_aud = false;
        assert!(
            decode::<Claims>(
                &token,
                &DecodingKey::from_secret(b"test-api-secret-which-is-long-enough"),
                &validation
            )
            .is_ok()
        );
        assert!(
            decode::<Claims>(
                &token,
                &DecodingKey::from_secret(b"the-wrong-secret"),
                &validation
            )
            .is_err()
        );
    }
}
