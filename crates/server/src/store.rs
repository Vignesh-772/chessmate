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
