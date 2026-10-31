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

pub mod account;
pub mod ad_rewards;
pub mod admin;
pub mod ads;
pub mod api;
pub mod apple;
pub mod catalog;
pub mod config;
pub mod db;
pub mod hub;
pub mod iap;
pub mod link_codes;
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
pub mod tournaments;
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
    /// Sign in with Apple. None until `main` finds `CARROM_APPLE_AUDIENCES`;
    /// then `apple` answers as an unconfigured provider. Never put in
    /// `verifiers`, which would take an Apple token without its nonce.
    pub apple: Option<Arc<apple::Apple>>,
    /// The link codes' hash key, keyed from this app's token secret, and the
    /// wrong-guess counts.
    pub link_codes: Arc<link_codes::LinkCodes>,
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
            apple: None,
            link_codes: Arc::new(link_codes::LinkCodes::new(jwt_secret)),
        }
    }

    /// The hourly sweep of deleted accounts: revokes the Apple tokens still
    /// kept for any account waiting to be deleted (a failure at deletion is
    /// retried here), forgets spent nonces whose tokens have expired, then
    /// erases the accounts past their grace period, everything on them
    /// included. Returns how many accounts were erased.
    ///
    /// The deletion promise wins: an account is erased on time even when one
    /// of its Apple tokens still could not be revoked, which is logged.
    ///
    /// # Errors
    /// If the accounts could not be erased.
    pub async fn sweep_deletions(&self) -> Result<u64, crate::store::StoreError> {
        let left = apple::revoke_for_deletions(&self.db, self.apple.as_deref()).await;
        if let Err(error) = apple::forget_spent_nonces(&self.db).await {
            tracing::warn!(%error, "could not forget spent Apple nonces");
        }
        let erased = crate::store::purge_expired_deletions(&self.db).await?;
        if left > 0 && erased > 0 {
            tracing::error!(
                left,
                "erased accounts past their grace period; some Apple tokens may have gone \
                 with them unrevoked"
            );
        }
        Ok(erased)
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
