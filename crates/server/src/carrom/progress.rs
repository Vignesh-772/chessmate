//! Progression's records and grants: levels, the 7-day calendar, the free
//! chest, missions, the Journey, the career, badges and ranked play.
//!
//! Every rule and amount is carrom-core's (`progression`, `career`,
//! `challenge`). This module keeps the record and moves the money, nothing
//! more: when a number looks wrong, the fix is in carrom-core's tables.
//!
//! A change runs in one transaction that first locks the player's `progress`
//! row, so one player's requests run one at a time, and every grant is a
//! ledger entry keyed by what it is for (`levelup:{user}:{L}`,
//! `stage:{user}:{id}:star{n}`, ...: api.md's keys with the account between
//! the kind and the rest, as `daily:{user}:{day}` always was). A request run
//! twice, or twice at once, therefore pays once.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use carrom_core::career::{self, Career, CareerProgress, EventKind};
use carrom_core::challenge::{self, Stage};
use carrom_core::progression::{self, GameKind, GameXpInput, Reward};
use carrom_core::wire::{EndReason, Grant, GrantReward, RatingChange};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::hub::{FinishedMatch, MatchKind, SeatStats};
use crate::rating::{self, Outcome, Rating};
use crate::store::StoreError;

/// Why something was granted: the grant's `source`, and its ledger reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    LevelUp,
    Daily,
    FreeChest,
    Stage,
    Checkpoint,
    StarRoad,
    Mission,
    Match,
    Career,
    Division,
    Badge,
    Welcome,
}

impl Source {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Source::LevelUp => "level_up",
            Source::Daily => "daily",
            Source::FreeChest => "free_chest",
            Source::Stage => "stage",
            Source::Checkpoint => "checkpoint",
            Source::StarRoad => "star_road",
            Source::Mission => "mission",
            Source::Match => "match",
            Source::Career => "career",
            Source::Division => "division",
            Source::Badge => "badge",
            Source::Welcome => "welcome",
        }
    }

    /// The first part of the ledger key, as api.md spells it.
    const fn key(self) -> &'static str {
        match self {
            Source::LevelUp => "levelup",
            Source::FreeChest => "chest",
            other => other.as_str(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProgressError {
    #[error("already claimed")]
    AlreadyClaimed,
    #[error("no free chest is waiting")]
    NothingBanked,
    #[error("that is not one of today's missions")]
    NoSuchMission,
    #[error("that mission is not complete yet")]
    NotComplete,
    #[error("that stage has no checkpoint")]
    NotACheckpoint,
    #[error("clear the stage first")]
    NotCleared,
    #[error("there is no such career event")]
    NoSuchEvent,
    #[error("that event is not open yet")]
    Locked { needs: String },
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<sqlx::Error> for ProgressError {
    fn from(error: sqlx::Error) -> Self {
        ProgressError::Store(StoreError::Database(error))
    }
}

/// What a request granted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Done {
    pub grants: Vec<Grant>,
    /// Coins or room cards moved, so the player's other sockets should hear.
    pub money_moved: bool,
}

/// The counters api.md's `Progress.counters` shows. Badge progress is worked
/// out from these on the phone, which is why they keep api.md's names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Counters {
    pub games: i64,
    pub wins: i64,
    pub online_games: i64,
    pub online_wins: i64,
    pub online_streak: i64,
    pub best_streak: i64,
    pub pieces: i64,
    pub queens: i64,
    pub cushion_pots: i64,
    pub multi_pots: i64,
    pub clean_sweeps: i64,
}

type CounterOf = fn(&Counters) -> i64;

/// The fewest own coins a multi-pot keeps on one strike (the hub's
/// `SeatStats::multi_pots`, an offline report's `multi_pots`).
const MULTI_POT_COINS: i64 = 2;

/// The badge events that are counters, and the counter each one reads. A
/// badge whose event is not here is earned where that event is seen (the
/// career, the Journey, ranked divisions, levels).
const COUNTED_EVENTS: [(&str, CounterOf); 7] = [
    ("online.games", |c| c.online_games),
    ("online.wins", |c| c.online_wins),
    // The best run ever, not the current one, so a badge added to the table
    // later is still earned by whoever already did it.
    ("online.streak", |c| c.best_streak),
    ("queens", |c| c.queens),
    // A multi_pot badge's target counts coins on one strike ("pocket two of
    // your coins with one strike"), not multi-pot strikes, as the phone's
    // badge progress reads it. The counter says only that a strike kept at
    // least two.
    ("multi_pot", |c| {
        if c.multi_pots > 0 { MULTI_POT_COINS } else { 0 }
    }),
    ("cushion_pots", |c| c.cushion_pots),
    ("clean_sweep", |c| c.clean_sweeps),
];

#[derive(Debug, Clone, sqlx::FromRow)]
struct Row {
    xp_total: i64,
    daily_claims: i32,
    last_claim_day: Option<NaiveDate>,
    chest_banked: i32,
    chest_next_at: DateTime<Utc>,
    chest_opened: i32,
    first_win_day: Option<NaiveDate>,
    computer_xp_day: Option<NaiveDate>,
    computer_xp_today: i64,
    #[sqlx(flatten)]
    counters: Counters,
}

/// The columns `Row` reads, as a literal so queries stay `'static`.
macro_rules! row_columns {
    () => {
        "xp_total, daily_claims, last_claim_day, chest_banked, chest_next_at, chest_opened, \
         first_win_day, computer_xp_day, computer_xp_today, games, wins, online_games, \
         online_wins, online_streak, best_streak, pieces, queens, cushion_pots, multi_pots, \
         clean_sweeps"
    };
}

/// The UTC day number carrom-core picks missions by: days since 1970-01-01.
#[must_use]
pub fn day_number(day: NaiveDate) -> i64 {
    (day - NaiveDate::from_ymd_opt(1970, 1, 1).expect("the epoch is a date")).num_days()
}

fn midnight(day: NaiveDate) -> DateTime<Utc> {
    day.and_hms_opt(0, 0, 0).expect("midnight exists").and_utc()
}

fn chest_cooldown() -> Duration {
    Duration::hours(i64::from(progression::table().free_chest.cooldown_hours))
}

fn chest_max() -> i32 {
    i32::try_from(progression::table().free_chest.max_banked).unwrap_or(i32::MAX)
}

/// The free chest's bank at `now`, with the chests that have arrived since it
/// was last written added. While the bank is full its clock is stopped: the
/// next chest is a full cooldown after one is opened, not after it filled.
fn accrue(banked: i32, next_at: DateTime<Utc>, now: DateTime<Utc>) -> (i32, DateTime<Utc>) {
    let max = chest_max();
    let cooldown = chest_cooldown();
    if banked >= max || now < next_at {
        return (banked, next_at);
    }
    if cooldown <= Duration::zero() {
        return (max, now);
    }
    let arrived = (now - next_at).num_seconds() / cooldown.num_seconds() + 1;
    let added = arrived.min(i64::from(max - banked));
    let added = i32::try_from(added).unwrap_or(max - banked);
    (banked + added, next_at + cooldown * added)
}

/// Makes the player's row if it is missing. A new player starts with one
/// chest banked, so the first visit has something to open, and with the
/// claims they made under the old flat daily bonus counted as days of the
/// loop.
async fn ensure_row(
    conn: &mut PgConnection,
    user: Uuid,
    now: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into progress (user_id, chest_banked, chest_next_at, daily_claims, last_claim_day) \
         select $1, $2, $3, count(*)::int, max(day) from daily_claims where user_id = $1 \
         on conflict (user_id) do nothing",
    )
    .bind(user)
    .bind(chest_max().min(1))
    .bind(now + chest_cooldown())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// One player's progress inside a transaction, locked. Changes collect here
/// and are written back by [`Player::finish`].
struct Player {
    user: Uuid,
    row: Row,
    xp_at_lock: i64,
    badges: BTreeSet<String>,
    grants: Vec<Grant>,
    money_moved: bool,
    now: DateTime<Utc>,
}

impl Player {
    async fn lock(
        conn: &mut PgConnection,
        user: Uuid,
        now: DateTime<Utc>,
    ) -> Result<Self, sqlx::Error> {
        ensure_row(conn, user, now).await?;
        let row: Row = sqlx::query_as(concat!(
            "select ",
            row_columns!(),
            " from progress where user_id = $1 for update"
        ))
        .bind(user)
        .fetch_one(&mut *conn)
        .await?;
        let badges: Vec<(String,)> =
            sqlx::query_as("select badge_id from player_badges where user_id = $1")
                .bind(user)
                .fetch_all(&mut *conn)
                .await?;
        Ok(Self {
            user,
            xp_at_lock: row.xp_total,
            row,
            badges: badges.into_iter().map(|(id,)| id).collect(),
            grants: Vec::new(),
            money_moved: false,
            now,
        })
    }

    fn today(&self) -> NaiveDate {
        self.now.date_naive()
    }

    /// Pays `reward` once under the key `{source}:{user}:{what}`. False when
    /// that key was paid before, or there is nothing to pay.
    async fn grant(
        &mut self,
        conn: &mut PgConnection,
        source: Source,
        what: &str,
        title: String,
        reward: &Reward,
    ) -> Result<bool, sqlx::Error> {
        let shown = GrantReward {
            coins: reward.coins,
            room_cards: reward.room_cards,
            xp: reward.xp,
            items: reward.items.clone(),
        };
        self.grant_showing(conn, source, what, title, reward, shown)
            .await
    }

    /// As [`Player::grant`], showing the player `shown` rather than what this
    /// entry pays: a match's grant shows the win coins its own ledger entry
    /// paid.
    async fn grant_showing(
        &mut self,
        conn: &mut PgConnection,
        source: Source,
        what: &str,
        title: String,
        reward: &Reward,
        shown: GrantReward,
    ) -> Result<bool, sqlx::Error> {
        if reward.is_empty() && shown == GrantReward::default() {
            return Ok(false);
        }
        let key = format!("{}:{}:{what}", source.key(), self.user);
        let posted = sqlx::query(
            "insert into ledger (user_id, delta_coins, delta_room_cards, delta_xp, items, reason, ref, idempotency_key) \
             values ($1, $2, $3, $4, $5, $6, $7, $8) on conflict (idempotency_key) do nothing",
        )
        .bind(self.user)
        .bind(reward.coins)
        .bind(reward.room_cards)
        .bind(reward.xp)
        .bind(&reward.items)
        .bind(source.as_str())
        .bind(what)
        .bind(&key)
        .execute(&mut *conn)
        .await?;
        if posted.rows_affected() == 0 {
            return Ok(false);
        }
        self.row.xp_total = self.row.xp_total.saturating_add(reward.xp);
        if reward.coins != 0 || reward.room_cards != 0 {
            self.money_moved = true;
        }
        if !reward.items.is_empty() {
            sqlx::query(
                "insert into inventory (user_id, item_id, source) \
                 select $1, item, $3 from unnest($2::text[]) as item on conflict do nothing",
            )
            .bind(self.user)
            .bind(&reward.items)
            .bind(source.as_str())
            .execute(&mut *conn)
            .await?;
        }
        let mut earned = Vec::new();
        for badge in &reward.badges {
            if self.record_badge(conn, badge).await? {
                earned.push(badge.clone());
            }
        }
        // A reward's own badge rides on its grant, as a championship's does;
        // a second one would be celebrated on its own.
        let mut earned = earned.into_iter();
        self.grants.push(Grant {
            source: source.as_str().to_owned(),
            title,
            reward: shown,
            badge: earned.next(),
        });
        for badge in earned {
            self.push_badge_grant(&badge);
        }
        Ok(true)
    }

    /// Records a badge once, under the ledger key `badge:{user}:{id}`.
    async fn record_badge(
        &mut self,
        conn: &mut PgConnection,
        id: &str,
    ) -> Result<bool, sqlx::Error> {
        if self.badges.contains(id) {
            return Ok(false);
        }
        self.badges.insert(id.to_owned());
        let key = format!("{}:{}:{id}", Source::Badge.key(), self.user);
        let posted = sqlx::query(
            "insert into ledger (user_id, reason, ref, idempotency_key) values ($1, 'badge', $2, $3) \
             on conflict (idempotency_key) do nothing",
        )
        .bind(self.user)
        .bind(id)
        .bind(&key)
        .execute(&mut *conn)
        .await?;
        if posted.rows_affected() == 0 {
            return Ok(false);
        }
        sqlx::query(
            "insert into player_badges (user_id, badge_id, earned_at) values ($1, $2, $3) \
             on conflict do nothing",
        )
        .bind(self.user)
        .bind(id)
        .bind(self.now)
        .execute(&mut *conn)
        .await?;
        Ok(true)
    }

    /// Earns a badge, with a grant of its own to celebrate.
    async fn badge(&mut self, conn: &mut PgConnection, id: &str) -> Result<(), sqlx::Error> {
        if self.record_badge(conn, id).await? {
            self.push_badge_grant(id);
        }
        Ok(())
    }

    fn push_badge_grant(&mut self, id: &str) {
        let title = progression::table()
            .badge(id)
            .map_or_else(|| id.to_owned(), |b| b.name.clone());
        self.grants.push(Grant {
            source: Source::Badge.as_str().to_owned(),
            title,
            reward: GrantReward::default(),
            badge: Some(id.to_owned()),
        });
    }

    /// Every counted badge of `event` that `count` has reached.
    async fn reach(
        &mut self,
        conn: &mut PgConnection,
        event: &str,
        count: i64,
    ) -> Result<(), sqlx::Error> {
        for badge in progression::table().badges_reached(event, count) {
            self.badge(conn, &badge.id).await?;
        }
        Ok(())
    }

    /// Moves today's missions that count `metric` on by `amount`, up to
    /// their targets. Offline reports count on the day they arrive.
    async fn advance(
        &mut self,
        conn: &mut PgConnection,
        metric: &str,
        amount: i64,
    ) -> Result<(), sqlx::Error> {
        if amount <= 0 {
            return Ok(());
        }
        let day = i32::try_from(day_number(self.today())).unwrap_or(i32::MAX);
        for mission in progression::table().missions_for_day(i64::from(day)) {
            if mission.metric != metric {
                continue;
            }
            let target = i32::try_from(mission.target).unwrap_or(i32::MAX);
            let step = i32::try_from(amount.min(i64::from(target))).unwrap_or(target);
            sqlx::query(
                "insert into mission_progress (user_id, day, mission_id, progress) values ($1, $2, $3, $4) \
                 on conflict (user_id, day, mission_id) \
                 do update set progress = least(mission_progress.progress + excluded.progress, $5)",
            )
            .bind(self.user)
            .bind(day)
            .bind(&mission.id)
            .bind(step)
            .bind(target)
            .execute(&mut *conn)
            .await?;
        }
        Ok(())
    }

    /// Applies what follows from everything changed so far — counter
    /// badges, level-ups and level badges — and writes the row back.
    async fn finish(mut self, conn: &mut PgConnection) -> Result<Done, sqlx::Error> {
        let table = progression::table();
        let counters = self.row.counters;
        for (event, value) in COUNTED_EVENTS {
            self.reach(conn, event, value(&counters)).await?;
        }

        let mut reached = table.level_for_total_xp(self.xp_at_lock).level;
        loop {
            let level = table.level_for_total_xp(self.row.xp_total).level;
            if level <= reached {
                break;
            }
            for l in reached + 1..=level {
                self.grant(
                    conn,
                    Source::LevelUp,
                    &l.to_string(),
                    format!("Level {l}!"),
                    &table.level_reward(l),
                )
                .await?;
            }
            reached = level;
        }
        self.reach(conn, "level", i64::from(reached)).await?;

        let r = &self.row;
        let c = &r.counters;
        sqlx::query(
            "update progress set xp_total = $2, daily_claims = $3, last_claim_day = $4, \
                 chest_banked = $5, chest_next_at = $6, chest_opened = $7, first_win_day = $8, \
                 computer_xp_day = $9, computer_xp_today = $10, games = $11, wins = $12, \
                 online_games = $13, online_wins = $14, online_streak = $15, best_streak = $16, \
                 pieces = $17, queens = $18, cushion_pots = $19, multi_pots = $20, \
                 clean_sweeps = $21, updated_at = now() \
             where user_id = $1",
        )
        .bind(self.user)
        .bind(r.xp_total)
        .bind(r.daily_claims)
        .bind(r.last_claim_day)
        .bind(r.chest_banked)
        .bind(r.chest_next_at)
        .bind(r.chest_opened)
        .bind(r.first_win_day)
        .bind(r.computer_xp_day)
        .bind(r.computer_xp_today)
        .bind(c.games)
        .bind(c.wins)
        .bind(c.online_games)
        .bind(c.online_wins)
        .bind(c.online_streak)
        .bind(c.best_streak)
        .bind(c.pieces)
        .bind(c.queens)
        .bind(c.cushion_pots)
        .bind(c.multi_pots)
        .bind(c.clean_sweeps)
        .execute(&mut *conn)
        .await?;
        Ok(Done {
            grants: self.grants,
            money_moved: self.money_moved,
        })
    }
}

// ---- reading ------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LevelView {
    pub level: u32,
    pub xp_total: i64,
    pub xp_into_level: i64,
    pub xp_for_next: i64,
    pub rank: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DailyView {
    pub claims: i32,
    pub claimable: bool,
    /// When the next claim opens: today's midnight if it is open now.
    pub next_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChestView {
    pub banked: i32,
    pub max_banked: i32,
    /// When the next chest arrives. With the bank full the clock is stopped,
    /// and this is when one would arrive if a chest were opened now.
    pub next_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissionView {
    pub id: String,
    pub progress: i32,
    pub target: u32,
    pub claimed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MissionsView {
    pub day: i64,
    pub list: Vec<MissionView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JourneyView {
    pub stars: BTreeMap<String, i16>,
    pub checkpoints: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrophyView {
    pub event_id: String,
    pub won_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CareerView {
    /// Every event won, in ladder order.
    pub won: Vec<String>,
    /// Tournament titles and championships, in the order they were won.
    pub trophies: Vec<TrophyView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RankedView {
    pub rating: i64,
    pub rd: i64,
    pub games: i32,
    pub division: String,
    /// Fewer games than the table's `placement_games`.
    pub provisional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BadgeView {
    pub id: String,
    pub earned_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CountersView {
    #[serde(flatten)]
    pub counters: Counters,
    pub computer_xp_today: i64,
}

/// api.md's `Progress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub level: LevelView,
    pub daily: DailyView,
    pub free_chest: ChestView,
    pub missions: MissionsView,
    pub journey: JourneyView,
    pub career: CareerView,
    pub ranked: RankedView,
    pub badges: Vec<BadgeView>,
    pub counters: CountersView,
}

/// A player's progress as of `now`.
pub async fn snapshot(
    pool: &PgPool,
    user: Uuid,
    now: DateTime<Utc>,
) -> Result<Progress, StoreError> {
    let table = progression::table();
    let mut conn = pool.acquire().await?;
    ensure_row(&mut conn, user, now).await?;
    let row: Row = sqlx::query_as(concat!(
        "select ",
        row_columns!(),
        " from progress where user_id = $1"
    ))
    .bind(user)
    .fetch_one(&mut *conn)
    .await?;
    let today = now.date_naive();

    let at = table.level_for_total_xp(row.xp_total);
    let level = LevelView {
        level: at.level,
        xp_total: row.xp_total,
        xp_into_level: at.xp_into_level,
        xp_for_next: at.xp_for_next,
        rank: table.rank_for(at.level).name.clone(),
    };

    let claimable = row.last_claim_day.is_none_or(|d| d < today);
    let daily = DailyView {
        claims: row.daily_claims,
        claimable,
        next_at: if claimable {
            midnight(today)
        } else {
            midnight(today) + Duration::days(1)
        },
    };

    let (banked, next_at) = accrue(row.chest_banked, row.chest_next_at, now);
    let free_chest = ChestView {
        banked,
        max_banked: chest_max(),
        next_at: if banked >= chest_max() {
            now + chest_cooldown()
        } else {
            next_at
        },
    };

    let day = day_number(today);
    let moved: Vec<(String, i32, bool)> = sqlx::query_as(
        "select mission_id, progress, claimed_at is not null from mission_progress \
         where user_id = $1 and day = $2",
    )
    .bind(user)
    .bind(i32::try_from(day).unwrap_or(i32::MAX))
    .fetch_all(&mut *conn)
    .await?;
    let missions = MissionsView {
        day,
        list: table
            .missions_for_day(day)
            .into_iter()
            .map(|m| {
                let (progress, claimed) = moved
                    .iter()
                    .find(|(id, _, _)| *id == m.id)
                    .map_or((0, false), |(_, p, c)| (*p, *c));
                MissionView {
                    id: m.id.clone(),
                    progress,
                    target: m.target,
                    claimed,
                }
            })
            .collect(),
    };

    let stars: Vec<(String, i16)> =
        sqlx::query_as("select stage_id, stars from journey_stars where user_id = $1")
            .bind(user)
            .fetch_all(&mut *conn)
            .await?;
    let checkpoints: Vec<(String,)> = sqlx::query_as(
        "select stage_id from journey_checkpoints where user_id = $1 order by claimed_at, stage_id",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    let journey = JourneyView {
        stars: stars.into_iter().collect(),
        checkpoints: checkpoints.into_iter().map(|(id,)| id).collect(),
    };

    let wins: Vec<(String, DateTime<Utc>)> = sqlx::query_as(
        "select event_id, won_at from career_wins where user_id = $1 order by won_at, event_id",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    let ladder = career::career();
    let career = CareerView {
        won: ladder
            .all_events()
            .filter(|e| wins.iter().any(|(id, _)| *id == e.id))
            .map(|e| e.id.clone())
            .collect(),
        trophies: wins
            .iter()
            .filter(|(id, _)| {
                ladder.event(id).is_some_and(|e| {
                    matches!(e.kind, EventKind::Tournament | EventKind::Championship)
                })
            })
            .map(|(id, at)| TrophyView {
                event_id: id.clone(),
                won_at: *at,
            })
            .collect(),
    };

    let standing: Option<(f64, f64, i32, String)> =
        sqlx::query_as("select rating, rd, games, division from ranked where user_id = $1")
            .bind(user)
            .fetch_optional(&mut *conn)
            .await?;
    let start = start_rating();
    let (rating, rd, games, division) = standing.unwrap_or_else(|| {
        (
            start.rating,
            start.deviation,
            0,
            table.division_for(start.rating.round() as i64).id.clone(),
        )
    });
    let ranked = RankedView {
        rating: rating.round() as i64,
        rd: rd.round() as i64,
        games,
        division,
        provisional: u32::try_from(games).unwrap_or(0) < table.placement_games,
    };

    let badges: Vec<(String, DateTime<Utc>)> = sqlx::query_as(
        "select badge_id, earned_at from player_badges where user_id = $1 order by earned_at, badge_id",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;

    Ok(Progress {
        level,
        daily,
        free_chest,
        missions,
        journey,
        career,
        ranked,
        badges: badges
            .into_iter()
            .map(|(id, earned_at)| BadgeView { id, earned_at })
            .collect(),
        counters: CountersView {
            counters: row.counters,
            computer_xp_today: if row.computer_xp_day == Some(today) {
                row.computer_xp_today
            } else {
                0
            },
        },
    })
}

// ---- the daily calendar, the chest and missions -----------------------------

/// The 7-day loop: one claim per UTC day, the next day's reward each time,
/// never reset by a missed day.
/// Welcomes the account once (ledger key `welcome:{user}:joined`) with
/// `coins` and `room_cards`: the config's `economy.welcome_coins` and
/// `room_cards.welcome` (the owner's rule of 3 October 2026: 500 and 10). An
/// account made before the welcome existed gets it the next time it asks for
/// its progress. Returns the grant to celebrate, if this call paid it.
pub async fn welcome(
    pool: &PgPool,
    user: Uuid,
    coins: i64,
    room_cards: i64,
    now: DateTime<Utc>,
) -> Result<Done, ProgressError> {
    let mut tx = pool.begin().await?;
    let mut player = Player::lock(&mut tx, user, now).await?;
    // One welcome per device (device binding): a second account on a phone
    // that was already welcomed gets none, so reinstalling farms nothing.
    let (welcomed_elsewhere,): (bool,) = sqlx::query_as(
        "select exists (select 1 from devices d1 join devices d2 \
            on d2.fingerprint = d1.fingerprint and d2.user_id <> d1.user_id \
          join ledger l on l.idempotency_key = 'welcome:' || d2.user_id::text || ':joined' \
          where d1.user_id = $1)",
    )
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if welcomed_elsewhere {
        let done = player.finish(&mut tx).await?;
        tx.commit().await?;
        return Ok(done);
    }
    let reward = Reward {
        coins,
        room_cards,
        ..Reward::default()
    };
    player
        .grant(
            &mut tx,
            Source::Welcome,
            "joined",
            "Welcome to Carrom Guys!".to_string(),
            &reward,
        )
        .await?;
    let done = player.finish(&mut tx).await?;
    tx.commit().await?;
    Ok(done)
}

pub async fn claim_daily(
    pool: &PgPool,
    user: Uuid,
    now: DateTime<Utc>,
) -> Result<(Done, Reward), ProgressError> {
    let table = progression::table();
    let mut tx = pool.begin().await?;
    let mut player = Player::lock(&mut tx, user, now).await?;
    // The day's row is the once-a-day rule, as it was for the flat bonus, so
    // a claim by an old build and one by a new build still make one a day.
    let claimed = sqlx::query(
        "insert into daily_claims (user_id, day, claimed_at) values ($1, $2, $3) on conflict do nothing",
    )
    .bind(user)
    .bind(player.today())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if claimed.rows_affected() == 0 {
        return Err(ProgressError::AlreadyClaimed);
    }
    let n = player.row.daily_claims;
    let reward = table.daily_reward(i64::from(n)).clone();
    let day_of_loop = i64::from(n).rem_euclid(table.daily.len() as i64) + 1;
    player
        .grant(
            &mut tx,
            Source::Daily,
            &(i64::from(n) + 1).to_string(),
            format!("Day {day_of_loop} reward"),
            &reward,
        )
        .await?;
    player.row.daily_claims = n.saturating_add(1);
    player.row.last_claim_day = Some(player.today());
    let done = player.finish(&mut tx).await?;
    tx.commit().await?;
    Ok((done, reward))
}

/// Opens one banked free chest.
pub async fn open_chest(
    pool: &PgPool,
    user: Uuid,
    now: DateTime<Utc>,
) -> Result<Done, ProgressError> {
    let table = progression::table();
    let mut tx = pool.begin().await?;
    let mut player = Player::lock(&mut tx, user, now).await?;
    let (banked, next_at) = accrue(player.row.chest_banked, player.row.chest_next_at, now);
    if banked <= 0 {
        return Err(ProgressError::NothingBanked);
    }
    player.row.chest_next_at = if banked >= chest_max() {
        now + chest_cooldown()
    } else {
        next_at
    };
    player.row.chest_banked = banked - 1;
    player.row.chest_opened = player.row.chest_opened.saturating_add(1);
    let n = player.row.chest_opened.to_string();
    player
        .grant(
            &mut tx,
            Source::FreeChest,
            &n,
            "Free chest".to_owned(),
            &table.free_chest.contents,
        )
        .await?;
    let done = player.finish(&mut tx).await?;
    tx.commit().await?;
    Ok(done)
}

/// Pays one of today's missions, once it is complete.
pub async fn claim_mission(
    pool: &PgPool,
    user: Uuid,
    id: &str,
    now: DateTime<Utc>,
) -> Result<Done, ProgressError> {
    let table = progression::table();
    let day = day_number(now.date_naive());
    let mission = table
        .missions_for_day(day)
        .into_iter()
        .find(|m| m.id == id)
        .ok_or(ProgressError::NoSuchMission)?;
    let day = i32::try_from(day).unwrap_or(i32::MAX);
    let mut tx = pool.begin().await?;
    let mut player = Player::lock(&mut tx, user, now).await?;
    let found: Option<(i32, bool)> = sqlx::query_as(
        "select progress, claimed_at is not null from mission_progress \
         where user_id = $1 and day = $2 and mission_id = $3",
    )
    .bind(user)
    .bind(day)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let (progress, claimed) = found.unwrap_or((0, false));
    if claimed {
        return Err(ProgressError::AlreadyClaimed);
    }
    if u32::try_from(progress).unwrap_or(0) < mission.target {
        return Err(ProgressError::NotComplete);
    }
    sqlx::query(
        "update mission_progress set claimed_at = $4 where user_id = $1 and day = $2 and mission_id = $3",
    )
    .bind(user)
    .bind(day)
    .bind(id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let reward = table.mission_reward(id).unwrap_or_default();
    player
        .grant(
            &mut tx,
            Source::Mission,
            &format!("{day}:{id}"),
            mission.text.clone(),
            &reward,
        )
        .await?;
    let done = player.finish(&mut tx).await?;
    tx.commit().await?;
    Ok(done)
}

// ---- the Journey ------------------------------------------------------------

/// Records `stars` for a stage the server has just replayed, and pays every
/// star tier not held before, the Star Road steps the new total reaches and
/// a perfect chapter's badge.
pub async fn record_stage(
    pool: &PgPool,
    user: Uuid,
    stage: &Stage,
    stars: u8,
    now: DateTime<Utc>,
) -> Result<Done, ProgressError> {
    let table = progression::table();
    let mut tx = pool.begin().await?;
    let mut player = Player::lock(&mut tx, user, now).await?;
    let held: Option<(i16,)> =
        sqlx::query_as("select stars from journey_stars where user_id = $1 and stage_id = $2")
            .bind(user)
            .bind(&stage.id)
            .fetch_optional(&mut *tx)
            .await?;
    let before = held.map_or(0, |(s,)| s);
    let stars = i16::from(stars.min(3));
    if stars > before {
        sqlx::query(
            "insert into journey_stars (user_id, stage_id, stars, updated_at) values ($1, $2, $3, $4) \
             on conflict (user_id, stage_id) \
             do update set stars = greatest(journey_stars.stars, excluded.stars), updated_at = excluded.updated_at",
        )
        .bind(user)
        .bind(&stage.id)
        .bind(stars)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        for n in before + 1..=stars {
            let title = if n == 1 {
                format!("Stage {} cleared", stage.id)
            } else {
                format!("Stage {}: {n} stars", stage.id)
            };
            player
                .grant(
                    &mut tx,
                    Source::Stage,
                    &format!("{}:star{n}", stage.id),
                    title,
                    &table.stage_star_reward(n as u32),
                )
                .await?;
        }

        let every: Vec<(String, i16)> =
            sqlx::query_as("select stage_id, stars from journey_stars where user_id = $1")
                .bind(user)
                .fetch_all(&mut *tx)
                .await?;
        let total: i64 = every.iter().map(|(_, s)| i64::from(*s)).sum();
        let gained = i64::from(stars - before);
        let steps = |stars: i64| table.star_road_steps(u32::try_from(stars).unwrap_or(u32::MAX));
        for step in steps(total - gained) + 1..=steps(total) {
            player
                .grant(
                    &mut tx,
                    Source::StarRoad,
                    &step.to_string(),
                    format!("Star Road {step}"),
                    &table.star_road_reward(step),
                )
                .await?;
        }
        player.advance(&mut tx, "stars", gained).await?;

        let perfect = challenge::journey()
            .chapters
            .iter()
            .filter(|c| {
                c.stages
                    .iter()
                    .all(|s| every.iter().any(|(id, n)| *id == s.id && *n >= 3))
            })
            .count();
        player
            .reach(&mut tx, "journey.perfect_chapter", perfect as i64)
            .await?;
    }
    let done = player.finish(&mut tx).await?;
    tx.commit().await?;
    Ok(done)
}

/// Pays a cleared stage's checkpoint, once.
pub async fn claim_checkpoint(
    pool: &PgPool,
    user: Uuid,
    stage_id: &str,
    now: DateTime<Utc>,
) -> Result<Done, ProgressError> {
    let table = progression::table();
    let (chapter, number) = challenge::journey()
        .chapters
        .iter()
        .find_map(|c| {
            c.stages
                .iter()
                .position(|s| s.id == stage_id)
                .map(|i| (c, i as u32 + 1))
        })
        .ok_or(ProgressError::NotACheckpoint)?;
    let checkpoint = table
        .checkpoint_reward(number)
        .ok_or(ProgressError::NotACheckpoint)?;
    let mut tx = pool.begin().await?;
    let mut player = Player::lock(&mut tx, user, now).await?;
    let cleared: Option<(i16,)> =
        sqlx::query_as("select stars from journey_stars where user_id = $1 and stage_id = $2")
            .bind(user)
            .bind(stage_id)
            .fetch_optional(&mut *tx)
            .await?;
    if cleared.is_none_or(|(s,)| s < 1) {
        return Err(ProgressError::NotCleared);
    }
    let claimed = sqlx::query(
        "insert into journey_checkpoints (user_id, stage_id, claimed_at) values ($1, $2, $3) \
         on conflict do nothing",
    )
    .bind(user)
    .bind(stage_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if claimed.rows_affected() == 0 {
        return Err(ProgressError::AlreadyClaimed);
    }
    let mut reward = checkpoint.reward.clone();
    let title = if checkpoint.chapter_board {
        if !reward.items.contains(&chapter.board) {
            reward.items.push(chapter.board.clone());
        }
        format!("Chapter {} complete", chapter.number)
    } else {
        format!("Checkpoint {stage_id}")
    };
    player
        .grant(&mut tx, Source::Checkpoint, stage_id, title, &reward)
        .await?;
    let done = player.finish(&mut tx).await?;
    tx.commit().await?;
    Ok(done)
}

// ---- offline reports --------------------------------------------------------

/// The most a report may claim of each count (api.md).
pub const MAX_PIECES: u32 = 19;
pub const MAX_QUEENS: u32 = 1;
pub const MAX_SHOTS: u32 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfflineKind {
    Computer,
    PassAndPlay,
}

/// A game played on the phone, as reported. Build it with
/// [`OfflineGame::clamped`], which holds every count to what one game can
/// hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfflineGame {
    pub kind: OfflineKind,
    pub won: bool,
    pub pieces: u32,
    pub queens: u32,
    pub cushion_pots: u32,
    pub multi_pots: u32,
    pub clean_sweep: bool,
    pub shots: u32,
    /// Whether the player fouled at all. Unknown counts as fouled: a clean
    /// win is a mission, and an old build's silence must not complete it.
    pub fouled: Option<bool>,
}

impl OfflineGame {
    /// Clamps each count to one game's worth: api.md's limits on pieces,
    /// queens and shots, cushion pots to the pieces, a multi-pot to at least
    /// two pieces each, and a clean sweep to a won game.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn clamped(
        kind: OfflineKind,
        won: bool,
        pieces: i64,
        queens: i64,
        cushion_pots: i64,
        multi_pots: i64,
        clean_sweep: bool,
        shots: i64,
        fouled: Option<bool>,
    ) -> Self {
        let clamp = |n: i64, max: u32| u32::try_from(n.clamp(0, i64::from(max))).unwrap_or(0);
        let pieces = clamp(pieces, MAX_PIECES);
        Self {
            kind,
            won,
            pieces,
            queens: clamp(queens, MAX_QUEENS),
            cushion_pots: clamp(cushion_pots, pieces),
            multi_pots: clamp(multi_pots, pieces / 2),
            clean_sweep: clean_sweep && won,
            shots: clamp(shots, MAX_SHOTS),
            fouled,
        }
    }
}

/// The answer to an offline report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reported {
    Fresh(Done),
    /// This `local_id` was processed before; these were its grants, and
    /// nothing was paid this time.
    Replayed(Vec<Grant>),
}

/// Takes a report's `local_id`, or finds it already taken. Called after the
/// player's row is locked, so a duplicate sent at the same moment waits for
/// the first to commit and then reads its answer.
async fn take_report(
    conn: &mut PgConnection,
    user: Uuid,
    kind: &str,
    local_id: &str,
) -> Result<Option<Vec<Grant>>, ProgressError> {
    let taken = sqlx::query(
        "insert into progress_reports (user_id, kind, local_id) values ($1, $2, $3) on conflict do nothing",
    )
    .bind(user)
    .bind(kind)
    .bind(local_id)
    .execute(&mut *conn)
    .await?;
    if taken.rows_affected() == 1 {
        return Ok(None);
    }
    let (grants,): (Option<serde_json::Value>,) = sqlx::query_as(
        "select grants from progress_reports where user_id = $1 and kind = $2 and local_id = $3",
    )
    .bind(user)
    .bind(kind)
    .bind(local_id)
    .fetch_one(&mut *conn)
    .await?;
    let grants = grants
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| StoreError::Corrupt(format!("progress_reports.grants: {e}")))?
        .unwrap_or_default();
    Ok(Some(grants))
}

async fn answer_report(
    conn: &mut PgConnection,
    user: Uuid,
    kind: &str,
    local_id: &str,
    grants: &[Grant],
) -> Result<(), ProgressError> {
    let json = serde_json::to_value(grants)
        .map_err(|e| StoreError::Corrupt(format!("grants do not serialise: {e}")))?;
    sqlx::query(
        "update progress_reports set grants = $4 where user_id = $1 and kind = $2 and local_id = $3",
    )
    .bind(user)
    .bind(kind)
    .bind(local_id)
    .bind(json)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Applies a game played on the phone: XP within the day's computer cap,
/// the counters and today's missions.
///
/// Pass and play is recorded and pays nothing, counters included: nothing in
/// it can be told apart from one person playing both sides, and every
/// counter feeds a badge or a mission.
pub async fn report_game(
    pool: &PgPool,
    user: Uuid,
    local_id: &str,
    game: &OfflineGame,
    now: DateTime<Utc>,
) -> Result<Reported, ProgressError> {
    let table = progression::table();
    let mut tx = pool.begin().await?;
    let mut player = Player::lock(&mut tx, user, now).await?;
    if let Some(first) = take_report(&mut tx, user, "game", local_id).await? {
        tx.commit().await?;
        return Ok(Reported::Replayed(first));
    }
    if game.kind == OfflineKind::PassAndPlay {
        answer_report(&mut tx, user, "game", local_id, &[]).await?;
        tx.commit().await?;
        return Ok(Reported::Fresh(Done::default()));
    }

    let today = player.today();
    let earned_today = if player.row.computer_xp_day == Some(today) {
        player.row.computer_xp_today
    } else {
        0
    };
    let xp = table.game_xp(&GameXpInput {
        kind: GameKind::Computer,
        won: game.won,
        own_pieces: game.pieces,
        queens: game.queens,
        shots: game.shots,
        first_win_today: false,
        computer_xp_today: earned_today,
    });
    player.row.computer_xp_day = Some(today);
    player.row.computer_xp_today = earned_today.saturating_add(xp.total);
    player
        .grant(
            &mut tx,
            Source::Match,
            &format!("report:{local_id}"),
            if game.won { "Victory!" } else { "Good game" }.to_owned(),
            &Reward {
                xp: xp.total,
                ..Reward::default()
            },
        )
        .await?;

    let won = i64::from(game.won);
    let c = &mut player.row.counters;
    c.games += 1;
    c.wins += won;
    c.pieces += i64::from(game.pieces);
    c.queens += i64::from(game.queens);
    c.cushion_pots += i64::from(game.cushion_pots);
    c.multi_pots += i64::from(game.multi_pots);
    c.clean_sweeps += i64::from(game.clean_sweep);
    player.advance(&mut tx, "games", 1).await?;
    player.advance(&mut tx, "wins", won).await?;
    player
        .advance(&mut tx, "pieces", i64::from(game.pieces))
        .await?;
    player
        .advance(&mut tx, "queens", i64::from(game.queens))
        .await?;
    player
        .advance(
            &mut tx,
            "clean_wins",
            i64::from(game.won && game.fouled == Some(false)),
        )
        .await?;

    let done = player.finish(&mut tx).await?;
    answer_report(&mut tx, user, "game", local_id, &done.grants).await?;
    tx.commit().await?;
    Ok(Reported::Fresh(done))
}

// ---- the career -------------------------------------------------------------

/// What must be won before `event_id` opens, for `409 locked {needs}`:
/// "5 district titles" for a championship, otherwise the id of the event
/// to win first.
fn needs(c: &Career, event_id: &str, p: &CareerProgress) -> String {
    for (i, tier) in c.tiers.iter().enumerate() {
        let position = tier.events.iter().position(|e| e.id == event_id);
        let championship = tier.championship.as_ref().is_some_and(|e| e.id == event_id);
        if position.is_none() && !championship {
            continue;
        }
        if i > 0 && !c.is_tier_unlocked(&tier.id, p) {
            let previous = &c.tiers[i - 1];
            return match (&previous.promote_on, &previous.championship) {
                (Some(id), _) => id.clone(),
                (None, Some(ch)) => ch.id.clone(),
                (None, None) => previous.id.clone(),
            };
        }
        if championship {
            return format!("{} {} titles", tier.titles_needed, tier.id);
        }
        if let Some(k) = position.filter(|&k| k > 0) {
            return tier.events[k - 1].id.clone();
        }
    }
    String::new()
}

/// The career's badge events, read from the won set: `career.{tier}` for a
/// tier that promotes on a match (the Street boss), `career.champion.{tier}`
/// for a tier's championship, and `career.titles` for titles in total.
async fn career_badges(
    player: &mut Player,
    conn: &mut PgConnection,
    c: &Career,
    p: &CareerProgress,
) -> Result<(), sqlx::Error> {
    for tier in &c.tiers {
        if tier.promote_on.is_some() {
            let done = i64::from(c.is_tier_completed(&tier.id, p));
            player
                .reach(conn, &format!("career.{}", tier.id), done)
                .await?;
        }
        if let Some(ch) = &tier.championship {
            let done = i64::from(p.won.contains(&ch.id));
            player
                .reach(conn, &format!("career.champion.{}", tier.id), done)
                .await?;
        }
    }
    player
        .reach(conn, "career.titles", i64::from(c.total_titles(p)))
        .await
}

/// A career event won on the phone. Trust-based, but bounded: the unlock
/// order is checked against the server's own won set, and each event pays
/// once.
pub async fn career_result(
    pool: &PgPool,
    user: Uuid,
    local_id: &str,
    event_id: &str,
    now: DateTime<Utc>,
) -> Result<Reported, ProgressError> {
    let ladder = career::career();
    let event = ladder.event(event_id).ok_or(ProgressError::NoSuchEvent)?;
    let mut tx = pool.begin().await?;
    let mut player = Player::lock(&mut tx, user, now).await?;
    if let Some(first) = take_report(&mut tx, user, "career", local_id).await? {
        tx.commit().await?;
        return Ok(Reported::Replayed(first));
    }
    let won: Vec<(String,)> = sqlx::query_as("select event_id from career_wins where user_id = $1")
        .bind(user)
        .fetch_all(&mut *tx)
        .await?;
    let mut progress = CareerProgress {
        won: won.into_iter().map(|(id,)| id).collect(),
    };
    if progress.won.contains(event_id) {
        answer_report(&mut tx, user, "career", local_id, &[]).await?;
        tx.commit().await?;
        return Ok(Reported::Fresh(Done::default()));
    }
    // Refused before anything is written: the transaction rolls back, the
    // local_id stays free, and the same report succeeds once it is open.
    let reward =
        ladder
            .record_win(event_id, &mut progress)
            .ok_or_else(|| ProgressError::Locked {
                needs: needs(ladder, event_id, &progress),
            })?;
    sqlx::query("insert into career_wins (user_id, event_id, won_at) values ($1, $2, $3)")
        .bind(user)
        .bind(event_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    let title = match event.kind {
        EventKind::Match => format!("{} won", event.name),
        EventKind::Tournament => format!("{} title", event.name),
        EventKind::Championship => event.name.clone(),
    };
    player
        .grant(&mut tx, Source::Career, event_id, title, &reward)
        .await?;
    career_badges(&mut player, &mut tx, ladder, &progress).await?;
    let done = player.finish(&mut tx).await?;
    answer_report(&mut tx, user, "career", local_id, &done.grants).await?;
    tx.commit().await?;
    Ok(Reported::Fresh(done))
}

// ---- online matches ---------------------------------------------------------

/// What one player took from a finished online match, for their game_over.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settled {
    /// Win coins, for game_over's `rewards`; `None` for a player who did
    /// not win.
    pub win_coins: Option<i64>,
    pub rating: Option<RatingChange>,
    pub grants: Vec<Grant>,
    pub money_moved: bool,
}

/// Where every ranked player starts: the table's start rating, with chess's
/// fully provisional deviation and volatility.
fn start_rating() -> Rating {
    Rating {
        rating: progression::table().start_rating as f64,
        ..Rating::default()
    }
}

/// Each seat's rated games in a match: one against every seat on another
/// side whose result differs from its own, or a draw with a co-winner. Two
/// losers of a four-way Freestyle game learned nothing about each other.
fn rated_games(m: &FinishedMatch, before: &[Rating]) -> Vec<Vec<(Rating, Outcome)>> {
    let won: Vec<bool> = m.players.iter().map(|u| m.winners.contains(u)).collect();
    (0..m.players.len())
        .map(|i| {
            (0..m.players.len())
                .filter(|&j| m.sides.get(j) != m.sides.get(i))
                .filter_map(|j| {
                    let outcome = match (won[i], won[j]) {
                        (true, false) => Outcome::Win,
                        (false, true) => Outcome::Loss,
                        (true, true) => Outcome::Draw,
                        (false, false) => return None,
                    };
                    Some((before[j], outcome))
                })
                .collect()
        })
        .collect()
}

/// Whether a seat quit: it left the game (resigned, was abandoned or timed
/// out) before taking `online_min_shots` strikes. A seat still at the table
/// when the game ended did not quit, however few strikes it took: the board
/// was decided before its turns came round.
fn quit(stats: &SeatStats) -> bool {
    stats.left && stats.shots < progression::table().xp.online_min_shots
}

/// Whether a match counts for no one: it ended by a forfeit and every loser
/// had quit, so nobody ever played the winners. The quit rule alone stops
/// the quitter earning; this stops the winners earning from them. Without
/// it, a second account that resigns at once paid its owner XP, counters,
/// badges, win coins and rating without limit.
#[must_use]
pub fn is_void(m: &FinishedMatch) -> bool {
    m.reason != EndReason::Finished
        && m.players
            .iter()
            .zip(&m.stats)
            .filter(|(user, _)| !m.winners.contains(user))
            .all(|(_, stats)| quit(stats))
}

/// Settles a finished online match for every player in it, in one
/// transaction: XP by `game_xp`, the counters, today's missions, the online
/// badges, the Glicko-2 rating and any division reached.
///
/// Only quick match pays ([`MatchKind::pays`]). A friendly room's match is
/// only marked settled: no XP, levels, counters, missions, badges, first-win
/// bonus, streak or rating, and the caller pays it no win coins. Two phones
/// in one room could otherwise farm all of it, as one phone could in pass and
/// play. The room's own scoreboard is the hub's and still counts it.
///
/// A quit ([`quit`]) earns and counts nothing, and ends the streak; it still
/// costs its rating. A void match ([`is_void`]) gives its winners nothing at
/// all, not even rating, and the caller pays it no win coins.
///
/// Each (match, player) settles once (`match_results`), so a second call
/// pays nothing. `win_coins` is what `award_win` paid each winner.
pub async fn settle_match(
    pool: &PgPool,
    m: &FinishedMatch,
    win_coins: &HashMap<Uuid, i64>,
    now: DateTime<Utc>,
) -> Result<HashMap<Uuid, Settled>, StoreError> {
    let table = progression::table();
    let ranked = m.kind == MatchKind::Quick;
    let mut tx = pool.begin().await?;

    // Rows are locked in one order, whoever calls, so two settlements that
    // share a player cannot each hold what the other waits for.
    let mut order: Vec<usize> = (0..m.players.len()).collect();
    order.sort_by_key(|&i| m.players[i]);
    order.dedup_by_key(|i| m.players[*i]);
    if !m.kind.pays() {
        // The rows alone mark it settled: a late game_over reads an empty
        // result from them, and a second call still pays nothing. Nobody's
        // progress is touched, so nobody's is locked.
        let fresh = claim_results(&mut tx, m, &order, ranked, now).await?;
        tx.commit().await?;
        return Ok(fresh
            .into_iter()
            .map(|i| (m.players[i], Settled::default()))
            .collect());
    }
    let mut players: HashMap<usize, Player> = HashMap::new();
    for &i in &order {
        players.insert(i, Player::lock(&mut tx, m.players[i], now).await?);
    }
    let fresh = claim_results(&mut tx, m, &order, ranked, now).await?;

    let mut before = vec![start_rating(); m.players.len()];
    let mut games = vec![0i32; m.players.len()];
    if ranked {
        let rows: Vec<(Uuid, f64, f64, f64, i32)> = sqlx::query_as(
            "select user_id, rating, rd, volatility, games from ranked \
             where user_id = any($1) order by user_id for update",
        )
        .bind(&m.players)
        .fetch_all(&mut *tx)
        .await?;
        for (user, rating, deviation, volatility, played) in rows {
            for (i, _) in m.players.iter().enumerate().filter(|(_, u)| **u == user) {
                before[i] = Rating {
                    rating,
                    deviation,
                    volatility,
                };
                games[i] = played;
            }
        }
    }
    let rated = rated_games(m, &before);
    let void = is_void(m);

    let today = now.date_naive();
    let mut settled = HashMap::new();
    for i in 0..m.players.len() {
        if !fresh.contains(&i) {
            continue;
        }
        let Some(mut player) = players.remove(&i) else {
            continue;
        };
        let user = m.players[i];
        let stats = m.stats.get(i).copied().unwrap_or_default();
        let won = m.winners.contains(&user);
        let coins = won.then(|| win_coins.get(&user).copied().unwrap_or(0));
        // In a void match every loser quit, so this is everyone in it.
        let counted = !void && !quit(&stats);

        if !counted {
            if !won {
                player.row.counters.online_streak = 0;
            }
        } else {
            let first_win_today = won && player.row.first_win_day != Some(today);
            let xp = table.game_xp(&GameXpInput {
                kind: GameKind::Online,
                won,
                own_pieces: stats.own_pieces,
                queens: stats.queens,
                shots: stats.shots,
                first_win_today,
                computer_xp_today: 0,
            });
            if xp.first_win > 0 {
                player.row.first_win_day = Some(today);
            }
            player
                .grant_showing(
                    &mut tx,
                    Source::Match,
                    &m.match_id.to_string(),
                    if won { "Victory!" } else { "Good game" }.to_owned(),
                    &Reward {
                        xp: xp.total,
                        ..Reward::default()
                    },
                    GrantReward {
                        coins: coins.unwrap_or(0),
                        xp: xp.total,
                        ..GrantReward::default()
                    },
                )
                .await?;

            let side = m.sides.get(i);
            let conceded: u32 = (0..m.players.len())
                .filter(|&j| m.sides.get(j) != side)
                .map(|j| m.stats.get(j).map_or(0, |s| s.own_pieces))
                .sum();
            let clean_sweep = won && m.reason == EndReason::Finished && conceded == 0;
            let c = &mut player.row.counters;
            c.games += 1;
            c.wins += i64::from(won);
            c.online_games += 1;
            c.online_wins += i64::from(won);
            c.online_streak = if won { c.online_streak + 1 } else { 0 };
            c.best_streak = c.best_streak.max(c.online_streak);
            c.pieces += i64::from(stats.own_pieces);
            c.queens += i64::from(stats.queens);
            c.multi_pots += i64::from(stats.multi_pots);
            c.clean_sweeps += i64::from(clean_sweep);
            player.advance(&mut tx, "games", 1).await?;
            player.advance(&mut tx, "wins", i64::from(won)).await?;
            player
                .advance(&mut tx, "pieces", i64::from(stats.own_pieces))
                .await?;
            player
                .advance(&mut tx, "queens", i64::from(stats.queens))
                .await?;
            player
                .advance(&mut tx, "online_wins", i64::from(won))
                .await?;
            player
                .advance(&mut tx, "clean_wins", i64::from(won && stats.fouls == 0))
                .await?;
        }

        let mut rating = None;
        // A quit is still a rated loss, so leaving early dodges nothing; the
        // winner of a void match gains nothing from it.
        if ranked && !(void && won) && !rated[i].is_empty() {
            let after = rating::update(before[i], &rated[i]);
            let shown = after.rating.round() as i64;
            let division = table.division_for(shown);
            sqlx::query(
                "insert into ranked (user_id, rating, rd, volatility, games, division, updated_at) \
                 values ($1, $2, $3, $4, $5, $6, $7) \
                 on conflict (user_id) do update set rating = excluded.rating, rd = excluded.rd, \
                     volatility = excluded.volatility, games = excluded.games, \
                     division = excluded.division, updated_at = excluded.updated_at",
            )
            .bind(user)
            .bind(after.rating)
            .bind(after.deviation)
            .bind(after.volatility)
            .bind(games[i].saturating_add(1))
            .bind(&division.id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            // Every division at or below the new rating pays its reward once:
            // a jump from Bronze to Gold has passed Silver, as its badge says.
            for d in table.divisions.iter().filter(|d| d.from <= shown) {
                if let Some(reward) = table.division_reward(&d.id) {
                    player
                        .grant(
                            &mut tx,
                            Source::Division,
                            &d.id,
                            format!("{} division", d.name),
                            reward,
                        )
                        .await?;
                }
            }
            for badge in table.division_badges_reached(shown) {
                player.badge(&mut tx, &badge.id).await?;
            }
            let clamp = |r: f64| r.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
            rating = Some(RatingChange {
                before: clamp(before[i].rating),
                after: clamp(after.rating),
                division: division.id.clone(),
            });
        }

        let done = player.finish(&mut tx).await?;
        let grants_json = serde_json::to_value(&done.grants)
            .map_err(|e| StoreError::Corrupt(format!("grants do not serialise: {e}")))?;
        let rating_json = rating
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|e| StoreError::Corrupt(format!("rating does not serialise: {e}")))?;
        sqlx::query(
            "update match_results set rating = $3, grants = $4, win_coins = $5 \
             where match_id = $1 and user_id = $2",
        )
        .bind(m.match_id)
        .bind(user)
        .bind(rating_json)
        .bind(grants_json)
        .bind(coins)
        .execute(&mut *tx)
        .await?;
        settled.insert(
            user,
            Settled {
                win_coins: coins,
                rating,
                grants: done.grants,
                money_moved: done.money_moved,
            },
        );
    }
    tx.commit().await?;
    Ok(settled)
}

/// Takes each seat's `match_results` row for this match, in `order`. The
/// seats whose row was already there settled before and are left out, which
/// is what makes a second settlement pay nothing.
async fn claim_results(
    tx: &mut PgConnection,
    m: &FinishedMatch,
    order: &[usize],
    ranked: bool,
    now: DateTime<Utc>,
) -> Result<BTreeSet<usize>, sqlx::Error> {
    let mut fresh = BTreeSet::new();
    for &i in order {
        let taken = sqlx::query(
            "insert into match_results (match_id, user_id, ranked, grants, created_at) \
             values ($1, $2, $3, '[]', $4) on conflict do nothing",
        )
        .bind(m.match_id)
        .bind(m.players[i])
        .bind(ranked)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        if taken.rows_affected() == 1 {
            fresh.insert(i);
        }
    }
    Ok(fresh)
}

/// What a player took from a match settled earlier, for a game_over
/// delivered late.
pub async fn match_result(
    pool: &PgPool,
    match_id: Uuid,
    user: Uuid,
) -> Result<Option<Settled>, StoreError> {
    let row: Option<(Option<serde_json::Value>, serde_json::Value, Option<i64>)> = sqlx::query_as(
        "select rating, grants, win_coins from match_results where match_id = $1 and user_id = $2",
    )
    .bind(match_id)
    .bind(user)
    .fetch_optional(pool)
    .await?;
    let Some((rating, grants, win_coins)) = row else {
        return Ok(None);
    };
    let corrupt = |e: serde_json::Error| StoreError::Corrupt(format!("match_results: {e}"));
    Ok(Some(Settled {
        win_coins,
        rating: rating
            .map(serde_json::from_value)
            .transpose()
            .map_err(corrupt)?,
        grants: serde_json::from_value(grants).map_err(corrupt)?,
        money_moved: false,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(h: i64) -> DateTime<Utc> {
        midnight(NaiveDate::from_ymd_opt(2026, 10, 3).unwrap()) + Duration::hours(h)
    }

    #[test]
    fn a_chest_arrives_every_cooldown_until_the_bank_is_full() {
        let cooldown = chest_cooldown().num_hours();
        assert_eq!(
            accrue(0, at(cooldown), at(cooldown - 1)),
            (0, at(cooldown)),
            "nothing before the clock runs out"
        );
        assert_eq!(
            accrue(0, at(cooldown), at(cooldown)),
            (1, at(2 * cooldown)),
            "one exactly on time, and the clock runs on"
        );
        let (banked, _) = accrue(0, at(cooldown), at(100 * cooldown));
        assert_eq!(
            banked,
            chest_max(),
            "a long absence fills the bank, no more"
        );
    }

    #[test]
    fn a_full_bank_stops_the_chest_clock() {
        let max = chest_max();
        assert_eq!(
            accrue(max, at(0), at(50)),
            (max, at(0)),
            "a full bank accrues nothing however long it waits"
        );
    }

    #[test]
    fn day_numbers_count_from_the_epoch() {
        assert_eq!(day_number(NaiveDate::from_ymd_opt(1970, 1, 1).unwrap()), 0);
        assert_eq!(
            day_number(NaiveDate::from_ymd_opt(2025, 10, 2).unwrap()),
            20_363,
            "api.md's example day"
        );
    }

    fn finished(players: usize, winners: &[usize], sides: Vec<u8>) -> FinishedMatch {
        let ids: Vec<Uuid> = (0..players)
            .map(|i| Uuid::from_u128(i as u128 + 1))
            .collect();
        FinishedMatch {
            match_id: Uuid::nil(),
            mode: carrom_core::Mode::Classic,
            winners: winners.iter().map(|&i| ids[i]).collect(),
            players: ids,
            reason: EndReason::Finished,
            kind: MatchKind::Quick,
            room_id: None,
            shots: 10,
            final_hash: String::new(),
            started_at_ms: 0,
            sides,
            stats: vec![super::super::hub::SeatStats::default(); players],
        }
    }

    /// A match that ended for `reason`, each seat with its strikes and
    /// whether it left early.
    fn ended(winners: &[usize], reason: EndReason, seats: &[(u32, bool)]) -> FinishedMatch {
        let mut m = finished(seats.len(), winners, (0..seats.len() as u8).collect());
        m.reason = reason;
        m.stats = seats
            .iter()
            .map(|&(shots, left)| SeatStats {
                shots,
                left,
                ..SeatStats::default()
            })
            .collect();
        m
    }

    #[test]
    fn a_win_handed_over_by_a_quit_counts_for_no_one() {
        for (reason, loser) in [
            (EndReason::Resigned, (0, true)),
            (EndReason::Abandoned, (1, true)),
            (EndReason::TimedOut, (2, true)),
        ] {
            assert!(
                is_void(&ended(&[0], reason, &[(1, false), loser])),
                "{reason:?} after {} strikes: no one played the winner",
                loser.0
            );
        }
    }

    #[test]
    fn a_loser_who_stayed_for_three_strikes_did_not_quit() {
        let m = ended(&[0], EndReason::Resigned, &[(2, false), (3, true)]);
        assert!(
            !quit(&m.stats[1]),
            "three strikes is a game, then a resignation"
        );
        assert!(!is_void(&m), "so the winner earns from it");
    }

    #[test]
    fn a_short_loss_decided_on_the_board_is_not_a_quit() {
        let m = ended(&[0], EndReason::Finished, &[(9, false), (1, false)]);
        assert!(
            !quit(&m.stats[1]),
            "the loser never left: the board was cleared before their third turn"
        );
        assert!(
            !is_void(&m),
            "and a game decided on the board always counts"
        );
    }

    #[test]
    fn a_quit_beside_a_real_opponent_does_not_void_the_win() {
        let m = ended(
            &[0],
            EndReason::Resigned,
            &[(6, false), (0, true), (5, true), (0, true)],
        );
        assert!(quit(&m.stats[1]) && quit(&m.stats[3]), "two seats quit");
        assert!(
            !is_void(&m),
            "but seat 2 played five strikes against the winner before resigning"
        );
        let all_quit = ended(
            &[0],
            EndReason::Resigned,
            &[(6, false), (0, true), (2, true), (0, true)],
        );
        assert!(is_void(&all_quit), "three quits make no game");
    }

    #[test]
    fn partners_are_not_rated_against_each_other() {
        let m = finished(4, &[0, 2], vec![0, 1, 0, 1]);
        let games = rated_games(&m, &[start_rating(); 4]);
        let outcomes: Vec<Vec<Outcome>> = games
            .iter()
            .map(|g| g.iter().map(|(_, o)| *o).collect())
            .collect();
        assert_eq!(
            outcomes,
            vec![
                vec![Outcome::Win, Outcome::Win],
                vec![Outcome::Loss, Outcome::Loss],
                vec![Outcome::Win, Outcome::Win],
                vec![Outcome::Loss, Outcome::Loss],
            ],
            "each player meets only the other team"
        );
    }

    #[test]
    fn two_freestyle_losers_learn_nothing_about_each_other() {
        let m = finished(3, &[0], vec![0, 1, 2]);
        let games = rated_games(&m, &[start_rating(); 3]);
        assert_eq!(
            games[1].len(),
            1,
            "a loser is rated only against the winner"
        );
        assert_eq!(games[0].len(), 2, "the winner beat both");
    }

    #[test]
    fn a_report_is_clamped_to_one_games_worth() {
        let g = OfflineGame::clamped(
            OfflineKind::Computer,
            false,
            500,
            7,
            40,
            40,
            true,
            100_000,
            None,
        );
        assert_eq!(
            (g.pieces, g.queens, g.shots),
            (MAX_PIECES, MAX_QUEENS, MAX_SHOTS),
            "api.md's limits"
        );
        assert_eq!(
            g.cushion_pots, MAX_PIECES,
            "no more cushion pots than pieces"
        );
        assert_eq!(g.multi_pots, MAX_PIECES / 2, "a multi-pot takes two pieces");
        assert!(!g.clean_sweep, "a lost game is never a clean sweep");
        let negative =
            OfflineGame::clamped(OfflineKind::Computer, true, -5, -1, -1, -1, false, -9, None);
        assert_eq!(
            (negative.pieces, negative.queens, negative.shots),
            (0, 0, 0)
        );
    }

    #[test]
    fn a_locked_championship_needs_its_titles_and_a_locked_tier_its_promotion() {
        let c = career::career();
        let street: BTreeSet<String> = (1..=6).map(|k| format!("street-{k}")).collect();
        let p = CareerProgress { won: street };
        assert_eq!(needs(c, "district-champ", &p), "5 district titles");
        assert_eq!(
            needs(c, "d1", &CareerProgress::default()),
            "street-6",
            "District opens when the Street boss falls"
        );
        assert_eq!(needs(c, "street-3", &CareerProgress::default()), "street-2");
    }
}
