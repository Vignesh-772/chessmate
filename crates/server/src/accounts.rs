//! Signing in, refreshing and linking, for whichever app is asking.
//!
//! One implementation shared by every app on the platform (ADR 0011). Each app
//! hands it that app's database, token signer and identity verifiers, and each
//! presents the resulting account in its own shape. The rules here (the age
//! gate, refresh-token rotation and reuse detection, and a sign-in cancelling
//! a pending deletion) are the ones that must not differ between apps. A
//! second copy is a second place to get them wrong. Where apps do differ, the
//! app says so when it builds its [`Accounts`] ([`EmailJoining`]), so the
//! difference is named here rather than branched on in a handler.

use axum::http::StatusCode;
use chrono::Utc;
use sqlx::PgPool;
use uuid::Uuid;

use crate::api::{ApiError, Verifiers};
use crate::auth::jwt::{AgeBracket, Jwt, RefreshToken};
use crate::auth::verifier::{VerifiedIdentity, VerifyError};
use crate::store::{self, RefreshOutcome};

/// How `/auth/exchange` answers a token its verifier refused.
#[must_use]
pub fn exchange_rejection(error: VerifyError) -> ApiError {
    match error {
        VerifyError::UnknownProvider(p) => ApiError::new(
            StatusCode::BAD_REQUEST,
            "unknown_provider",
            format!("no verifier for `{p}`"),
        ),
        other => ApiError::new(StatusCode::UNAUTHORIZED, "bad_identity", other.to_string()),
    }
}

/// How `/auth/link` answers a token its verifier refused.
#[must_use]
pub fn link_rejection(error: VerifyError) -> ApiError {
    match error {
        // The provider is real but this deployment has no credentials for
        // it. Say that, rather than implying the token was bad.
        VerifyError::UnknownProvider(name) => ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "provider_not_configured",
            format!("{name} sign-in is not set up on this server yet"),
        ),
        other => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "bad_identity_token",
            other.to_string(),
        ),
    }
}

fn age_required() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "age_bracket_required",
        "a new account must state its age bracket",
    )
}

/// Whether a new identity may join the account that already holds the address
/// its issuer verified. This is an app's rule, not the platform's: each app
/// names its own in [`Accounts::email_joining`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailJoining {
    /// ChessMate. A Google or Apple identity seen for the first time, whose
    /// issuer verified its address, joins the one account already holding
    /// that address through a Google or Apple identity, instead of making a
    /// second account (migration 0011). Nothing weaker counts: Apple relay
    /// addresses never match (the verifier drops them), the email provider's
    /// addresses never take part (nothing verifies them, so a password account
    /// made with somebody else's address could otherwise claim their Google
    /// sign-in), and two existing accounts sharing an address are left alone.
    /// The address is remembered on the identity at every sign-in and link.
    Verified,
    /// Carrom Guys. Accounts are linked, never merged (carrom-guys ADR 0008):
    /// only a link-code redeem moves an identity, so no sign-in joins another
    /// account and no address is recorded.
    Never,
}

/// The providers whose verified addresses take part in [`EmailJoining::Verified`].
/// `store::user_for_verified_email` looks only at these on the other side.
const JOINING_PROVIDERS: [&str; 2] = ["google", "apple"];

impl EmailJoining {
    /// The address `identity` joins and is remembered by under this rule.
    fn address(self, identity: &VerifiedIdentity) -> Option<&str> {
        match self {
            Self::Never => None,
            Self::Verified => identity
                .verified_email
                .as_deref()
                .filter(|_| JOINING_PROVIDERS.contains(&identity.provider.as_str())),
        }
    }
}

/// One app's view of the account machinery.
pub struct Accounts<'a> {
    pub db: &'a PgPool,
    pub jwt: &'a Jwt,
    pub verifiers: &'a Verifiers,
    /// This app's rule for joining a new identity to an existing account.
    pub email_joining: EmailJoining,
}

/// Who a verified identity signs in as.
enum Admission {
    /// The account the identity already belongs to.
    Known(store::User),
    /// An account the identity is not on yet but joins under the app's
    /// [`EmailJoining`].
    Joins(store::User),
    /// Nobody yet: the sign-in makes an account, and the age gate was answered.
    New,
}

impl Admission {
    fn user(self) -> Option<store::User> {
        match self {
            Self::Known(user) | Self::Joins(user) => Some(user),
            Self::New => None,
        }
    }
}

/// A session that has just been issued.
pub struct SignedIn {
    pub user: store::User,
    pub access_token: String,
    pub refresh_token: String,
    /// True when this sign-in created the account. An app that keeps per-player
    /// state (carrom's wallet) sets it up here.
    pub created: bool,
}

/// What a sign-in asks for, whichever app's JSON it arrived in.
pub struct Credentials<'a> {
    pub provider: &'a str,
    pub token: &'a str,
    /// Required the first time an identity is seen, ignored afterwards.
    pub age_bracket: Option<&'a str>,
    pub display_name: Option<&'a str>,
}

impl Accounts<'_> {
    /// Exchanges a provider's identity token for a session, creating the
    /// account on first sight.
    ///
    /// # Errors
    /// `unknown_provider`, `bad_identity`, `age_bracket_required`, or a store
    /// failure.
    pub async fn exchange(&self, request: Credentials<'_>) -> Result<SignedIn, ApiError> {
        let identity = self
            .verifiers
            .verify(request.provider, request.token)
            .map_err(exchange_rejection)?;
        self.exchange_verified(identity, request.age_bracket, request.display_name)
            .await
    }

    /// As [`Accounts::exchange`], for an identity the caller has already
    /// verified. For providers whose check is a network round trip (carrom's
    /// Play Games), which the synchronous [`Verifiers`] cannot make. Every
    /// rule after verification is this one function's, whichever way the
    /// identity arrived.
    ///
    /// # Errors
    /// `age_bracket_required`, or a store failure.
    pub async fn exchange_verified(
        &self,
        identity: VerifiedIdentity,
        age_bracket: Option<&str>,
        display_name: Option<&str>,
    ) -> Result<SignedIn, ApiError> {
        self.exchange_restoring(identity, age_bracket, display_name, true)
            .await
    }

    /// As [`Accounts::exchange_verified`], where an account waiting to be
    /// deleted comes back only when `restore` says so. Without it the answer
    /// is `410 account_deleted` and nothing is issued: an app that signs in by
    /// itself on launch must not undo a deletion the player made on another
    /// phone (carrom-guys ADR 0008). Chess restores on every sign-in.
    ///
    /// # Errors
    /// `age_bracket_required`, `account_deleted`, or a store failure.
    pub async fn exchange_restoring(
        &self,
        identity: VerifiedIdentity,
        age_bracket: Option<&str>,
        display_name: Option<&str>,
        restore: bool,
    ) -> Result<SignedIn, ApiError> {
        let admission = self.admission(&identity, age_bracket, restore).await?;

        let (user, created) = match admission {
            Admission::Known(user) => (user, false),
            Admission::Joins(user) => {
                store::link_identity(self.db, user.id, &identity.provider, &identity.subject)
                    .await?;
                tracing::info!(
                    user = %user.id,
                    provider = %identity.provider,
                    app = %self.jwt.app(),
                    "identity joined an account on a verified address"
                );
                (user, false)
            }
            Admission::New => {
                let bracket = age_bracket
                    .and_then(AgeBracket::parse)
                    .ok_or_else(age_required)?;

                // A generated name rather than "Player". A leaderboard and a game
                // history full of identical names is unreadable, and it makes the
                // account read as a placeholder rather than as yours.
                let name = display_name
                    .map(str::to_owned)
                    .filter(|n| !n.trim().is_empty())
                    .or_else(|| identity.display_name.clone())
                    .unwrap_or_else(|| store::generated_display_name(&mut rand::rng()));

                let user = store::create_user_with_identity(
                    self.db,
                    &name,
                    bracket,
                    &identity.provider,
                    &identity.subject,
                )
                .await?;
                (user, true)
            }
        };

        self.remember_address(&identity).await?;
        self.issue(user, created).await
    }

    /// Who `identity` signs in as, or why it may not yet: every refusal a
    /// sign-in can meet after its token is verified, with nothing changed.
    /// A provider whose proof is spent by success (Apple's nonce) asks this
    /// first, so a refusal leaves the proof good for the retry.
    ///
    /// An identity seen for the first time that joins an account under the
    /// app's [`EmailJoining`] signs in as that account. Nothing is linked yet:
    /// [`Accounts::exchange_restoring`] does that.
    ///
    /// # Errors
    /// `age_bracket_required` for an identity seen for the first time with no
    /// age bracket and no account to join, `account_deleted` (410) for an
    /// account waiting to be deleted when `restore` is false, or a store
    /// failure.
    pub async fn admit(
        &self,
        identity: &VerifiedIdentity,
        age_bracket: Option<&str>,
        restore: bool,
    ) -> Result<Option<store::User>, ApiError> {
        Ok(self.admission(identity, age_bracket, restore).await?.user())
    }

    /// [`Accounts::admit`], saying whether the account is the identity's own
    /// or one it joins under [`EmailJoining`].
    async fn admission(
        &self,
        identity: &VerifiedIdentity,
        age_bracket: Option<&str>,
        restore: bool,
    ) -> Result<Admission, ApiError> {
        let admission =
            match store::user_for_identity(self.db, &identity.provider, &identity.subject).await? {
                Some(user) => Admission::Known(user),
                None => match self.email_joining.address(identity) {
                    Some(email) => store::user_for_verified_email(self.db, email)
                        .await?
                        .map_or(Admission::New, Admission::Joins),
                    None => Admission::New,
                },
            };
        match &admission {
            // First sight of this person: the age gate must be answered now.
            // Defaulting it would be choosing on a child's behalf. An identity
            // that joins an account was asked when that account was made.
            Admission::New if age_bracket.and_then(AgeBracket::parse).is_none() => {
                return Err(age_required());
            }
            Admission::Known(user) | Admission::Joins(user) if !restore => {
                if let Some(requested) = store::deletion_requested_at(self.db, user.id).await? {
                    return Err(ApiError::new(
                        StatusCode::GONE,
                        "account_deleted",
                        "this account is waiting to be deleted",
                    )
                    .with("erase_at", (requested + store::DELETION_GRACE).to_rfc3339())
                    .with("public_id", user.public_id.clone())
                    .with("name", user.display_name.clone()));
                }
            }
            _ => {}
        }
        Ok(admission)
    }

    /// Records the address the issuer vouched for on the identity, when this
    /// app's [`EmailJoining`] keeps one. Only ever set, never cleared: Apple
    /// sends the address only when it was asked for at the first
    /// authorisation, so its absence later is not news.
    async fn remember_address(&self, identity: &VerifiedIdentity) -> Result<(), ApiError> {
        if let Some(email) = self.email_joining.address(identity) {
            store::remember_verified_email(self.db, &identity.provider, &identity.subject, email)
                .await?;
        }
        Ok(())
    }

    /// Mints a session for an account that has just proved itself.
    ///
    /// # Errors
    /// If the token cannot be signed or stored.
    pub async fn issue(&self, user: store::User, created: bool) -> Result<SignedIn, ApiError> {
        // Signing in is how a deleted account comes back. Here rather than in each
        // sign-in handler because this is the one place all of them meet, and a
        // way back that only works down some of the routes is worse than none.
        //
        // Safe against a stale token: refresh tokens were destroyed by the
        // deletion, so reaching this line means the account was proved again.
        // A sign-in that may not restore (carrom's, without `restore`) is
        // stopped before here, by `admit`.
        if store::cancel_deletion(self.db, user.id).await? {
            tracing::info!(user = %user.id, app = %self.jwt.app(), "account restored inside the grace period");
        }

        let now = Utc::now();
        let access = self
            .jwt
            .issue_access(user.id, user.age_bracket, user.is_guest, now)
            .map_err(|e| {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string())
            })?;
        let refresh = RefreshToken::generate(now);
        store::store_refresh(self.db, user.id, &refresh).await?;

        Ok(SignedIn {
            user,
            access_token: access,
            refresh_token: refresh.secret,
            created,
        })
    }

    /// Rotates a refresh token.
    ///
    /// # Errors
    /// `invalid_refresh_token`, `refresh_token_reused` (which has already
    /// revoked the whole chain), `no_such_user`, or a store failure.
    pub async fn refresh(&self, presented: &str) -> Result<SignedIn, ApiError> {
        let now = Utc::now();
        match store::rotate_refresh(self.db, presented, now).await? {
            RefreshOutcome::Rejected => Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "invalid_refresh_token",
                "sign in again",
            )),
            RefreshOutcome::Reused { user_id } => {
                tracing::warn!(%user_id, app = %self.jwt.app(), "refresh token reuse: revoked the whole chain");
                Err(ApiError::new(
                    StatusCode::UNAUTHORIZED,
                    "refresh_token_reused",
                    "this session was ended for safety; sign in again",
                ))
            }
            RefreshOutcome::Rotated { user_id, token } => {
                let user = store::user(self.db, user_id).await?.ok_or_else(|| {
                    ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "sign in again")
                })?;
                let access = self
                    .jwt
                    .issue_access(user.id, user.age_bracket, user.is_guest, now)
                    .map_err(|e| {
                        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string())
                    })?;
                Ok(SignedIn {
                    user,
                    access_token: access,
                    refresh_token: token,
                    created: false,
                })
            }
        }
    }

    /// Attaches a platform identity to an account that already exists.
    ///
    /// Nothing here creates or replaces an account, and a token that already
    /// belongs to somebody else is refused rather than moved: taking a history
    /// away from whoever had it is not a thing to do quietly.
    ///
    /// # Errors
    /// `provider_not_configured`, `bad_identity_token`, `identity_taken`,
    /// `no_such_user`, or a store failure.
    pub async fn link(
        &self,
        user_id: Uuid,
        provider: &str,
        token: &str,
    ) -> Result<store::User, ApiError> {
        let identity = self
            .verifiers
            .verify(provider, token)
            .map_err(link_rejection)?;
        self.link_verified(user_id, &identity).await
    }

    /// As [`Accounts::link`], for an identity the caller has already verified
    /// (see [`Accounts::exchange_verified`]).
    ///
    /// # Errors
    /// `identity_taken`, `no_such_user`, or a store failure.
    pub async fn link_verified(
        &self,
        user_id: Uuid,
        identity: &VerifiedIdentity,
    ) -> Result<store::User, ApiError> {
        store::link_identity(self.db, user_id, &identity.provider, &identity.subject).await?;
        self.remember_address(identity).await?;

        store::user(self.db, user_id).await?.ok_or_else(|| {
            ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "unknown account")
        })
    }
}
