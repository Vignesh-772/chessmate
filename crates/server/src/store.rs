//! Every database query lives here.
//!
//! Keeping SQL in one module means the schema's invariants are visible in one
//! place, and `sqlx` checks each query against the real schema at compile time.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::jwt::{AgeBracket, RefreshToken, hash_refresh};
use crate::config::AppConfig;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("this {provider} account is already linked to another player")]
    IdentityTaken { provider: String },
    #[error("stored data is not valid: {0}")]
    Corrupt(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    pub display_name: String,
    pub age_bracket: AgeBracket,
    pub is_guest: bool,
}

/// Applies pending migrations.
///
/// # Errors
/// If the database is unreachable or a migration fails.
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::migrate!("./migrations")
        .run(pool)
        .await
        .map_err(|e| sqlx::Error::Migrate(Box::new(e)))
}

// ---- configuration ------------------------------------------------------

/// Reads the config document, falling back to the defaults if the row is absent.
///
/// A fresh database must serve a working config rather than an error: the
/// client fails open, and so should we.
pub async fn load_config(pool: &PgPool) -> Result<AppConfig, StoreError> {
    let row: Option<(serde_json::Value,)> =
        sqlx::query_as("select document from app_config where id = 1")
            .fetch_optional(pool)
            .await?;

    match row {
        None => Ok(AppConfig::default()),
        Some((document,)) => serde_json::from_value(document)
            .map_err(|e| StoreError::Corrupt(format!("app_config.document: {e}"))),
    }
}

/// Writes the config document and bumps its version.
pub async fn save_config(pool: &PgPool, config: &AppConfig) -> Result<AppConfig, StoreError> {
    let mut next = config.clone();
    next.config_version = config.config_version + 1;
    let document = serde_json::to_value(&next)
        .map_err(|e| StoreError::Corrupt(format!("serialising config: {e}")))?;

    sqlx::query(
        "insert into app_config (id, version, document, updated_at)
         values (1, $1, $2, now())
         on conflict (id) do update
            set version = excluded.version,
                document = excluded.document,
                updated_at = now()",
    )
    .bind(next.config_version)
    .bind(&document)
    .execute(pool)
    .await?;

    Ok(next)
}

// ---- accounts -----------------------------------------------------------

/// Finds the account a platform identity belongs to.
pub async fn user_for_identity(
    pool: &PgPool,
    provider: &str,
    subject: &str,
) -> Result<Option<User>, StoreError> {
    let row: Option<(Uuid, String, String, bool)> = sqlx::query_as(
        "select u.id, u.display_name, u.age_bracket, u.is_guest
           from users u
           join identities i on i.user_id = u.id
          where i.provider = $1 and i.subject = $2",
    )
    .bind(provider)
    .bind(subject)
    .fetch_optional(pool)
    .await?;

    row.map(to_user).transpose()
}

/// Creates an account and links one platform identity to it, in one transaction.
///
/// The two must not be separable: an account with no identity is unreachable,
/// and an identity with no account is a foreign key violation waiting to happen.
pub async fn create_user_with_identity(
    pool: &PgPool,
    display_name: &str,
    age_bracket: AgeBracket,
    provider: &str,
    subject: &str,
) -> Result<User, StoreError> {
    let mut tx = pool.begin().await?;
    let id = Uuid::new_v4();
    let is_guest = provider == "device";

    sqlx::query(
        "insert into users (id, display_name, age_bracket, is_guest)
         values ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(display_name)
    .bind(age_bracket.as_str())
    .bind(is_guest)
    .execute(&mut *tx)
    .await?;

    let linked = sqlx::query(
        "insert into identities (id, user_id, provider, subject)
         values ($1, $2, $3, $4)
         on conflict (provider, subject) do nothing",
    )
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(provider)
    .bind(subject)
    .execute(&mut *tx)
    .await?;

    if linked.rows_affected() == 0 {
        // Somebody else owns this identity. Roll back rather than leaving an
        // orphaned account behind.
        tx.rollback().await?;
        return Err(StoreError::IdentityTaken {
            provider: provider.to_owned(),
        });
    }

    tx.commit().await?;
    Ok(User {
        id,
        display_name: display_name.to_owned(),
        age_bracket,
        is_guest,
    })
}

/// Links an additional platform identity to an existing account.
///
/// # Errors
/// [`StoreError::IdentityTaken`] if it already belongs to somebody else. That
/// is the conflict the account-merge screen exists for: silently moving the
/// link would take a rating history away from whoever had it.
pub async fn link_identity(
    pool: &PgPool,
    user_id: Uuid,
    provider: &str,
    subject: &str,
) -> Result<(), StoreError> {
    let linked = sqlx::query(
        "insert into identities (id, user_id, provider, subject)
         values ($1, $2, $3, $4)
         on conflict (provider, subject) do nothing",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(provider)
    .bind(subject)
    .execute(pool)
    .await?;

    if linked.rows_affected() == 0 {
        // Already ours is fine; already someone else's is not.
        let owner = user_for_identity(pool, provider, subject).await?;
        if owner.map(|u| u.id) != Some(user_id) {
            return Err(StoreError::IdentityTaken {
                provider: provider.to_owned(),
            });
        }
    }
    Ok(())
}

pub async fn user(pool: &PgPool, id: Uuid) -> Result<Option<User>, StoreError> {
    let row: Option<(Uuid, String, String, bool)> =
        sqlx::query_as("select id, display_name, age_bracket, is_guest from users where id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    row.map(to_user).transpose()
}

fn to_user(row: (Uuid, String, String, bool)) -> Result<User, StoreError> {
    let (id, display_name, bracket, is_guest) = row;
    Ok(User {
        id,
        display_name,
        age_bracket: AgeBracket::parse(&bracket)
            .ok_or_else(|| StoreError::Corrupt(format!("users.age_bracket = {bracket}")))?,
        is_guest,
    })
}

// ---- refresh tokens -----------------------------------------------------

pub async fn store_refresh(
    pool: &PgPool,
    user_id: Uuid,
    token: &RefreshToken,
) -> Result<Uuid, StoreError> {
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into refresh_tokens (id, user_id, token_hash, expires_at)
         values ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(user_id)
    .bind(&token.hash)
    .bind(token.expires_at)
    .execute(pool)
    .await?;
    Ok(id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// Rotated: the old token is spent and this is its replacement.
    Rotated { user_id: Uuid, token: String },
    /// Unknown, expired, or already revoked.
    Rejected,
    /// A token that had already been rotated was presented again. That means it
    /// leaked, so the entire chain for this user is revoked and they must sign
    /// in afresh.
    Reused { user_id: Uuid },
}

/// Exchanges a refresh token for a new pair, detecting reuse.
/// One row of `refresh_tokens`, as the rotation query reads it.
type RefreshRow = (
    Uuid,
    Uuid,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    Option<Uuid>,
);

pub async fn rotate_refresh(
    pool: &PgPool,
    presented: &str,
    now: DateTime<Utc>,
) -> Result<RefreshOutcome, StoreError> {
    let hash = hash_refresh(presented);

    let row: Option<RefreshRow> = sqlx::query_as(
        "select id, user_id, expires_at, revoked_at, replaced_by
               from refresh_tokens where token_hash = $1",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;

    let Some((id, user_id, expires_at, revoked_at, replaced_by)) = row else {
        return Ok(RefreshOutcome::Rejected);
    };

    if replaced_by.is_some() {
        // Rotation is single-use. Seeing a spent token again means two parties
        // hold it, and we cannot tell which is the thief — so neither keeps it.
        sqlx::query(
            "update refresh_tokens set revoked_at = now()
              where user_id = $1 and revoked_at is null",
        )
        .bind(user_id)
        .execute(pool)
        .await?;
        return Ok(RefreshOutcome::Reused { user_id });
    }

    if revoked_at.is_some() || expires_at <= now {
        return Ok(RefreshOutcome::Rejected);
    }

    let next = RefreshToken::generate(now);
    let mut tx = pool.begin().await?;
    let next_id = Uuid::new_v4();
    sqlx::query(
        "insert into refresh_tokens (id, user_id, token_hash, expires_at)
         values ($1, $2, $3, $4)",
    )
    .bind(next_id)
    .bind(user_id)
    .bind(&next.hash)
    .bind(next.expires_at)
    .execute(&mut *tx)
    .await?;
    sqlx::query("update refresh_tokens set replaced_by = $1, revoked_at = now() where id = $2")
        .bind(next_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    Ok(RefreshOutcome::Rotated {
        user_id,
        token: next.secret,
    })
}

// ---- moderation ---------------------------------------------------------

/// The reasons a report may carry.
///
/// A fixed list rather than free text: free text invites people to write things
/// we would then have to store, read and defend.
pub const REPORT_REASONS: [&str; 5] = [
    "abusive_voice",
    "abusive_chat",
    "cheating",
    "stalling",
    "other",
];

/// Blocks somebody. Idempotent — blocking twice is not an error, and asking the
/// player to check whether they already did is absurd.
pub async fn block(pool: &PgPool, blocker: Uuid, blocked: Uuid) -> Result<(), StoreError> {
    if blocker == blocked {
        return Ok(());
    }
    sqlx::query(
        "insert into blocks (blocker_id, blocked_id) values ($1, $2)
         on conflict do nothing",
    )
    .bind(blocker)
    .bind(blocked)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn unblock(pool: &PgPool, blocker: Uuid, blocked: Uuid) -> Result<(), StoreError> {
    sqlx::query("delete from blocks where blocker_id = $1 and blocked_id = $2")
        .bind(blocker)
        .bind(blocked)
        .execute(pool)
        .await?;
    Ok(())
}

/// Everyone this player must not be matched with.
///
/// Symmetric on purpose: if either has blocked the other, they do not meet.
/// A one-way block would let the blocked party keep turning up, which is
/// exactly what the person blocking was trying to stop.
pub async fn unmatchable(pool: &PgPool, player: Uuid) -> Result<Vec<Uuid>, StoreError> {
    let rows: Vec<(Uuid,)> = sqlx::query_as(
        "select blocked_id from blocks where blocker_id = $1
         union
         select blocker_id from blocks where blocked_id = $1",
    )
    .bind(player)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

/// Files a report.
///
/// # Errors
/// [`StoreError::Corrupt`] if the reason is not one of [`REPORT_REASONS`].
pub async fn report(
    pool: &PgPool,
    reporter: Uuid,
    reported: Uuid,
    game_id: Option<Uuid>,
    reason: &str,
) -> Result<Uuid, StoreError> {
    if !REPORT_REASONS.contains(&reason) {
        return Err(StoreError::Corrupt(format!(
            "unknown report reason `{reason}`"
        )));
    }
    if reporter == reported {
        return Err(StoreError::Corrupt("cannot report yourself".to_owned()));
    }
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into reports (id, reporter_id, reported_id, game_id, reason)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(reporter)
    .bind(reported)
    .bind(game_id)
    .bind(reason)
    .execute(pool)
    .await?;
    Ok(id)
}

/// How many distinct people have reported this account recently.
///
/// Distinct reporters, not reports: one determined person filing ten reports is
/// not the same signal as ten people filing one each, and treating them alike
/// hands anybody a way to get a stranger restricted.
pub async fn distinct_reporters(
    pool: &PgPool,
    reported: Uuid,
    within_days: i32,
) -> Result<i64, StoreError> {
    let (count,): (i64,) = sqlx::query_as(
        "select count(distinct reporter_id) from reports
          where reported_id = $1
            and created_at > now() - make_interval(days => $2)",
    )
    .bind(reported)
    .bind(within_days)
    .fetch_one(pool)
    .await?;
    Ok(count)
}
