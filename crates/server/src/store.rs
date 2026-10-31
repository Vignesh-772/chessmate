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
    /// The short identifier a player can read out. See migration 0004.
    pub public_id: String,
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
    load_document(pool).await
}

/// Writes the config document and bumps its version.
pub async fn save_config(pool: &PgPool, config: &AppConfig) -> Result<AppConfig, StoreError> {
    let mut next = config.clone();
    next.config_version = config.config_version + 1;
    save_document(pool, next.config_version, &next).await?;
    Ok(next)
}

/// Reads whichever app's document the `app_config` row holds.
///
/// Every app's database has the same one-row table (ADR 0011); what differs is
/// the document's shape, which is the type parameter.
pub async fn load_document<T>(pool: &PgPool) -> Result<T, StoreError>
where
    T: serde::de::DeserializeOwned + Default,
{
    let row: Option<(serde_json::Value,)> =
        sqlx::query_as("select document from app_config where id = 1")
            .fetch_optional(pool)
            .await?;

    match row {
        None => Ok(T::default()),
        Some((document,)) => serde_json::from_value(document)
            .map_err(|e| StoreError::Corrupt(format!("app_config.document: {e}"))),
    }
}

/// Replaces the `app_config` row. The caller has already bumped the version.
pub async fn save_document<T: serde::Serialize>(
    pool: &PgPool,
    version: i64,
    document: &T,
) -> Result<(), StoreError> {
    let document = serde_json::to_value(document)
        .map_err(|e| StoreError::Corrupt(format!("serialising config: {e}")))?;

    sqlx::query(
        "insert into app_config (id, version, document, updated_at)
         values (1, $1, $2, now())
         on conflict (id) do update
            set version = excluded.version,
                document = excluded.document,
                updated_at = now()",
    )
    .bind(version)
    .bind(&document)
    .execute(pool)
    .await?;
    Ok(())
}

// ---- accounts -----------------------------------------------------------

/// Finds the account a platform identity belongs to.
pub async fn user_for_identity(
    pool: &PgPool,
    provider: &str,
    subject: &str,
) -> Result<Option<User>, StoreError> {
    let row: Option<(Uuid, String, String, String, bool)> = sqlx::query_as(
        "select u.id, u.public_id, u.display_name, u.age_bracket, u.is_guest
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

/// The one account a Google or Apple identity with this verified address
/// already belongs to.
///
/// None when there is no such account, and also when there is more than one:
/// duplicates made before addresses were recorded are not ours to resolve by
/// guessing which one somebody meant.
pub async fn user_for_verified_email(
    pool: &PgPool,
    email: &str,
) -> Result<Option<User>, StoreError> {
    let rows: Vec<(Uuid, String, String, String, bool)> = sqlx::query_as(
        "select distinct u.id, u.public_id, u.display_name, u.age_bracket, u.is_guest
           from users u
           join identities i on i.user_id = u.id
          where i.verified_email = $1 and i.provider in ('google', 'apple')
          limit 2",
    )
    .bind(email)
    .fetch_all(pool)
    .await?;

    if rows.len() != 1 {
        return Ok(None);
    }
    rows.into_iter().next().map(to_user).transpose()
}

/// Records the address the issuer vouched for on an identity.
///
/// Only ever set, never cleared: Apple includes the address only when it was
/// asked for at the first authorisation, so its absence later is not news.
pub async fn remember_verified_email(
    pool: &PgPool,
    provider: &str,
    subject: &str,
    email: &str,
) -> Result<(), StoreError> {
    sqlx::query("update identities set verified_email = $3 where provider = $1 and subject = $2")
        .bind(provider)
        .bind(subject)
        .bind(email)
        .execute(pool)
        .await?;
    Ok(())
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

    // Retried rather than trusted to luck: 31^6 is a large space, but the
    // failure mode of a collision is a unique-violation on somebody's very
    // first sign-in, which is the worst possible moment for one.
    let mut public_id = String::new();
    for attempt in 0..8 {
        let candidate = new_public_id(&mut rand::rng());
        let taken: Option<(i32,)> = sqlx::query_as("select 1 from users where public_id = $1")
            .bind(&candidate)
            .fetch_optional(&mut *tx)
            .await?;
        if taken.is_none() {
            public_id = candidate;
            break;
        }
        if attempt == 7 {
            tx.rollback().await?;
            return Err(StoreError::Corrupt(
                "could not allocate a free public id".to_owned(),
            ));
        }
    }

    sqlx::query(
        "insert into users (id, public_id, display_name, age_bracket, is_guest)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(&public_id)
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
        public_id,
        display_name: display_name.to_owned(),
        age_bracket,
        is_guest,
    })
}

/// Six characters a player can read out over a call without being asked to
/// spell it. Same alphabet as the room codes, and for the same reason.
fn new_public_id(rng: &mut impl rand::Rng) -> String {
    (0..6)
        .map(|_| CODE_ALPHABET[rng.random_range(0..CODE_ALPHABET.len())] as char)
        .collect()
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

/// The account behind an authenticated request.
///
/// An account inside its deletion grace period is deliberately invisible here,
/// so a signed access token stops working the moment the button is pressed
/// rather than lingering until it expires. Sign-in resolves accounts through
/// the identity tables instead, which is what still lets somebody undo it.
pub async fn user(pool: &PgPool, id: Uuid) -> Result<Option<User>, StoreError> {
    let row: Option<(Uuid, String, String, String, bool)> = sqlx::query_as(
        "select id, public_id, display_name, age_bracket, is_guest from users \
         where id = $1 and deletion_requested_at is null",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    row.map(to_user).transpose()
}

/// Looks an account up by the short id a player would read out.
pub async fn user_by_public_id(pool: &PgPool, public_id: &str) -> Result<Option<User>, StoreError> {
    let row: Option<(Uuid, String, String, String, bool)> = sqlx::query_as(
        "select id, public_id, display_name, age_bracket, is_guest from users \
         where public_id = upper($1)",
    )
    .bind(public_id)
    .fetch_optional(pool)
    .await?;
    row.map(to_user).transpose()
}

fn to_user(row: (Uuid, String, String, String, bool)) -> Result<User, StoreError> {
    let (id, public_id, display_name, bracket, is_guest) = row;
    Ok(User {
        id,
        public_id,
        display_name,
        age_bracket: AgeBracket::parse(&bracket)
            .ok_or_else(|| StoreError::Corrupt(format!("users.age_bracket = {bracket}")))?,
        is_guest,
    })
}

// ---- refresh tokens -----------------------------------------------------

/// Stores a new refresh token. Takes any executor so a sign-in that changes
/// other things too (carrom's link-code redeem) can issue inside its own
/// transaction.
pub async fn store_refresh<'e>(
    executor: impl sqlx::PgExecutor<'e>,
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
    .execute(executor)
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

// ---- games and ratings --------------------------------------------------

/// What one player's rating did as a result of a game.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RatingChange {
    pub user_id: Uuid,
    pub before: f64,
    pub after: f64,
    pub provisional: bool,
}

impl RatingChange {
    #[must_use]
    pub fn delta(self) -> f64 {
        self.after - self.before
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settlement {
    pub white: RatingChange,
    pub black: RatingChange,
}

/// Reads a player's rating in one pool, or the provisional default.
///
/// An absent row is not an error: everybody's first game is played against a
/// rating that does not exist yet.
pub async fn rating_in(
    pool: &PgPool,
    user_id: Uuid,
    speed: &str,
) -> Result<crate::rating::Rating, StoreError> {
    let row: Option<(f64, f64, f64)> = sqlx::query_as(
        "select rating, deviation, volatility from ratings \
         where user_id = $1 and time_control = $2",
    )
    .bind(user_id)
    .bind(speed)
    .fetch_optional(pool)
    .await?;
    Ok(row.map_or_else(
        crate::rating::Rating::default,
        |(rating, deviation, volatility)| crate::rating::Rating {
            rating,
            deviation,
            volatility,
        },
    ))
}

/// Archives a finished game and applies the Glicko-2 update to both players.
///
/// The whole thing is one transaction: a game that is recorded but not rated,
/// or rated but not recorded, is worse than one that failed outright, because
/// nothing downstream can tell it happened.
///
/// # Errors
/// If the database is unreachable or the write fails.
pub async fn settle_game(
    pool: &PgPool,
    game: &crate::game::hub::FinishedGame,
    rated: bool,
) -> Result<Settlement, StoreError> {
    use crate::game::hub::rating_outcomes;
    use crate::game::room::describe;

    let speed = crate::rating::speed(&game.time_control);
    let (result, termination) = describe(game.result);

    // Both ratings are read before either is written, and each update is fed
    // the opponent's PRE-game rating. Updating white first and then rating
    // black against white's new number would make the pair's rating change
    // depend on the order they were processed in, which is not what Glicko-2
    // says and would quietly leak points into or out of the pool.
    let white_before = rating_in(pool, game.white, speed).await?;
    let black_before = rating_in(pool, game.black, speed).await?;

    let (white_outcome, black_outcome) = rating_outcomes(game.result);
    let (white_after, black_after) = if rated {
        (
            crate::rating::update(white_before, &[(black_before, white_outcome)]),
            crate::rating::update(black_before, &[(white_before, black_outcome)]),
        )
    } else {
        (white_before, black_before)
    };

    let started_at =
        DateTime::from_timestamp_millis(i64::try_from(game.started_at_ms).unwrap_or(i64::MAX))
            .unwrap_or_else(Utc::now);

    let mut tx = pool.begin().await?;

    sqlx::query(
        "insert into games (id, white_id, black_id, time_control, result, termination, \
                            moves, ply_count, final_fen, rated, \
                            white_rating_before, black_rating_before, \
                            white_rating_after, black_rating_after, started_at) \
         values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15) \
         on conflict (id) do nothing",
    )
    .bind(game.game_id)
    .bind(game.white)
    .bind(game.black)
    .bind(&game.time_control)
    .bind(result)
    .bind(termination)
    .bind(game.moves.join(" "))
    .bind(i32::try_from(game.moves.len()).unwrap_or(i32::MAX))
    .bind(&game.final_fen)
    .bind(rated)
    .bind(white_before.rating.round() as i32)
    .bind(black_before.rating.round() as i32)
    .bind(white_after.rating.round() as i32)
    .bind(black_after.rating.round() as i32)
    .bind(started_at)
    .execute(&mut *tx)
    .await?;

    if rated {
        for (user_id, after) in [(game.white, white_after), (game.black, black_after)] {
            sqlx::query(
                "insert into ratings (user_id, time_control, rating, deviation, volatility, \
                                      games_played, updated_at) \
                 values ($1,$2,$3,$4,$5,1,now()) \
                 on conflict (user_id, time_control) do update set \
                     rating = excluded.rating, \
                     deviation = excluded.deviation, \
                     volatility = excluded.volatility, \
                     games_played = ratings.games_played + 1, \
                     updated_at = now()",
            )
            .bind(user_id)
            .bind(speed)
            .bind(after.rating)
            .bind(after.deviation)
            .bind(after.volatility)
            .execute(&mut *tx)
            .await?;
        }
    }

    tx.commit().await?;

    Ok(Settlement {
        white: RatingChange {
            user_id: game.white,
            before: white_before.rating,
            after: white_after.rating,
            provisional: white_after.is_provisional(),
        },
        black: RatingChange {
            user_id: game.black,
            before: black_before.rating,
            after: black_after.rating,
            provisional: black_after.is_provisional(),
        },
    })
}

/// One pool's rating, as shown on a profile.
#[derive(Debug, Clone, PartialEq)]
pub struct RatingEntry {
    pub speed: String,
    pub rating: i32,
    pub provisional: bool,
    pub games_played: i32,
}

/// A row in the recent-games list.
#[derive(Debug, Clone, PartialEq)]
pub struct GameSummary {
    pub id: Uuid,
    pub opponent_id: Uuid,
    pub opponent_name: String,
    pub played_white: bool,
    pub time_control: String,
    /// From this player's point of view: "win" | "loss" | "draw".
    pub outcome: String,
    pub termination: String,
    pub rating_delta: Option<i32>,
    pub ply_count: i32,
    pub finished_at: DateTime<Utc>,
}

pub async fn ratings_of(pool: &PgPool, user_id: Uuid) -> Result<Vec<RatingEntry>, StoreError> {
    let rows: Vec<(String, f64, f64, i32)> = sqlx::query_as(
        "select time_control, rating, deviation, games_played from ratings \
         where user_id = $1 order by games_played desc",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(speed, rating, deviation, games_played)| RatingEntry {
            speed,
            rating: rating.round() as i32,
            provisional: deviation > 110.0,
            games_played,
        })
        .collect())
}

/// One row of the recent-games query, named so the eleven columns cannot be
/// silently transposed the way a tuple of that width can be.
#[derive(sqlx::FromRow)]
struct GameSummaryRow {
    id: Uuid,
    opponent_id: Uuid,
    opponent_name: String,
    played_white: bool,
    time_control: String,
    result: String,
    termination: String,
    rating_before: Option<i32>,
    rating_after: Option<i32>,
    ply_count: i32,
    finished_at: DateTime<Utc>,
}

/// This player's games, newest first.
///
/// Everything is flipped into the player's own point of view here rather than
/// on the client: "you lost on time" is one fact, and working it out from
/// `result = black_wins` plus `you were white` in three different clients is
/// three chances to get it backwards.
pub async fn recent_games(
    pool: &PgPool,
    user_id: Uuid,
    limit: i64,
) -> Result<Vec<GameSummary>, StoreError> {
    let rows: Vec<GameSummaryRow> = sqlx::query_as(
        "select g.id, \
                case when g.white_id = $1 then g.black_id else g.white_id end as opponent_id, \
                u.display_name as opponent_name, \
                (g.white_id = $1) as played_white, \
                g.time_control, g.result, g.termination, \
                case when g.white_id = $1 then g.white_rating_before \
                     else g.black_rating_before end as rating_before, \
                case when g.white_id = $1 then g.white_rating_after \
                     else g.black_rating_after end as rating_after, \
                g.ply_count, g.finished_at \
         from games g \
         join users u on u.id = case when g.white_id = $1 then g.black_id else g.white_id end \
         where g.white_id = $1 or g.black_id = $1 \
         order by g.finished_at desc limit $2",
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let outcome = match (r.result.as_str(), r.played_white) {
                ("draw", _) => "draw",
                ("white_wins", true) | ("black_wins", false) => "win",
                _ => "loss",
            };
            GameSummary {
                id: r.id,
                opponent_id: r.opponent_id,
                opponent_name: r.opponent_name,
                played_white: r.played_white,
                time_control: r.time_control,
                outcome: outcome.to_owned(),
                termination: r.termination,
                rating_delta: r.rating_before.zip(r.rating_after).map(|(b, a)| a - b),
                ply_count: r.ply_count,
                finished_at: r.finished_at,
            }
        })
        .collect())
}

/// Win/draw/loss totals across every pool.
pub async fn record_of(pool: &PgPool, user_id: Uuid) -> Result<(i64, i64, i64), StoreError> {
    let row: (i64, i64, i64) = sqlx::query_as(
        "select \
           count(*) filter (where (white_id = $1 and result = 'white_wins') \
                               or (black_id = $1 and result = 'black_wins')), \
           count(*) filter (where result = 'draw'), \
           count(*) filter (where (white_id = $1 and result = 'black_wins') \
                               or (black_id = $1 and result = 'white_wins')) \
         from games where white_id = $1 or black_id = $1",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(row)
}

/// The moves of one game, for replay and review.
pub async fn game_moves(
    pool: &PgPool,
    game_id: Uuid,
) -> Result<Option<(Vec<String>, String, String)>, StoreError> {
    let row: Option<(String, String, String)> =
        sqlx::query_as("select moves, result, termination from games where id = $1")
            .bind(game_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(moves, result, termination)| {
        (
            moves
                .split_whitespace()
                .map(std::borrow::ToOwned::to_owned)
                .collect(),
            result,
            termination,
        )
    }))
}

// ---- private rooms ------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub id: Uuid,
    pub code: String,
    pub host_id: Uuid,
    pub host_name: String,
    pub guest_id: Option<Uuid>,
    pub time_control: String,
    pub rated: bool,
    pub status: String,
}

/// How long an unclaimed invitation stays valid.
///
/// Long enough to send someone a code and have them open the app; short enough
/// that the pool of live codes stays small, which is what keeps them short.
const ROOM_TTL_MINUTES: i64 = 30;

/// Characters a room code is built from.
///
/// No `0`, `O`, `1`, `I` or `L`: these codes get read aloud and typed in by
/// hand, and those five are where that goes wrong.
pub(crate) const CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

fn new_code(rng: &mut impl rand::Rng) -> String {
    (0..5)
        .map(|_| CODE_ALPHABET[rng.random_range(0..CODE_ALPHABET.len())] as char)
        .collect()
}

/// Opens a private room and returns its code.
///
/// Retries on collision rather than trusting to luck: with a five-character
/// alphabet of 31 there is plenty of room, but "plenty" is not "none" and the
/// failure mode is somebody joining a stranger's game.
pub async fn create_room(
    pool: &PgPool,
    host: Uuid,
    time_control: &str,
    rated: bool,
) -> Result<Room, StoreError> {
    // A player may only host one open room; a second would strand the first.
    sqlx::query("update rooms set status = 'cancelled' where host_id = $1 and status = 'open'")
        .bind(host)
        .execute(pool)
        .await?;

    let expires = Utc::now() + chrono::Duration::minutes(ROOM_TTL_MINUTES);
    for _ in 0..8 {
        let code = new_code(&mut rand::rng());
        let id = Uuid::new_v4();
        let result = sqlx::query(
            "insert into rooms (id, code, host_id, time_control, rated, expires_at) \
             values ($1,$2,$3,$4,$5,$6)",
        )
        .bind(id)
        .bind(&code)
        .bind(host)
        .bind(time_control)
        .bind(rated)
        .bind(expires)
        .execute(pool)
        .await;

        match result {
            Ok(_) => {
                let host_name = display_name(pool, host).await?;
                return Ok(Room {
                    id,
                    code,
                    host_id: host,
                    host_name,
                    guest_id: None,
                    time_control: time_control.to_owned(),
                    rated,
                    status: "open".to_owned(),
                });
            }
            // A unique violation means the code was taken; anything else is real.
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(StoreError::Corrupt(
        "could not allocate a free room code".to_owned(),
    ))
}

async fn display_name(pool: &PgPool, id: Uuid) -> Result<String, StoreError> {
    let name: Option<(String,)> = sqlx::query_as("select display_name from users where id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(name.map_or_else(|| "Player".to_owned(), |(n,)| n))
}

/// Claims an open room for [guest], returning it if the code was good.
///
/// The update is the check: doing this as a select then an update lets two
/// people claim the same room in the gap between them.
pub async fn claim_room(
    pool: &PgPool,
    code: &str,
    guest: Uuid,
) -> Result<Option<Room>, StoreError> {
    let row: Option<(Uuid, String, Uuid, String, bool)> = sqlx::query_as(
        // The last clause is the test-account rule: a room a test account is
        // hosting can only be claimed by another test account. A room code is
        // five characters and gets read aloud, screenshotted and pasted into
        // support threads, so "nobody will guess it" is not the protection
        // people assume it is.
        "update rooms set guest_id = $2, status = 'started' \
         where upper(code) = upper($1) and status = 'open' and expires_at > now() \
           and host_id <> $2 \
           and (coalesce((select u.is_test from users u where u.id = rooms.host_id), false) = false \
                or coalesce((select u.is_test from users u where u.id = $2), false)) \
         returning id, code, host_id, time_control, rated",
    )
    .bind(code)
    .bind(guest)
    .fetch_optional(pool)
    .await?;

    let Some((id, code, host_id, time_control, rated)) = row else {
        return Ok(None);
    };
    let host_name = display_name(pool, host_id).await?;
    Ok(Some(Room {
        id,
        code,
        host_id,
        host_name,
        guest_id: Some(guest),
        time_control,
        rated,
        status: "started".to_owned(),
    }))
}

pub async fn cancel_room(pool: &PgPool, id: Uuid, host: Uuid) -> Result<bool, StoreError> {
    let done = sqlx::query(
        "update rooms set status = 'cancelled' \
         where id = $1 and host_id = $2 and status = 'open'",
    )
    .bind(id)
    .bind(host)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Attaches the game that a claimed room produced.
pub async fn room_started(pool: &PgPool, room: Uuid, game: Uuid) -> Result<(), StoreError> {
    sqlx::query("update rooms set game_id = $2 where id = $1")
        .bind(room)
        .bind(game)
        .execute(pool)
        .await?;
    Ok(())
}

/// Marks rooms nobody claimed in time. Called from the caretaker.
pub async fn expire_rooms(pool: &PgPool) -> Result<u64, StoreError> {
    let done = sqlx::query(
        "update rooms set status = 'expired' where status = 'open' and expires_at <= now()",
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

// ---- arena tournaments --------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Tournament {
    pub id: Uuid,
    /// The short code somebody shares. Same alphabet as the room codes.
    pub code: String,
    pub name: String,
    pub time_control: String,
    pub status: String,
    pub starts_at: DateTime<Utc>,
    pub duration_minutes: i32,
    pub rated: bool,
    pub players: i64,
    /// Whether the asking player is in this one, and how they are doing.
    ///
    /// Carried in the list rather than fetched per arena: the screen needs it
    /// for every row, and a request per row to answer "am I in this" would be
    /// a request per row.
    pub joined: bool,
    pub your_score: Option<i32>,
    pub your_rank: Option<i64>,
    pub your_games: Option<i32>,
    /// Whether the viewer has said they are ready for another game.
    pub your_ready: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Standing {
    pub user_id: Uuid,
    pub display_name: String,
    pub score: i32,
    pub games_played: i32,
    pub wins: i32,
    pub draws: i32,
    pub losses: i32,
    pub streak: i32,
}

/// Arena scoring. Two for a win, one for a draw.
///
/// The streak bonus doubles a win once a player has three in a row, which is
/// what stops an arena being decided purely by who played the most games: it
/// rewards a run of good results over a grind.
const WIN_POINTS: i32 = 2;
const DRAW_POINTS: i32 = 1;
const STREAK_THRESHOLD: i32 = 3;

#[must_use]
pub fn arena_points(outcome: crate::rating::Outcome, streak_before: i32) -> i32 {
    let doubled = streak_before >= STREAK_THRESHOLD;
    match outcome {
        crate::rating::Outcome::Win => {
            if doubled {
                WIN_POINTS * 2
            } else {
                WIN_POINTS
            }
        }
        crate::rating::Outcome::Draw => DRAW_POINTS,
        crate::rating::Outcome::Loss => 0,
    }
}

pub async fn create_tournament(
    pool: &PgPool,
    name: &str,
    time_control: &str,
    created_by: Uuid,
    starts_at: DateTime<Utc>,
    duration_minutes: i32,
    rated: bool,
) -> Result<Uuid, StoreError> {
    let id = Uuid::new_v4();
    // Retried rather than trusted to luck, exactly as the room codes are: the
    // failure mode of a collision is somebody joining a stranger's arena.
    for attempt in 0..8 {
        let code = new_code(&mut rand::rng());
        let result = sqlx::query(
            "insert into tournaments (id, code, name, time_control, created_by, \
                                      starts_at, duration_minutes, rated) \
             values ($1,$2,$3,$4,$5,$6,$7,$8)",
        )
        .bind(id)
        .bind(&code)
        .bind(name)
        .bind(time_control)
        .bind(created_by)
        .bind(starts_at)
        .bind(duration_minutes)
        .bind(rated)
        .execute(pool)
        .await;

        match result {
            Ok(_) => return Ok(id),
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() && attempt < 7 => {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(StoreError::Corrupt(
        "could not allocate a free arena code".to_owned(),
    ))
}

/// The arena a code names, if it is still open.
/// The arena a code names, if the caller is allowed to see it.
///
/// A test account's arena is invisible to everybody else, and that has to hold
/// for the code as much as for the list — otherwise a reviewer reads a code out
/// in a support thread, or a screenshot goes past, and a real player lands in
/// it. Returning `None` gives them the same "no such arena" as a code that
/// never existed, which is the truthful answer from where they stand.
pub async fn tournament_for_code(
    pool: &PgPool,
    code: &str,
    viewer: Uuid,
) -> Result<Option<Uuid>, StoreError> {
    let row: Option<(Uuid,)> = sqlx::query_as(
        "select t.id from tournaments t \
         where upper(t.code) = upper($1) and t.status in ('scheduled', 'running') \
           and (coalesce((select u.is_test from users u where u.id = t.created_by), false) = false \
                or coalesce((select u.is_test from users u where u.id = $2), false))",
    )
    .bind(code.trim())
    .bind(viewer)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id,)| id))
}

/// Says whether this player wants another game right now.
///
/// The arena still pairs continuously; this is what it pairs FROM. Without it
/// a game ends and the next one starts before the player has seen their own
/// result, which is the correct behaviour on a computer with a lobby on screen
/// and the wrong one on a phone.
pub async fn set_ready(
    pool: &PgPool,
    tournament: Uuid,
    user: Uuid,
    ready: bool,
) -> Result<(), StoreError> {
    sqlx::query(
        "update tournament_players set ready = $3 \
         where tournament_id = $1 and user_id = $2",
    )
    .bind(tournament)
    .bind(user)
    .bind(ready)
    .execute(pool)
    .await?;
    Ok(())
}

/// One arena as the list query returns it.
#[derive(sqlx::FromRow)]
struct TournamentRow {
    id: Uuid,
    code: String,
    name: String,
    time_control: String,
    status: String,
    starts_at: DateTime<Utc>,
    duration_minutes: i32,
    rated: bool,
    players: i64,
    joined: bool,
    your_score: Option<i32>,
    your_rank: Option<i64>,
    your_games: Option<i32>,
    your_ready: bool,
}

/// Arenas worth showing, with this player's standing in each.
///
/// A finished arena is only worth showing to somebody who was IN it: a list of
/// other people's results is not history, it is clutter. Running and upcoming
/// ones are shown to everybody, because those are the ones you can still join.
///
/// Except an arena a test account made, which only test accounts see. A store
/// reviewer has to create one to check the feature works, and the alternative
/// to hiding it is an arena called "test" sitting at the top of the list for
/// every real player — or us deleting rows behind the reviewer to compensate.
/// An arena whose creator has since been deleted (`created_by` is null) is
/// treated as ordinary, because it is.
pub async fn tournaments(pool: &PgPool, viewer: Uuid) -> Result<Vec<Tournament>, StoreError> {
    let rows: Vec<TournamentRow> = sqlx::query_as(
        "select t.id, t.code, t.name, t.time_control, t.status, t.starts_at, \
                t.duration_minutes, t.rated, \
                count(p.user_id) as players, \
                (mine.user_id is not null) as joined, \
                mine.score as your_score, \
                mine.games_played as your_games, \
                coalesce(mine.ready, false) as your_ready, \
                case when mine.user_id is null then null else ( \
                    select 1 + count(*) from tournament_players other \
                    where other.tournament_id = t.id \
                      and (other.score, -other.games_played) \
                          > (mine.score, -mine.games_played) \
                ) end as your_rank \
         from tournaments t \
         left join tournament_players p on p.tournament_id = t.id \
         left join tournament_players mine \
                on mine.tournament_id = t.id and mine.user_id = $1 \
         where (t.status in ('scheduled', 'running') \
                or (t.status = 'finished' and mine.user_id is not null \
                    and t.starts_at > now() - interval '30 days')) \
           and (coalesce((select u.is_test from users u where u.id = t.created_by), false) = false \
                or coalesce((select u.is_test from users u where u.id = $1), false)) \
         group by t.id, mine.user_id, mine.score, mine.games_played, mine.ready \
         order by case when mine.user_id is not null then 0 else 1 end, \
                  case t.status when 'running' then 0 when 'scheduled' then 1 else 2 end, \
                  t.starts_at",
    )
    .bind(viewer)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Tournament {
            id: r.id,
            code: r.code,
            name: r.name,
            time_control: r.time_control,
            status: r.status,
            starts_at: r.starts_at,
            duration_minutes: r.duration_minutes,
            rated: r.rated,
            players: r.players,
            joined: r.joined,
            your_score: r.your_score,
            your_rank: r.your_rank,
            your_games: r.your_games,
            your_ready: r.your_ready,
        })
        .collect())
}

/// The time control an arena is played at.
///
/// Its own query because the pairing loop has no viewer and no business
/// inventing one — `tournaments` is written around "how is THIS player doing",
/// which is a question the caretaker is not asking.
pub async fn tournament_time_control(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<String>, StoreError> {
    let row: Option<(String,)> =
        sqlx::query_as("select time_control from tournaments where id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(t,)| t))
}

pub async fn tournament(
    pool: &PgPool,
    id: Uuid,
    viewer: Uuid,
) -> Result<Option<Tournament>, StoreError> {
    Ok(tournaments(pool, viewer)
        .await?
        .into_iter()
        .find(|t| t.id == id))
}

/// Adds a player to an arena. Joining twice is not an error.
pub async fn join_tournament(pool: &PgPool, id: Uuid, user: Uuid) -> Result<bool, StoreError> {
    let open: Option<(String,)> = sqlx::query_as("select status from tournaments where id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    // Joining a running arena late is allowed and is the point of the format.
    match open.as_ref().map(|(s,)| s.as_str()) {
        Some("scheduled" | "running") => {}
        _ => return Ok(false),
    }
    sqlx::query(
        "insert into tournament_players (tournament_id, user_id) values ($1,$2) \
         on conflict do nothing",
    )
    .bind(id)
    .bind(user)
    .execute(pool)
    .await?;
    Ok(true)
}

pub async fn leave_tournament(pool: &PgPool, id: Uuid, user: Uuid) -> Result<(), StoreError> {
    sqlx::query(
        "delete from tournament_players where tournament_id = $1 and user_id = $2 \
         and games_played = 0",
    )
    .bind(id)
    .bind(user)
    .execute(pool)
    .await?;
    Ok(())
}

/// One row of the standings query.
#[derive(sqlx::FromRow)]
struct StandingRow {
    user_id: Uuid,
    display_name: String,
    score: i32,
    games_played: i32,
    wins: i32,
    draws: i32,
    losses: i32,
    streak: i32,
}

pub async fn standings(pool: &PgPool, id: Uuid) -> Result<Vec<Standing>, StoreError> {
    let rows: Vec<StandingRow> = sqlx::query_as(
        "select p.user_id, u.display_name, p.score, p.games_played, \
                p.wins, p.draws, p.losses, p.streak \
         from tournament_players p join users u on u.id = p.user_id \
         where p.tournament_id = $1 \
         order by p.score desc, p.games_played asc, u.display_name asc",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Standing {
            user_id: r.user_id,
            display_name: r.display_name,
            score: r.score,
            games_played: r.games_played,
            wins: r.wins,
            draws: r.draws,
            losses: r.losses,
            streak: r.streak,
        })
        .collect())
}

/// Players in a running arena who are free to be paired right now.
///
/// Ordered by score so the pairing loop puts leaders against leaders, which is
/// what makes an arena's top board mean something.
pub async fn arena_candidates(pool: &PgPool, id: Uuid) -> Result<Vec<Uuid>, StoreError> {
    let rows: Vec<(Uuid,)> = sqlx::query_as(
        "select user_id from tournament_players \
         where tournament_id = $1 and ready and not playing \
         order by score desc, games_played asc",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

pub async fn set_playing(
    pool: &PgPool,
    id: Uuid,
    players: &[Uuid],
    playing: bool,
) -> Result<(), StoreError> {
    sqlx::query(
        "update tournament_players set playing = $3 \
         where tournament_id = $1 and user_id = any($2)",
    )
    .bind(id)
    .bind(players)
    .bind(playing)
    .execute(pool)
    .await?;
    Ok(())
}

/// Applies one finished arena game to the standings.
pub async fn score_arena_game(
    pool: &PgPool,
    tournament_id: Uuid,
    game: &crate::game::hub::FinishedGame,
) -> Result<(), StoreError> {
    use crate::rating::Outcome;
    let (white_outcome, black_outcome) = crate::game::hub::rating_outcomes(game.result);

    let mut tx = pool.begin().await?;
    sqlx::query("insert into tournament_games (tournament_id, game_id) values ($1,$2) on conflict do nothing")
        .bind(tournament_id)
        .bind(game.game_id)
        .execute(&mut *tx)
        .await?;

    for (user, outcome) in [(game.white, white_outcome), (game.black, black_outcome)] {
        // The streak as it stood BEFORE this game decides whether the win is
        // doubled, so the bonus rewards the run that led here rather than the
        // game that started it.
        let streak_before: i32 = sqlx::query_scalar(
            "select streak from tournament_players where tournament_id = $1 and user_id = $2",
        )
        .bind(tournament_id)
        .bind(user)
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or(0);

        let points = arena_points(outcome, streak_before);
        let streak_after = if outcome == Outcome::Win {
            streak_before + 1
        } else {
            0
        };

        sqlx::query(
            "update tournament_players set \
                 score = score + $3, games_played = games_played + 1, \
                 wins = wins + $4, draws = draws + $5, losses = losses + $6, \
                 streak = $7, playing = false, ready = false \
             where tournament_id = $1 and user_id = $2",
        )
        .bind(tournament_id)
        .bind(user)
        .bind(points)
        .bind(i32::from(outcome == Outcome::Win))
        .bind(i32::from(outcome == Outcome::Draw))
        .bind(i32::from(outcome == Outcome::Loss))
        .bind(streak_after)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Moves arenas between scheduled, running and finished. Called from the
/// caretaker; returns the arenas that are running now.
pub async fn advance_tournaments(pool: &PgPool) -> Result<Vec<Uuid>, StoreError> {
    sqlx::query("update tournaments set status = 'running' where status = 'scheduled' and starts_at <= now()")
        .execute(pool)
        .await?;
    sqlx::query(
        "update tournaments set status = 'finished' where status = 'running' \
         and starts_at + (duration_minutes || ' minutes')::interval <= now()",
    )
    .execute(pool)
    .await?;
    let rows: Vec<(Uuid,)> = sqlx::query_as("select id from tournaments where status = 'running'")
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

#[cfg(test)]
mod arena_tests {
    use super::{CODE_ALPHABET, arena_points, new_code};
    use crate::rating::Outcome;

    #[test]
    fn a_win_is_two_points_and_a_draw_is_one() {
        assert_eq!(arena_points(Outcome::Win, 0), 2);
        assert_eq!(arena_points(Outcome::Draw, 0), 1);
        assert_eq!(arena_points(Outcome::Loss, 0), 0);
    }

    #[test]
    fn a_streak_doubles_the_next_win_only() {
        // Three wins already banked: the fourth is worth double.
        assert_eq!(arena_points(Outcome::Win, 3), 4);
        assert_eq!(
            arena_points(Outcome::Win, 9),
            4,
            "the bonus does not compound"
        );
        // A draw on a streak is still one point. Doubling it would make
        // stalling on a streak the best move available.
        assert_eq!(arena_points(Outcome::Draw, 5), 1);
        assert_eq!(arena_points(Outcome::Loss, 5), 0);
    }

    #[test]
    fn two_wins_is_not_yet_a_streak() {
        assert_eq!(arena_points(Outcome::Win, 2), 2);
    }

    #[test]
    fn room_codes_avoid_characters_people_misread() {
        // These get read aloud and typed by hand. O/0 and I/1/L are where that
        // goes wrong, so they are not in the alphabet at all.
        for bad in b"01OIL" {
            assert!(
                !CODE_ALPHABET.contains(bad),
                "{} must not be in a room code",
                *bad as char
            );
        }
    }

    #[test]
    fn room_codes_are_five_characters_from_the_alphabet() {
        let mut rng = rand::rng();
        for _ in 0..200 {
            let code = new_code(&mut rng);
            assert_eq!(code.chars().count(), 5);
            assert!(code.bytes().all(|b| CODE_ALPHABET.contains(&b)), "{code}");
        }
    }
}

// ---- games played offline ------------------------------------------------

/// A game played away from the server, as the client reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalGame {
    pub id: Uuid,
    pub opponent: String,
    pub level: Option<i32>,
    pub outcome: String,
    pub termination: String,
    pub moves: String,
    pub ply_count: i32,
    pub played_white: bool,
    pub played_at: DateTime<Utc>,
}

/// Stores offline games, ignoring any the client has already sent.
///
/// The id comes from the client precisely so that a retry after a dropped
/// response is free: uploading the same game twice must be a no-op, not a
/// duplicate row in somebody's history.
pub async fn sync_local_games(
    pool: &PgPool,
    user_id: Uuid,
    games: &[LocalGame],
) -> Result<u64, StoreError> {
    let mut stored = 0;
    for game in games {
        let done = sqlx::query(
            "insert into local_games (id, user_id, opponent, level, outcome, \
                                      termination, moves, ply_count, played_white, played_at) \
             values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) \
             on conflict (id) do nothing",
        )
        .bind(game.id)
        .bind(user_id)
        .bind(&game.opponent)
        .bind(game.level)
        .bind(&game.outcome)
        .bind(&game.termination)
        .bind(&game.moves)
        .bind(game.ply_count)
        .bind(game.played_white)
        .bind(game.played_at)
        .execute(pool)
        .await?;
        stored += done.rows_affected();
    }
    Ok(stored)
}

pub async fn local_games(
    pool: &PgPool,
    user_id: Uuid,
    limit: i64,
) -> Result<Vec<LocalGame>, StoreError> {
    let rows: Vec<LocalGameRow> = sqlx::query_as(
        "select id, opponent, level, outcome, termination, moves, ply_count, \
                played_white, played_at \
         from local_games where user_id = $1 order by played_at desc limit $2",
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| LocalGame {
            id: r.id,
            opponent: r.opponent,
            level: r.level,
            outcome: r.outcome,
            termination: r.termination,
            moves: r.moves,
            ply_count: r.ply_count,
            played_white: r.played_white,
            played_at: r.played_at,
        })
        .collect())
}

#[derive(sqlx::FromRow)]
struct LocalGameRow {
    id: Uuid,
    opponent: String,
    level: Option<i32>,
    outcome: String,
    termination: String,
    moves: String,
    ply_count: i32,
    played_white: bool,
    played_at: DateTime<Utc>,
}

// ---- leaderboard ---------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct LeaderboardEntry {
    pub rank: i64,
    pub user_id: Uuid,
    pub public_id: String,
    pub display_name: String,
    pub rating: i32,
    pub games_played: i32,
}

/// How many games before a rating is allowed onto the leaderboard.
///
/// A provisional rating can be four hundred points out after one lucky win, and
/// a leaderboard topped by somebody who has played once is not a leaderboard.
/// Glicko's deviation says the same thing more precisely, which is why the
/// filter uses it as well.
const RANKED_MINIMUM_GAMES: i32 = 5;

pub async fn leaderboard(
    pool: &PgPool,
    speed: &str,
    limit: i64,
) -> Result<Vec<LeaderboardEntry>, StoreError> {
    let rows: Vec<LeaderboardRow> = sqlx::query_as(
        "select row_number() over (order by r.rating desc, r.games_played desc) as rank, \
                u.id as user_id, u.public_id, u.display_name, \
                r.rating::int as rating, r.games_played \
         from ratings r join users u on u.id = r.user_id \
         where r.time_control = $1 and r.games_played >= $2 and r.deviation <= 110 \
         order by r.rating desc, r.games_played desc \
         limit $3",
    )
    .bind(speed)
    .bind(RANKED_MINIMUM_GAMES)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| LeaderboardEntry {
            rank: r.rank,
            user_id: r.user_id,
            public_id: r.public_id,
            display_name: r.display_name,
            rating: r.rating,
            games_played: r.games_played,
        })
        .collect())
}

/// Where one player stands in a pool, or None while they are still provisional.
pub async fn rank_of(pool: &PgPool, user_id: Uuid, speed: &str) -> Result<Option<i64>, StoreError> {
    let rank: Option<(i64,)> = sqlx::query_as(
        "select 1 + count(*) from ratings other \
         where other.time_control = $1 \
           and other.games_played >= $2 and other.deviation <= 110 \
           and other.rating > (select rating from ratings \
                               where user_id = $3 and time_control = $1 \
                                 and games_played >= $2 and deviation <= 110)",
    )
    .bind(speed)
    .bind(RANKED_MINIMUM_GAMES)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    // The subquery yields no row for a provisional player, which makes the
    // comparison null and the count zero -- indistinguishable from "first".
    // So the player's own eligibility is checked separately.
    let eligible: Option<(i32,)> = sqlx::query_as(
        "select games_played from ratings \
         where user_id = $1 and time_control = $2 \
           and games_played >= $3 and deviation <= 110",
    )
    .bind(user_id)
    .bind(speed)
    .bind(RANKED_MINIMUM_GAMES)
    .fetch_optional(pool)
    .await?;
    Ok(eligible.and(rank).map(|(r,)| r))
}

#[derive(sqlx::FromRow)]
struct LeaderboardRow {
    rank: i64,
    user_id: Uuid,
    public_id: String,
    display_name: String,
    rating: i32,
    games_played: i32,
}

// ---- push ----------------------------------------------------------------

/// Registers a device for push, or refreshes one already known.
///
/// FCM reissues tokens, and the same token can move between accounts when a
/// device is handed on. The primary key is the token for exactly that reason:
/// re-registering it simply moves it, rather than leaving the previous owner
/// receiving somebody else's notifications.
pub async fn register_push_token(
    pool: &PgPool,
    user_id: Uuid,
    token: &str,
    platform: &str,
) -> Result<(), StoreError> {
    sqlx::query(
        "insert into push_tokens (token, user_id, platform) values ($1,$2,$3) \
         on conflict (token) do update set \
             user_id = excluded.user_id, \
             platform = excluded.platform, \
             last_seen_at = now()",
    )
    .bind(token)
    .bind(user_id)
    .bind(platform)
    .execute(pool)
    .await?;
    Ok(())
}

/// Forgets a device. Called on sign-out, so a shared phone stops receiving
/// notifications for an account that is no longer on it.
pub async fn forget_push_token(pool: &PgPool, token: &str) -> Result<(), StoreError> {
    sqlx::query("delete from push_tokens where token = $1")
        .bind(token)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn push_tokens_for(pool: &PgPool, user_id: Uuid) -> Result<Vec<String>, StoreError> {
    let rows: Vec<(String,)> = sqlx::query_as("select token from push_tokens where user_id = $1")
        .bind(user_id)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|(t,)| t).collect())
}

// ---- display names --------------------------------------------------------

/// Chess-flavoured words, paired to make a name somebody can live with.
///
/// Every account used to be called "Player", which is worse than it sounds:
/// a leaderboard and a game history full of identical names is unreadable, and
/// it makes the account feel like a placeholder rather than yours. The public
/// id is what actually distinguishes people, so these do not need to be unique
/// — only distinct enough to be worth keeping.
const NAME_ADJECTIVES: [&str; 24] = [
    "Swift", "Quiet", "Bold", "Sharp", "Steady", "Clever", "Calm", "Bright", "Brave", "Keen",
    "Nimble", "Patient", "Rapid", "Silent", "Stubborn", "Sly", "Daring", "Deft", "Wily",
    "Fearless", "Gentle", "Iron", "Lucky", "Noble",
];

const NAME_NOUNS: [&str; 16] = [
    "Knight",
    "Bishop",
    "Rook",
    "Pawn",
    "Castle",
    "Gambit",
    "Opening",
    "Endgame",
    "Tempo",
    "Fork",
    "Pin",
    "Skewer",
    "Zugzwang",
    "Fianchetto",
    "Blitz",
    "Cadence",
];

/// A name for a brand-new account.
#[must_use]
pub fn generated_display_name(rng: &mut impl rand::Rng) -> String {
    let adjective = NAME_ADJECTIVES[rng.random_range(0..NAME_ADJECTIVES.len())];
    let noun = NAME_NOUNS[rng.random_range(0..NAME_NOUNS.len())];
    format!("{adjective} {noun}")
}

#[cfg(test)]
mod name_tests {
    use super::generated_display_name;

    #[test]
    fn a_new_account_is_not_called_player() {
        let mut rng = rand::rng();
        for _ in 0..50 {
            let name = generated_display_name(&mut rng);
            assert_ne!(name, "Player");
            assert!(name.contains(' '), "{name} should be two words");
            assert!(name.len() >= 7 && name.len() <= 24, "{name}");
        }
    }

    #[test]
    fn there_are_enough_of_them_to_be_worth_generating() {
        // Not unique, and not meant to be — the public id does that. But a
        // handful of names would be no better than one.
        let mut rng = rand::rng();
        let seen: std::collections::HashSet<String> =
            (0..400).map(|_| generated_display_name(&mut rng)).collect();
        assert!(seen.len() > 100, "only {} distinct names", seen.len());
    }
}

pub async fn rename_user(pool: &PgPool, id: Uuid, name: &str) -> Result<(), StoreError> {
    sqlx::query("update users set display_name = $2 where id = $1")
        .bind(id)
        .bind(name)
        .execute(pool)
        .await?;
    Ok(())
}

// ---- email identities ------------------------------------------------------

/// Normalises an address for storage and lookup.
///
/// Lower-cased and trimmed, and nothing else. Stripping dots or `+tags` is a
/// Gmail convention, not a rule, and applying it to every provider silently
/// merges addresses that really are different people.
#[must_use]
pub fn normalise_email(email: &str) -> String {
    email.trim().to_lowercase()
}

/// Whether an address looks like one at all.
///
/// Deliberately loose. The only real test of an address is sending to it, and
/// a strict regex here rejects valid addresses far more often than it catches
/// invalid ones.
#[must_use]
pub fn looks_like_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && email.len() <= 254
        && !email.chars().any(char::is_whitespace)
}

#[derive(Debug, thiserror::Error)]
pub enum EmailError {
    #[error("that email is already linked to another account")]
    Taken,
    #[error("database error: {0}")]
    Store(#[from] StoreError),
}

/// Attaches an email and password to an existing account.
///
/// The password is hashed with Argon2id and a fresh salt. The PHC string it
/// produces carries its own parameters, so raising the cost later does not
/// invalidate hashes made today.
pub async fn link_email(
    pool: &PgPool,
    user_id: Uuid,
    email: &str,
    password: &str,
) -> Result<(), EmailError> {
    use argon2::password_hash::{PasswordHasher, SaltString, rand_core::OsRng};

    let email = normalise_email(email);
    let salt = SaltString::generate(&mut OsRng);
    let hash = argon2::Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| StoreError::Corrupt(format!("hashing password: {e}")))?
        .to_string();

    let result = sqlx::query(
        "insert into identities (id, user_id, provider, subject, secret_hash) \
         values ($1, $2, 'email', $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(&email)
    .bind(&hash)
    .execute(pool)
    .await;

    match result {
        Ok(_) => Ok(()),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Err(EmailError::Taken),
        Err(e) => Err(EmailError::Store(e.into())),
    }
}

/// The account this email and password belong to, if the password is right.
///
/// Returns None for both "no such email" and "wrong password", deliberately:
/// telling them apart is an account-enumeration oracle, and the person typing
/// cannot act on the difference anyway.
pub async fn user_for_email(
    pool: &PgPool,
    email: &str,
    password: &str,
) -> Result<Option<User>, StoreError> {
    use argon2::password_hash::{PasswordHash, PasswordVerifier};

    let email = normalise_email(email);
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "select user_id, secret_hash from identities \
         where provider = 'email' and lower(subject) = $1 and secret_hash is not null",
    )
    .bind(&email)
    .fetch_optional(pool)
    .await?;

    let Some((user_id, stored)) = row else {
        // Hash anyway so a missing address does not answer faster than a wrong
        // password. The work is the point; the result is discarded.
        let _ = argon2::Argon2::default().verify_password(
            password.as_bytes(),
            &PasswordHash::new(DUMMY_HASH).expect("static hash parses"),
        );
        return Ok(None);
    };

    let Ok(parsed) = PasswordHash::new(&stored) else {
        return Err(StoreError::Corrupt("unreadable password hash".to_owned()));
    };
    if argon2::Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_err()
    {
        return Ok(None);
    }
    user(pool, user_id).await
}

/// A real Argon2id hash of a value nobody knows, so the no-such-account path
/// costs the same as the wrong-password one.
const DUMMY_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$\
                          c29tZXNhbHRzb21lc2FsdA$\
                          8bJ8bCTNJ0nWFYVWJ0z6MJz1lqZ1zJx1lqZ1zJx1lqY";

/// Which providers this account can be reached by, other than the device it
/// was made on.
pub async fn linked_providers(pool: &PgPool, user_id: Uuid) -> Result<Vec<String>, StoreError> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "select distinct provider from identities \
         where user_id = $1 and provider <> 'device' order by provider",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(p,)| p).collect())
}

#[cfg(test)]
mod email_tests {
    use super::{looks_like_email, normalise_email};

    #[test]
    fn normalising_only_lowercases_and_trims() {
        assert_eq!(normalise_email("  Vicky@Example.COM "), "vicky@example.com");
        // Dots and +tags are a Gmail convention, not a rule. Stripping them
        // everywhere silently merges addresses belonging to different people.
        assert_eq!(
            normalise_email("a.b+chess@example.com"),
            "a.b+chess@example.com"
        );
    }

    #[test]
    fn accepts_addresses_people_actually_have() {
        for good in [
            "vicky@example.com",
            "a.b+chess@sub.example.co.uk",
            "x@y.io",
            "vignesh_srinivasan@example.org",
        ] {
            assert!(looks_like_email(good), "{good} should be accepted");
        }
    }

    #[test]
    fn rejects_things_that_are_not_addresses() {
        for bad in [
            "",
            "vicky",
            "@example.com",
            "vicky@",
            "vicky@localhost",
            "vicky @example.com",
            "vicky@.com",
            "vicky@com.",
        ] {
            assert!(!looks_like_email(bad), "{bad} should be rejected");
        }
    }
}

#[cfg(test)]
mod dummy_hash_tests {
    use super::DUMMY_HASH;
    use argon2::password_hash::{PasswordHash, PasswordVerifier};

    #[test]
    fn the_timing_decoy_hash_actually_parses() {
        // It is behind an .expect() on the no-such-email path, so if it does
        // not parse the server panics for exactly the input an attacker would
        // send: an address that does not exist.
        let parsed = PasswordHash::new(DUMMY_HASH).expect("the decoy hash must parse");
        assert!(
            argon2::Argon2::default()
                .verify_password(b"anything at all", &parsed)
                .is_err(),
            "and must not match a password"
        );
    }
}

// ---- one history, both kinds ----------------------------------------------

/// A game somebody played, wherever it was played.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    pub id: Uuid,
    /// "online" | "computer" | "hot_seat"
    pub kind: String,
    pub opponent: String,
    /// From this player's point of view.
    pub outcome: String,
    pub termination: String,
    pub time_control: Option<String>,
    pub level: Option<i32>,
    pub rating_delta: Option<i32>,
    pub played_white: bool,
    pub ply_count: i32,
    pub moves: String,
    pub played_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct HistoryRow {
    id: Uuid,
    kind: String,
    opponent: String,
    outcome: String,
    termination: String,
    time_control: Option<String>,
    level: Option<i32>,
    rating_delta: Option<i32>,
    played_white: bool,
    ply_count: i32,
    moves: String,
    played_at: DateTime<Utc>,
}

/// Every game this player has, online and offline, newest first.
///
/// One query over both tables rather than two lists stitched together on the
/// client, because "newest first" across two sources is not something a client
/// can do without fetching all of both. The tables stay separate — see
/// migration 0004 for why — and only this view joins them.
pub async fn history(
    pool: &PgPool,
    user_id: Uuid,
    limit: i64,
) -> Result<Vec<HistoryEntry>, StoreError> {
    let rows: Vec<HistoryRow> = sqlx::query_as(
        "select g.id, \
                'online' as kind, \
                u.display_name as opponent, \
                case when g.result = 'draw' then 'draw' \
                     when (g.white_id = $1) = (g.result = 'white_wins') then 'win' \
                     else 'loss' end as outcome, \
                g.termination, \
                g.time_control as time_control, \
                null::int as level, \
                case when g.white_id = $1 then g.white_rating_after - g.white_rating_before \
                     else g.black_rating_after - g.black_rating_before end as rating_delta, \
                (g.white_id = $1) as played_white, \
                g.ply_count, g.moves, g.finished_at as played_at \
         from games g \
         join users u on u.id = case when g.white_id = $1 then g.black_id else g.white_id end \
         where g.white_id = $1 or g.black_id = $1 \
         \
         union all \
         \
         select l.id, \
                l.opponent as kind, \
                case when l.opponent = 'hot_seat' then 'Two players' \
                     else coalesce('Level ' || l.level, 'Computer') end as opponent, \
                l.outcome, l.termination, \
                null as time_control, \
                l.level, \
                null::int as rating_delta, \
                l.played_white, l.ply_count, l.moves, l.played_at \
         from local_games l where l.user_id = $1 \
         \
         order by played_at desc limit $2",
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| HistoryEntry {
            id: r.id,
            kind: r.kind,
            opponent: r.opponent,
            outcome: r.outcome,
            termination: r.termination,
            time_control: r.time_control,
            level: r.level,
            rating_delta: r.rating_delta,
            played_white: r.played_white,
            ply_count: r.ply_count,
            moves: r.moves,
            played_at: r.played_at,
        })
        .collect())
}

/// Win, draw and loss counts for games played away from the server.
///
/// Separate from `record_of` on purpose: an offline result is client-reported
/// and unrated, and adding it to the same total as an adjudicated one would
/// make the rated record unreadable. The profile shows both, labelled.
pub async fn offline_record(pool: &PgPool, user_id: Uuid) -> Result<(i64, i64, i64), StoreError> {
    let row: (i64, i64, i64) = sqlx::query_as(
        "select count(*) filter (where outcome = 'win'), \
                count(*) filter (where outcome = 'draw'), \
                count(*) filter (where outcome = 'loss') \
         from local_games where user_id = $1",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(row)
}

/// Records a deletion request made from the website, or returns the open one.
///
/// The uniqueness is the index's job, not a read-then-write here: two
/// submissions racing would both find nothing and both insert. `on conflict`
/// makes the second one lose, and losing is the correct outcome — the person
/// gets the id of the request that already exists, which is the request they
/// meant to make.
pub async fn record_deletion_request(
    pool: &PgPool,
    email: &str,
    account_ref: &str,
    reason: &str,
) -> Result<Uuid, StoreError> {
    let id = Uuid::new_v4();
    let inserted: Option<(Uuid,)> = sqlx::query_as(
        "insert into deletion_requests (id, email, account_ref, reason) \
         values ($1, $2, $3, $4) \
         on conflict (lower(email)) where status = 'pending' do nothing \
         returning id",
    )
    .bind(id)
    .bind(email)
    .bind(account_ref)
    .bind(reason)
    .fetch_optional(pool)
    .await?;

    if let Some((id,)) = inserted {
        return Ok(id);
    }

    // Lost the race, or there was already an open request. Either way the
    // answer is the one that exists.
    let existing: (Uuid,) = sqlx::query_as(
        "select id from deletion_requests \
         where lower(email) = lower($1) and status = 'pending'",
    )
    .bind(email)
    .fetch_one(pool)
    .await?;
    Ok(existing.0)
}

/// Deletes an account and everything reaching it.
///
/// One statement, because every table referencing `users` was declared to
/// cascade or to null — so the database performs the whole erasure atomically
/// and there is no list here to fall out of date as tables are added.
///
/// Returns whether a row was actually removed, so a caller can tell a deletion
/// from a repeat of one already done.
pub async fn delete_user(pool: &PgPool, user_id: Uuid) -> Result<bool, StoreError> {
    let done = sqlx::query("delete from users where id = $1")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// How long a deleted account can still be recovered by signing in.
pub const DELETION_GRACE: chrono::Duration = chrono::Duration::hours(24);

/// Marks an account for deletion and ends every session it has.
///
/// Revoking the refresh tokens is what makes this a deletion rather than a
/// flag: from this moment the account is unreachable on every device it was
/// signed in on, and the only way back is to prove it was yours by signing in
/// again. The row survives so that is still possible.
pub async fn request_deletion(pool: &PgPool, user_id: Uuid) -> Result<bool, StoreError> {
    let done = sqlx::query(
        "update users set deletion_requested_at = now() \
         where id = $1 and deletion_requested_at is null",
    )
    .bind(user_id)
    .execute(pool)
    .await?;

    // Unconditionally, not only when the update changed something: asking
    // twice must still end up with no live sessions.
    sqlx::query("delete from refresh_tokens where user_id = $1")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// When the account asked to be deleted, while it waits out the grace
/// period; None for an account that did not ask, or no longer exists.
pub async fn deletion_requested_at(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<Option<DateTime<Utc>>, StoreError> {
    let row: Option<(Option<DateTime<Utc>>,)> =
        sqlx::query_as("select deletion_requested_at from users where id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|(at,)| at))
}

/// Cancels a pending deletion. Returns true if there was one to cancel.
///
/// Called from `issue_session`, so signing in is what restores the account —
/// there is no second thing to find and no support conversation to have.
pub async fn cancel_deletion(pool: &PgPool, user_id: Uuid) -> Result<bool, StoreError> {
    let done = sqlx::query(
        "update users set deletion_requested_at = null \
         where id = $1 and deletion_requested_at is not null",
    )
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Erases every account whose grace period has run out.
///
/// The half of the promise that is easy to forget to write: without this the
/// accounts are marked and kept for ever, which is the one outcome a deletion
/// feature must not have. Returns how many went.
pub async fn purge_expired_deletions(pool: &PgPool) -> Result<u64, StoreError> {
    let done = sqlx::query(
        "delete from users \
         where deletion_requested_at is not null \
           and deletion_requested_at < now() - $1::interval",
    )
    .bind(DELETION_GRACE)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}
