//! How an account is reached, and what a phone is shown before it switches
//! to one (carrom-guys ADR 0008, docs/api.md "Accounts").
//!
//! Two accounts are never merged. An identity may change accounts only in a
//! link-code redeem, and only off an account with no progress, where nothing
//! is taken from anyone. Every link and move is written to `account_events`
//! as well as the log.

use carrom_core::progression;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::auth::verifier::VerifiedIdentity;
use crate::store::{StoreError, User};

/// An account as a phone about to switch is shown it (api.md, "The shape of
/// an account").
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccountView {
    pub public_id: String,
    pub name: String,
    pub avatar: Option<String>,
    pub level: u32,
    pub coins: i64,
    pub has_progress: bool,
    pub identities: Vec<String>,
}

/// The providers an account can be reached by, distinct and ascending.
///
/// # Errors
/// If the database cannot be reached.
pub async fn identities(conn: &mut PgConnection, user: Uuid) -> Result<Vec<String>, StoreError> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "select distinct provider from identities where user_id = $1 order by provider",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(|(p,)| p).collect())
}

/// Whether an account has anything a player would mind losing (api.md,
/// `has_progress`): XP; a Journey star, career win, badge, online match
/// result or reported game; a ledger entry other than the welcome and free
/// refills; an item it did not start with; or a friend. A name and an
/// avatar are not progress.
///
/// It decides whether an identity may be moved off the account and whether
/// a phone must name it before leaving it, so it errs towards "yes".
///
/// # Errors
/// If the database cannot be reached.
pub async fn has_progress(conn: &mut PgConnection, user: Uuid) -> Result<bool, StoreError> {
    let (any,): (bool,) = sqlx::query_as(
        "select coalesce((select xp_total > 0 from progress where user_id = $1), false) \
             or exists (select 1 from journey_stars where user_id = $1) \
             or exists (select 1 from career_wins where user_id = $1) \
             or exists (select 1 from player_badges where user_id = $1) \
             or exists (select 1 from match_results where user_id = $1) \
             or exists (select 1 from progress_reports where user_id = $1) \
             or exists (select 1 from ledger where user_id = $1 \
                        and reason not in ('welcome', 'refill')) \
             or exists (select 1 from inventory where user_id = $1 \
                        and source not in ('starter', 'welcome')) \
             or exists (select 1 from friendships where user_id = $1)",
    )
    .bind(user)
    .fetch_one(&mut *conn)
    .await?;
    Ok(any)
}

/// The account as [`AccountView`].
///
/// # Errors
/// If the database cannot be reached.
pub async fn view(conn: &mut PgConnection, user: &User) -> Result<AccountView, StoreError> {
    let (avatar, xp, coins): (Option<String>, Option<i64>, Option<i64>) = sqlx::query_as(
        "select (select avatar from profiles where user_id = $1), \
                (select xp_total from progress where user_id = $1), \
                (select coins from wallets where user_id = $1)",
    )
    .bind(user.id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(AccountView {
        public_id: user.public_id.clone(),
        name: user.display_name.clone(),
        avatar,
        level: progression::table()
            .level_for_total_xp(xp.unwrap_or(0))
            .level,
        coins: coins.unwrap_or(0),
        has_progress: has_progress(conn, user.id).await?,
        identities: identities(conn, user.id).await?,
    })
}

/// One line of `account_events`.
#[derive(Debug, Clone, Copy)]
pub struct Event<'a> {
    pub kind: &'a str,
    pub provider: Option<&'a str>,
    pub other_public_id: Option<&'a str>,
    pub platform: Option<&'a str>,
}

impl<'a> Event<'a> {
    #[must_use]
    pub const fn new(kind: &'a str) -> Self {
        Self {
            kind,
            provider: None,
            other_public_id: None,
            platform: None,
        }
    }

    #[must_use]
    pub const fn provider(mut self, provider: &'a str) -> Self {
        self.provider = Some(provider);
        self
    }

    #[must_use]
    pub const fn other(mut self, public_id: &'a str) -> Self {
        self.other_public_id = Some(public_id);
        self
    }

    #[must_use]
    pub const fn platform(mut self, platform: Option<&'a str>) -> Self {
        self.platform = platform;
        self
    }
}

/// Writes an event to the account's record.
///
/// # Errors
/// If the database cannot be reached.
pub async fn record<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    user: Uuid,
    event: Event<'_>,
) -> Result<(), StoreError> {
    sqlx::query(
        "insert into account_events (user_id, kind, provider, other_public_id, platform) \
         values ($1, $2, $3, $4, $5)",
    )
    .bind(user)
    .bind(event.kind)
    .bind(event.provider)
    .bind(event.other_public_id)
    .bind(event.platform)
    .execute(executor)
    .await?;
    Ok(())
}

/// The account's events, newest first, as the admin page shows them.
///
/// # Errors
/// If the database cannot be reached.
pub async fn events(pool: &PgPool, user: Uuid, limit: i64) -> Result<Vec<Value>, StoreError> {
    type Row = (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        chrono::DateTime<chrono::Utc>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "select kind, provider, other_public_id, platform, at from account_events \
         where user_id = $1 order by at desc, id desc limit $2",
    )
    .bind(user)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(kind, provider, other, platform, at)| {
            let mut event = json!({"kind": kind, "at": at});
            for (key, value) in [
                ("provider", provider),
                ("other_public_id", other),
                ("platform", platform),
            ] {
                if let Some(value) = value {
                    event[key] = json!(value);
                }
            }
            event
        })
        .collect())
}

/// What became of an identity offered to an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attached {
    /// Nobody held it; it is this account's now.
    New,
    /// This account held it already.
    AlreadyOurs,
    /// It was moved here from an account with no progress.
    MovedFrom(User),
    /// Another account holds it and keeps it.
    Taken(Uuid),
}

impl Attached {
    /// Whether the account holds the identity now.
    #[must_use]
    pub const fn is_ours(&self) -> bool {
        !matches!(self, Self::Taken(_))
    }
}

/// Attaches an identity to `user` inside the caller's transaction. With
/// `may_move`, an identity held by an account with no progress is moved here;
/// only a link-code redeem passes it (ADR 0008). Nothing else ever moves one.
///
/// # Errors
/// If the database cannot be reached.
pub async fn attach(
    conn: &mut PgConnection,
    user: Uuid,
    identity: &VerifiedIdentity,
    may_move: bool,
) -> Result<Attached, StoreError> {
    let inserted = sqlx::query(
        "insert into identities (id, user_id, provider, subject) values ($1, $2, $3, $4) \
         on conflict (provider, subject) do nothing",
    )
    .bind(Uuid::new_v4())
    .bind(user)
    .bind(&identity.provider)
    .bind(&identity.subject)
    .execute(&mut *conn)
    .await?;
    if inserted.rows_affected() == 1 {
        return Ok(Attached::New);
    }
    // Locked, so two redeems cannot both move it, and its holder cannot gain
    // progress through it while we decide.
    let (owner,): (Uuid,) = sqlx::query_as(
        "select user_id from identities where provider = $1 and subject = $2 for update",
    )
    .bind(&identity.provider)
    .bind(&identity.subject)
    .fetch_one(&mut *conn)
    .await?;
    if owner == user {
        return Ok(Attached::AlreadyOurs);
    }
    if !may_move || has_progress(conn, owner).await? {
        return Ok(Attached::Taken(owner));
    }
    let from: (Uuid, String, String, String, bool) = sqlx::query_as(
        "select id, public_id, display_name, age_bracket, is_guest from users where id = $1",
    )
    .bind(owner)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query("update identities set user_id = $1 where provider = $2 and subject = $3")
        .bind(user)
        .bind(&identity.provider)
        .bind(&identity.subject)
        .execute(&mut *conn)
        .await?;
    let (id, public_id, display_name, bracket, is_guest) = from;
    Ok(Attached::MovedFrom(User {
        id,
        public_id,
        display_name,
        age_bracket: crate::auth::jwt::AgeBracket::parse(&bracket)
            .ok_or_else(|| StoreError::Corrupt(format!("users.age_bracket = {bracket}")))?,
        is_guest,
    }))
}

/// Records the Google identity a Play Games sign-in carried, on the account
/// that request signed in to or linked (api.md, "The Google identity"). Never
/// moved: when another account holds it, it stays there and the clash is
/// logged. Never fails the request; a database error is logged too.
/// Returns whether the account holds it now.
pub async fn record_google(pool: &PgPool, user: Uuid, google: Option<&VerifiedIdentity>) -> bool {
    let Some(google) = google else {
        return false;
    };
    let outcome = async {
        let mut tx = pool.begin().await?;
        let attached = attach(&mut tx, user, google, false).await?;
        if attached == Attached::New {
            record(
                &mut *tx,
                user,
                Event::new("identity_linked").provider(&google.provider),
            )
            .await?;
        }
        tx.commit().await?;
        Ok::<_, StoreError>(attached)
    }
    .await;
    match outcome {
        Ok(Attached::New) => {
            tracing::info!(%user, provider = %google.provider, "identity linked");
            true
        }
        Ok(Attached::Taken(holder)) => {
            tracing::warn!(%user, %holder, provider = %google.provider,
                "a Google identity from Play Games belongs to another account; left there");
            false
        }
        Ok(_) => true,
        Err(error) => {
            tracing::error!(%error, %user, "could not record the Google identity from Play Games");
            false
        }
    }
}
