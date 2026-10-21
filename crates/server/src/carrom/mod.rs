//! Carrom Guys, served from the shared platform (ADR 0011).
//!
//! Its own database, token secret, Google client ids and config document; the
//! account, session and deletion code is chess's, pointed at carrom's pool.

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;

use crate::api::Verifiers;
use crate::auth::jwt::Jwt;
use crate::auth::verifier::DeviceVerifier;
use crate::platform::AppId;

pub mod ad_rewards;
pub mod admin;
pub mod ads;
pub mod api;
pub mod catalog;
pub mod config;
pub mod db;
pub mod hub;
pub mod iap;
pub mod live;
pub mod play_games;
pub mod profile;
pub mod progress;
pub mod progress_api;
pub mod purchases;
pub mod push;
pub mod rooms;
pub mod shop;
pub mod social;
pub mod store;
pub mod support;
pub mod versions;
pub mod voice;
pub mod ws;

#[derive(Clone)]
pub struct CarromState {
    pub db: PgPool,
    pub jwt: Jwt,
    pub verifiers: Arc<Verifiers>,
    pub config: Arc<config::CarromConfigService>,
    pub live: ws::Live,
    /// Shared secret for `PUT /carrom/v1/app-config`; None disables it.
    pub admin_token: Option<String>,
    /// Who confirms a store purchase: `FakeStore` unless `STORE_MODE=play`.
    pub store_verifier: Arc<dyn iap::StoreVerifier>,
    /// AdMob callback verification. Verifies by default; `main` reads
    /// `ADS_SSV_MODE` and starts the hourly key refresh.
    pub ads: Arc<ads::SsvVerifier>,
    /// Play Games sign-in. None until `main` finds its client id and secret,
    /// and then `play_games` answers as an unconfigured provider.
    pub play_games: Option<Arc<play_games::PlayGames>>,
    /// The hosted admin dashboard's origins, for `/admin/*` CORS and the
    /// `/admin` redirect. `main` reads `CARROM_ADMIN_ORIGINS`.
    pub admin_origins: Vec<String>,
    /// LiveKit for friendly-room voice. None until `main` finds
    /// `CARROM_LIVEKIT_*`; then `/rooms/{id}/voice` answers
    /// `voice_not_configured`.
    pub voice: Option<Arc<voice::Voice>>,
}

impl CarromState {
    /// A state with guest sign-in only: what tests and a credential-less local
    /// run need. `main` replaces what it has real credentials for.
    #[must_use]
    pub fn new(db: PgPool, jwt_secret: &[u8], config_ttl: Duration) -> Self {
        Self {
            config: Arc::new(config::CarromConfigService::new(db.clone(), config_ttl)),
            db,
            jwt: Jwt::for_app(AppId::Carrom, jwt_secret),
            verifiers: Arc::new(Verifiers {
                google: None,
                apple: None,
                device: DeviceVerifier,
            }),
            live: ws::Live::default(),
            admin_token: None,
            store_verifier: Arc::new(iap::FakeStore),
            ads: Arc::new(ads::SsvVerifier::new(ads::SsvMode::Verify)),
            play_games: None,
            admin_origins: admin::origins(None),
            voice: None,
        }
    }

    /// A player's balance, after any refill due under the room-card rules
    /// being served right now. Every wallet reader goes through here, so a
    /// console change to the refill reaches `/me`, `/wallet` and the socket
    /// alike.
    ///
    /// # Errors
    /// If the database cannot be reached.
    pub async fn wallet(
        &self,
        user: uuid::Uuid,
    ) -> Result<store::Wallet, crate::store::StoreError> {
        let rules = self.config.current().await.room_cards;
        store::wallet(&self.db, user, &rules).await
    }
}
