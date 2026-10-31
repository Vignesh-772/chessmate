//! Queries for carrom's own tables: money, cosmetics, rooms, matches,
//! purchases and ad rewards.
//!
//! Every balance change is a ledger insert (see migration 0002): the wallet is
//! moved by a trigger, overdrafts are refused by the wallet's CHECKs, and a
//! replayed idempotency key inserts nothing. Nothing here reads a balance and
//! then writes one.

use carrom_core::wire::RoomKind;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::catalog::{self, Grants, Item, Slot};
use super::config::{Economy, RoomCards};
use crate::store::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Wallet {
    pub coins: i64,
    pub room_cards: i64,
    /// When the next free credit of room cards arrives; absent while the
    /// refill is not running.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_card_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LedgerLine {
    pub delta_coins: i64,
    pub delta_room_cards: i64,
    pub reason: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum EconomyError {
    #[error("not enough coins or room cards")]
    Insufficient,
    #[error("that item is already owned")]
    AlreadyOwned,
    #[error("that item is not owned")]
    NotOwned,
    #[error("that order was granted to another account")]
    OrderOwnedByOther,
    #[error("the daily cap has been reached")]
    CapReached,
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<sqlx::Error> for EconomyError {
    fn from(error: sqlx::Error) -> Self {
        EconomyError::Store(StoreError::Database(error))
    }
}

/// One ledger entry to make.
pub struct Entry<'a> {
    pub user: Uuid,
    pub coins: i64,
    pub room_cards: i64,
    pub reason: &'a str,
    pub reference: Option<&'a str>,
    pub key: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Posted {
    Applied,
    /// The key was already used; nothing moved.
    Replayed,
}

/// Makes one ledger entry, and with it the balance change.
async fn post(conn: &mut PgConnection, entry: &Entry<'_>) -> Result<Posted, EconomyError> {
    let done = sqlx::query(
        "insert into ledger (user_id, delta_coins, delta_room_cards, reason, ref, idempotency_key) \
         values ($1, $2, $3, $4, $5, $6) on conflict (idempotency_key) do nothing",
    )
    .bind(entry.user)
    .bind(entry.coins)
    .bind(entry.room_cards)
    .bind(entry.reason)
    .bind(entry.reference)
    .bind(entry.key)
    .execute(&mut *conn)
    .await
    .map_err(|e| match &e {
        // check_violation on the wallet: the entry would take a balance below
        // zero. The whole statement failed, entry included.
        sqlx::Error::Database(db)
            if db.code().as_deref() == Some("23514")
                && db.constraint().is_some_and(|c| c.starts_with("wallets_")) =>
        {
            EconomyError::Insufficient
        }
        _ => EconomyError::from(e),
    })?;
    Ok(if done.rows_affected() == 1 {
        Posted::Applied
    } else {
        Posted::Replayed
    })
}

/// Gives a new account its wallet and its starter cosmetics, equipped.
///
/// Idempotent, so it is safe on every sign-in rather than only the first: an
/// account made before a starter item existed picks it up next time.
pub async fn ensure_account(pool: &PgPool, user: Uuid) -> Result<(), StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("insert into wallets (user_id) values ($1) on conflict do nothing")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    let slots: Vec<&str> = Slot::ALL.iter().map(|s| s.as_str()).collect();
    let items: Vec<&str> = Slot::ALL.iter().map(|&s| catalog::starter(s).id).collect();
    sqlx::query(
        "insert into inventory (user_id, item_id, source) \
         select $1, item, 'starter' from unnest($2::text[]) as item \
         on conflict do nothing",
    )
    .bind(user)
    .bind(&items)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "insert into equipped (user_id, slot, item_id) \
         select $1, slot, item from unnest($2::text[], $3::text[]) as t(slot, item) \
         on conflict do nothing",
    )
    .bind(user)
    .bind(&slots)
    .bind(&items)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Coins or room cards moved by hand from the admin dashboard (ledger reason
/// `admin`). Negative amounts take back; a balance never goes below zero.
pub async fn admin_grant(
    pool: &PgPool,
    user: Uuid,
    coins: i64,
    room_cards: i64,
    key: &str,
    note: &str,
) -> Result<Posted, EconomyError> {
    let mut conn = pool.acquire().await.map_err(StoreError::from)?;
    post(
        &mut conn,
        &Entry {
            user,
            coins,
            room_cards,
            reason: "admin",
            reference: Some(note),
            key,
        },
    )
    .await
}

/// Records that this account signed in on this device. An unrecognisable
/// fingerprint is ignored rather than refused: binding never blocks sign-in.
pub async fn record_device(pool: &PgPool, user: Uuid, fingerprint: &str) -> Result<(), StoreError> {
    let valid = fingerprint.len() == 64
        && fingerprint
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !valid {
        return Ok(());
    }
    sqlx::query(
        "insert into devices (fingerprint, user_id) values ($1, $2) \
         on conflict (fingerprint, user_id) do update set last_seen = now()",
    )
    .bind(fingerprint)
    .bind(user)
    .execute(pool)
    .await?;
    Ok(())
}

/// Other accounts that have signed in on any of this account's devices.
pub async fn device_siblings(pool: &PgPool, user: Uuid) -> Result<Vec<Uuid>, StoreError> {
    let rows: Vec<(Uuid,)> = sqlx::query_as(
        "select distinct d2.user_id from devices d1 join devices d2 \
           on d2.fingerprint = d1.fingerprint and d2.user_id <> d1.user_id \
         where d1.user_id = $1",
    )
    .bind(user)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

// ---- room-card refill ------------------------------------------------------

/// What the refill owes a player holding `cards` whose clock started at
/// `clock`: the cards to credit, and the clock afterwards (`None` = stopped).
///
/// The clock runs only while the player holds fewer than `refill_when_below`
/// and fewer than `refill_to` (below the first there is nothing owed, at the
/// second nothing left to give). Every `refill_minutes` from its start credits
/// `refill_step`, never past `refill_to`. Cards above that were bought,
/// rewarded or welcomed and are never taken back. Pure, so the arithmetic is
/// tested without a database.
#[must_use]
pub fn refill_due(
    rules: &RoomCards,
    cards: i64,
    clock: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> (i64, Option<DateTime<Utc>>) {
    let rules = rules.sane();
    let running = |held: i64| {
        held < rules.refill_when_below && held < rules.refill_to && rules.refill_step > 0
    };
    if !running(cards) {
        return (0, None);
    }
    let start = clock.unwrap_or(now);
    // 0 minutes: every tick is due the moment the clock starts, so the whole
    // top-up lands at once rather than dividing by zero.
    let due = if rules.refill_minutes == 0 {
        i64::MAX
    } else {
        ((now - start).num_seconds() / (rules.refill_minutes * 60)).max(0)
    };
    // Each tick credits at least one card while the clock runs, so this stops
    // within MAX_FREE_CARDS rounds however long the player was away.
    let (mut held, mut ticks) = (cards, 0);
    while ticks < due && running(held) {
        held += rules.refill_step.min(rules.refill_to - held);
        ticks += 1;
    }
    let credit = held - cards;
    if running(held) {
        (
            credit,
            Some(start + Duration::minutes(rules.refill_minutes * ticks)),
        )
    } else {
        (credit, None)
    }
}

/// Credits any refill that is due and keeps the clock; returns when the next
/// free credit arrives. Lazy: it runs whenever a wallet is read, under the
/// wallet's row lock, so two reads cannot both pay one tick.
pub async fn refill(
    pool: &PgPool,
    user: Uuid,
    rules: &RoomCards,
    now: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, StoreError> {
    let mut tx = pool.begin().await?;
    let row: Option<(i64, Option<DateTime<Utc>>)> = sqlx::query_as(
        "select room_cards, cards_refill_at from wallets where user_id = $1 for update",
    )
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((cards, clock)) = row else {
        return Ok(None);
    };
    let (credit, next) = refill_due(rules, cards, clock, now);
    if credit > 0 {
        // Named after the moment the clock started, which the same
        // transaction moves on, so each tick has a key of its own. In
        // microseconds rather than seconds: with refill_minutes at 0 a player
        // can be topped up, spend the lot and be topped up again inside one
        // second, and a repeated key would quietly pay nothing. A key written
        // in seconds before this can never equal one in microseconds, so no
        // earlier credit is replayed or doubled.
        let start = clock.unwrap_or(now);
        let key = format!("refill:{user}:{}", start.timestamp_micros());
        post(
            &mut tx,
            &Entry {
                user,
                coins: 0,
                room_cards: credit,
                reason: "refill",
                reference: None,
                key: &key,
            },
        )
        .await
        .map_err(|e| match e {
            EconomyError::Store(e) => e,
            other => StoreError::Corrupt(other.to_string()),
        })?;
    }
    if next != clock {
        sqlx::query("update wallets set cards_refill_at = $2 where user_id = $1")
            .bind(user)
            .bind(next)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(next.map(|c| c + Duration::minutes(rules.sane().refill_minutes)))
}

/// The balance, after crediting any refill that is due under `rules`.
pub async fn wallet(pool: &PgPool, user: Uuid, rules: &RoomCards) -> Result<Wallet, StoreError> {
    let next_card_at = refill(pool, user, rules, Utc::now()).await?;
    let row: Option<(i64, i64)> =
        sqlx::query_as("select coins, room_cards from wallets where user_id = $1")
            .bind(user)
            .fetch_optional(pool)
            .await?;
    let (coins, room_cards) = row.unwrap_or((0, 0));
    Ok(Wallet {
        coins,
        room_cards,
        next_card_at,
    })
}

pub async fn recent_ledger(
    pool: &PgPool,
    user: Uuid,
    limit: i64,
) -> Result<Vec<LedgerLine>, StoreError> {
    let rows: Vec<(i64, i64, String, DateTime<Utc>)> = sqlx::query_as(
        "select delta_coins, delta_room_cards, reason, created_at from ledger \
         where user_id = $1 and (delta_coins <> 0 or delta_room_cards <> 0) \
         order by id desc limit $2",
    )
    .bind(user)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(delta_coins, delta_room_cards, reason, at)| LedgerLine {
            delta_coins,
            delta_room_cards,
            reason,
            at,
        })
        .collect())
}

pub async fn inventory(pool: &PgPool, user: Uuid) -> Result<Vec<String>, StoreError> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "select item_id from inventory where user_id = $1 order by acquired_at, item_id",
    )
    .bind(user)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Equipped {
    pub striker: Option<String>,
    pub board: Option<String>,
    pub coins: Option<String>,
}

pub async fn equipped(pool: &PgPool, user: Uuid) -> Result<Equipped, StoreError> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("select slot, item_id from equipped where user_id = $1")
            .bind(user)
            .fetch_all(pool)
            .await?;
    let mut equipped = Equipped::default();
    for (slot, item) in rows {
        match Slot::parse(&slot) {
            Some(Slot::Striker) => equipped.striker = Some(item),
            Some(Slot::Board) => equipped.board = Some(item),
            Some(Slot::Coins) => equipped.coins = Some(item),
            None => return Err(StoreError::Corrupt(format!("equipped.slot = {slot}"))),
        }
    }
    Ok(equipped)
}

/// Buys a cosmetic. `key` is the client's idempotency key, already scoped to
/// this user by the caller.
///
/// The inventory row goes in before the charge. Its primary key makes two
/// racing purchases of one item queue on each other, and the loser finds the
/// item owned and pays nothing. Charging first would let both pay.
pub async fn buy_item(
    pool: &PgPool,
    user: Uuid,
    item: &Item,
    key: &str,
) -> Result<Posted, EconomyError> {
    let mut tx = pool.begin().await?;
    let seen: Option<(i64,)> = sqlx::query_as("select id from ledger where idempotency_key = $1")
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?;
    if seen.is_some() {
        return Ok(Posted::Replayed);
    }
    let added = sqlx::query(
        "insert into inventory (user_id, item_id, source) values ($1, $2, 'shop') on conflict do nothing",
    )
    .bind(user)
    .bind(item.id)
    .execute(&mut *tx)
    .await?;
    if added.rows_affected() == 0 {
        return Err(EconomyError::AlreadyOwned);
    }
    if item.price_coins > 0 {
        post(
            &mut tx,
            &Entry {
                user,
                coins: -item.price_coins,
                room_cards: 0,
                reason: "shop",
                reference: Some(item.id),
                key,
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Posted::Applied)
}

/// Buys `count` room cards at `price_coins` each: the configured price,
/// clamped by the caller, so the client never says what a card costs.
pub async fn buy_room_cards(
    pool: &PgPool,
    user: Uuid,
    count: i64,
    price_coins: i64,
    key: &str,
) -> Result<Posted, EconomyError> {
    let mut conn = pool.acquire().await?;
    post(
        &mut conn,
        &Entry {
            user,
            coins: -count * price_coins,
            room_cards: count,
            reason: "shop",
            reference: Some("room_card"),
            key,
        },
    )
    .await
}

/// Equips an owned item. The foreign key onto `inventory` is the ownership
/// check, so there is no window between checking and equipping.
pub async fn equip(
    pool: &PgPool,
    user: Uuid,
    slot: Slot,
    item_id: &str,
) -> Result<(), EconomyError> {
    sqlx::query(
        "insert into equipped (user_id, slot, item_id) values ($1, $2, $3) \
         on conflict (user_id, slot) do update set item_id = excluded.item_id, updated_at = now()",
    )
    .bind(user)
    .bind(slot.as_str())
    .bind(item_id)
    .execute(pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23503") => {
            EconomyError::NotOwned
        }
        _ => EconomyError::from(e),
    })?;
    Ok(())
}

/// Pays a match winner, within the daily cap.
///
/// The wallet row is locked first so two matches ending at once for the same
/// player cannot both read "under the cap" and both pay. Returns what was paid,
/// which is zero once the cap is reached.
pub async fn award_win(
    pool: &PgPool,
    user: Uuid,
    match_id: Uuid,
    economy: &Economy,
    day_start: DateTime<Utc>,
) -> Result<i64, EconomyError> {
    let mut tx = pool.begin().await?;
    sqlx::query("insert into wallets (user_id) values ($1) on conflict do nothing")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    sqlx::query("select 1 from wallets where user_id = $1 for update")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    let (today,): (i64,) = sqlx::query_as(
        "select coalesce(sum(delta_coins), 0)::bigint from ledger \
         where user_id = $1 and reason = 'win' and created_at >= $2",
    )
    .bind(user)
    .bind(day_start)
    .fetch_one(&mut *tx)
    .await?;
    let grant = economy
        .win_coins
        .min(economy.win_coins_daily_cap - today)
        .max(0);
    if grant == 0 {
        tx.commit().await?;
        return Ok(0);
    }
    let key = format!("win:{match_id}:{user}");
    let match_ref = match_id.to_string();
    let posted = post(
        &mut tx,
        &Entry {
            user,
            coins: grant,
            room_cards: 0,
            reason: "win",
            reference: Some(&match_ref),
            key: &key,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(if posted == Posted::Applied { grant } else { 0 })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charge {
    Charged,
    /// This match of the room was paid for already (a retried start).
    AlreadyCharged,
    NoCards,
}

/// Takes one room card from the host for the room's match `match_id`. Every
/// match costs a card; the key makes a retried start pay once. It is the
/// match's id, minted by the hub, rather than a count of the room's games:
/// the hub forgets its counts on a restart, and the next game would have
/// replayed a key already paid and started free.
pub async fn charge_room_card(
    pool: &PgPool,
    host: Uuid,
    room: Uuid,
    match_id: Uuid,
) -> Result<Charge, StoreError> {
    let mut conn = pool.acquire().await?;
    let key = format!("room:{room}:match:{match_id}");
    let room_ref = room.to_string();
    match post(
        &mut conn,
        &Entry {
            user: host,
            coins: 0,
            room_cards: -1,
            reason: "room_start",
            reference: Some(&room_ref),
            key: &key,
        },
    )
    .await
    {
        Ok(Posted::Applied) => Ok(Charge::Charged),
        Ok(Posted::Replayed) => Ok(Charge::AlreadyCharged),
        Err(EconomyError::Insufficient) => Ok(Charge::NoCards),
        Err(EconomyError::Store(e)) => Err(e),
        Err(other) => Err(StoreError::Corrupt(other.to_string())),
    }
}

/// Takes one room card from the host for the tournament `tournament_id`
/// (docs/api.md, "The card, the record and restarts"): one per tournament,
/// under a key minted from its id, so a start refused after its charge and
/// retried pays once, and no count kept in memory can replay a paid key.
pub async fn charge_tournament_card(
    pool: &PgPool,
    host: Uuid,
    room: Uuid,
    tournament_id: Uuid,
) -> Result<Charge, StoreError> {
    let mut conn = pool.acquire().await?;
    let key = tournament_card_key(room, tournament_id);
    let room_ref = room.to_string();
    match post(
        &mut conn,
        &Entry {
            user: host,
            coins: 0,
            room_cards: -1,
            reason: "room_start",
            reference: Some(&room_ref),
            key: &key,
        },
    )
    .await
    {
        Ok(Posted::Applied) => Ok(Charge::Charged),
        Ok(Posted::Replayed) => Ok(Charge::AlreadyCharged),
        Err(EconomyError::Insufficient) => Ok(Charge::NoCards),
        Err(EconomyError::Store(e)) => Err(e),
        Err(other) => Err(StoreError::Corrupt(other.to_string())),
    }
}

/// The ledger key a tournament's card is charged under.
#[must_use]
pub fn tournament_card_key(room: Uuid, tournament_id: Uuid) -> String {
    format!("room:{room}:tournament:{tournament_id}")
}

/// Gives a tournament's card back to whoever paid it, once: its key is the
/// charge's with `:refund` after it. Inside the caller's transaction, so the
/// refund and the tournament's end are one change.
pub(super) async fn refund_tournament_card(
    conn: &mut PgConnection,
    payer: Uuid,
    room: Uuid,
    tournament_id: Uuid,
) -> Result<Posted, StoreError> {
    let key = format!("{}:refund", tournament_card_key(room, tournament_id));
    let room_ref = room.to_string();
    match post(
        conn,
        &Entry {
            user: payer,
            coins: 0,
            room_cards: 1,
            reason: "room_refund",
            reference: Some(&room_ref),
            key: &key,
        },
    )
    .await
    {
        Ok(posted) => Ok(posted),
        Err(EconomyError::Store(e)) => Err(e),
        Err(other) => Err(StoreError::Corrupt(other.to_string())),
    }
}

// ---- rooms --------------------------------------------------------------

/// The kind `POST /rooms` names, absent meaning friendly; `None` for one
/// this server does not know (`400 bad_kind`).
#[must_use]
pub fn room_kind_named(name: Option<&str>) -> Option<RoomKind> {
    match name {
        None | Some("friendly") => Some(RoomKind::Friendly),
        Some("tournament") => Some(RoomKind::Tournament),
        Some(_) => None,
    }
}

/// As `rooms.kind` and the REST answers name it.
#[must_use]
pub const fn room_kind_name(kind: RoomKind) -> &'static str {
    match kind {
        RoomKind::Friendly => "friendly",
        RoomKind::Tournament => "tournament",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub id: Uuid,
    pub code: String,
    pub host_id: Uuid,
    pub seats: u8,
    pub mode: String,
    /// Seat order; the host is first.
    pub members: Vec<Uuid>,
    pub open: bool,
    pub expires_at: DateTime<Utc>,
    /// The rules version of the app that opened it; only that version joins.
    pub rules: u32,
    pub kind: RoomKind,
}

type RoomRow = (
    Uuid,
    String,
    Uuid,
    i16,
    String,
    Vec<Uuid>,
    String,
    DateTime<Utc>,
    i32,
    String,
);

/// The columns `to_room` reads, as a literal so queries can be built with
/// `concat!` and stay `'static` (sqlx refuses runtime-built SQL by default).
macro_rules! room_columns {
    () => {
        "id, code, host_id, seats, mode, members, status, expires_at, rules, kind"
    };
}

fn to_room(row: RoomRow) -> Room {
    let (id, code, host_id, seats, mode, members, status, expires_at, rules, kind) = row;
    Room {
        id,
        code,
        host_id,
        seats: u8::try_from(seats).unwrap_or(2),
        mode,
        members,
        open: status == "open",
        expires_at,
        rules: u32::try_from(rules).unwrap_or(1),
        // The column's CHECK allows only the two.
        kind: if kind == "tournament" {
            RoomKind::Tournament
        } else {
            RoomKind::Friendly
        },
    }
}

/// Five characters from the alphabet chess's room codes use: no 0/O, 1/I/L,
/// because these get read aloud and typed by hand.
fn room_code(rng: &mut impl rand::Rng) -> String {
    let alphabet = crate::store::CODE_ALPHABET;
    (0..5)
        .map(|_| alphabet[rng.random_range(0..alphabet.len())] as char)
        .collect()
}

pub struct NewRoom<'a> {
    pub host: Uuid,
    pub seats: u8,
    pub mode: &'a str,
    pub rules: u32,
    pub kind: RoomKind,
    pub expires_at: DateTime<Utc>,
}

pub async fn create_room(pool: &PgPool, new: &NewRoom<'_>) -> Result<Room, StoreError> {
    // Retried on a collision among open codes. Rare, but the failure mode is
    // somebody joining a stranger's room.
    for _ in 0..8 {
        let code = room_code(&mut rand::rng());
        let inserted: Result<RoomRow, sqlx::Error> = sqlx::query_as(concat!("insert into rooms (id, code, host_id, seats, mode, members, expires_at, rules, kind) values ($1, $2, $3, $4, $5, array[$3]::uuid[], $6, $7, $8) returning ", room_columns!()))
        .bind(Uuid::new_v4())
        .bind(&code)
        .bind(new.host)
        .bind(i16::from(new.seats))
        .bind(new.mode)
        .bind(new.expires_at)
        .bind(i32::try_from(new.rules).unwrap_or(i32::MAX))
        .bind(room_kind_name(new.kind))
        .fetch_one(pool)
        .await;
        match inserted {
            Ok(row) => return Ok(to_room(row)),
            Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("23505") => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(StoreError::Corrupt(
        "could not allocate a free room code".to_owned(),
    ))
}

pub async fn room(pool: &PgPool, id: Uuid) -> Result<Option<Room>, StoreError> {
    let row: Option<RoomRow> = sqlx::query_as(concat!(
        "select ",
        room_columns!(),
        " from rooms where id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(to_room))
}

/// The open room a code names, if any: what a join is judged by before it
/// takes a seat.
pub async fn open_room_by_code(pool: &PgPool, code: &str) -> Result<Option<Room>, StoreError> {
    let row: Option<RoomRow> = sqlx::query_as(concat!(
        "select ",
        room_columns!(),
        " from rooms where upper(code) = upper($1) and status = 'open' and expires_at > now()"
    ))
    .bind(code)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(to_room))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Join {
    Joined(Room),
    /// Already seated: joining twice is not an error, it is the same answer.
    AlreadyIn(Room),
    Full,
    NotFound,
    /// The room plays another rules version than the caller's app; nothing
    /// was taken, even by a member of it.
    OtherRules(Room),
}

/// Takes a seat in an open room by code, for an app on rules version `rules`.
///
/// One UPDATE is both the check and the take, under the row lock, so two
/// players cannot both take the last seat.
pub async fn join_room(
    pool: &PgPool,
    code: &str,
    user: Uuid,
    rules: u32,
) -> Result<Join, StoreError> {
    let joined: Option<RoomRow> = sqlx::query_as(concat!("update rooms set members = array_append(members, $2) where upper(code) = upper($1) and status = 'open' and expires_at > now() and not ($2 = any(members)) and cardinality(members) < seats and rules = $3 returning ", room_columns!()))
    .bind(code)
    .bind(user)
    .bind(i32::try_from(rules).unwrap_or(i32::MAX))
    .fetch_optional(pool)
    .await?;
    if let Some(row) = joined {
        return Ok(Join::Joined(to_room(row)));
    }
    let existing: Option<RoomRow> = sqlx::query_as(concat!(
        "select ",
        room_columns!(),
        " from rooms where upper(code) = upper($1) and status = 'open' and expires_at > now()"
    ))
    .bind(code)
    .fetch_optional(pool)
    .await?;
    Ok(match existing.map(to_room) {
        None => Join::NotFound,
        Some(room) if room.rules != rules => Join::OtherRules(room),
        Some(room) if room.members.contains(&user) => Join::AlreadyIn(room),
        Some(_) => Join::Full,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leave {
    /// The last member left, so the room is closed.
    Closed(Room),
    /// A member left; this is the room without them. When the host left, the
    /// next member in seat order is the host now.
    Left(Room),
    NotMember,
}

/// Leaves a room. The room stays open while anyone is in it: a host who leaves
/// hands the room to the next member, and the last one out closes it (the
/// owner's rule of 3 October 2026).
pub async fn leave_room(pool: &PgPool, id: Uuid, user: Uuid) -> Result<Leave, StoreError> {
    let row: Option<RoomRow> = sqlx::query_as(concat!(
        "update rooms set \
           host_id = case when host_id = $2 and cardinality(array_remove(members, $2)) > 0 \
                          then (array_remove(members, $2))[1] else host_id end, \
           status = case when cardinality(array_remove(members, $2)) = 0 then 'closed' else status end, \
           members = array_remove(members, $2) \
         where id = $1 and status = 'open' and $2 = any(members) returning ",
        room_columns!()
    ))
    .bind(id)
    .bind(user)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        None => Leave::NotMember,
        Some(row) if row.6 == "closed" => Leave::Closed(to_room(row)),
        Some(row) => Leave::Left(to_room(row)),
    })
}

/// The host hands the room to another member. `None` when the caller is not
/// the host of this open room or the new host is not in it.
pub async fn set_room_host(
    pool: &PgPool,
    id: Uuid,
    host: Uuid,
    new_host: Uuid,
) -> Result<Option<Room>, StoreError> {
    let row: Option<RoomRow> = sqlx::query_as(concat!(
        "update rooms set host_id = $3 \
         where id = $1 and status = 'open' and host_id = $2 and $3 = any(members) returning ",
        room_columns!()
    ))
    .bind(id)
    .bind(host)
    .bind(new_host)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(to_room))
}

/// Every open room this user is in, so creating a new room can leave the old
/// ones: a player is in one lobby at a time.
pub async fn open_rooms_of(pool: &PgPool, user: Uuid) -> Result<Vec<Uuid>, StoreError> {
    let rows: Vec<(Uuid,)> =
        sqlx::query_as("select id from rooms where status = 'open' and $1 = any(members)")
            .bind(user)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

/// Closes rooms past their expiry, except those in `in_play`: a game running
/// in a room keeps it open however long the game takes. Called from the
/// caretaker.
pub async fn expire_rooms(pool: &PgPool, in_play: &[Uuid]) -> Result<Vec<Uuid>, StoreError> {
    let rows: Vec<(Uuid,)> = sqlx::query_as(
        "update rooms set status = 'closed' \
         where status = 'open' and expires_at <= now() and not (id = any($1)) returning id",
    )
    .bind(in_play)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

/// Pushes an active room's expiry forward, so a lobby in use does not vanish
/// under its players. Never earlier than it was.
pub async fn touch_room(
    pool: &PgPool,
    id: Uuid,
    expires_at: DateTime<Utc>,
) -> Result<(), StoreError> {
    sqlx::query(
        "update rooms set expires_at = greatest(expires_at, $2) where id = $1 and status = 'open'",
    )
    .bind(id)
    .bind(expires_at)
    .execute(pool)
    .await?;
    Ok(())
}

// ---- matches ------------------------------------------------------------

pub struct MatchRecord<'a> {
    pub id: Uuid,
    pub mode: &'a str,
    pub players: &'a [Uuid],
    pub winners: &'a [Uuid],
    pub reason: &'a str,
    pub room_id: Option<Uuid>,
    pub shots: i32,
    pub final_hash: &'a str,
    pub started_at: DateTime<Utc>,
}

pub async fn record_match(pool: &PgPool, record: &MatchRecord<'_>) -> Result<(), StoreError> {
    sqlx::query(
        "insert into matches (id, mode, players, winners, reason, room_id, shots, final_hash, started_at) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9) on conflict (id) do nothing",
    )
    .bind(record.id)
    .bind(record.mode)
    .bind(record.players)
    .bind(record.winners)
    .bind(record.reason)
    .bind(record.room_id)
    .bind(record.shots)
    .bind(record.final_hash)
    .bind(record.started_at)
    .execute(pool)
    .await?;
    Ok(())
}

// ---- store purchases ----------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Purchase {
    /// What this order granted, whether now or the first time it was seen.
    pub granted: serde_json::Value,
    /// False when the order had already been granted; nothing moved this time.
    pub fresh: bool,
    pub consumed: bool,
}

/// Records a verified store order and grants it, exactly once per
/// `(store, order_id)`.
pub async fn grant_purchase(
    pool: &PgPool,
    user: Uuid,
    store: &str,
    order_id: &str,
    product_id: &str,
    token_hash: &[u8],
    grants: &Grants,
) -> Result<Purchase, EconomyError> {
    let granted = serde_json::to_value(grants)
        .map_err(|e| EconomyError::Store(StoreError::Corrupt(e.to_string())))?;
    let mut tx = pool.begin().await?;
    let inserted = sqlx::query(
        "insert into purchases (id, user_id, store, order_id, product_id, token_hash, granted) \
         values ($1, $2, $3, $4, $5, $6, $7) on conflict (store, order_id) do nothing",
    )
    .bind(Uuid::new_v4())
    .bind(user)
    .bind(store)
    .bind(order_id)
    .bind(product_id)
    .bind(token_hash)
    .bind(&granted)
    .execute(&mut *tx)
    .await?;

    if inserted.rows_affected() == 0 {
        let (owner, first, consumed_at): (Option<Uuid>, serde_json::Value, Option<DateTime<Utc>>) =
            sqlx::query_as("select user_id, granted, consumed_at from purchases where store = $1 and order_id = $2")
                .bind(store)
                .bind(order_id)
                .fetch_one(&mut *tx)
                .await?;
        tx.commit().await?;
        if owner != Some(user) {
            return Err(EconomyError::OrderOwnedByOther);
        }
        return Ok(Purchase {
            granted: first,
            fresh: false,
            consumed: consumed_at.is_some(),
        });
    }

    if grants.coins != 0 || grants.room_cards != 0 {
        let key = format!("iap:{store}:{order_id}");
        post(
            &mut tx,
            &Entry {
                user,
                coins: grants.coins,
                room_cards: grants.room_cards,
                reason: "iap",
                reference: Some(product_id),
                key: &key,
            },
        )
        .await?;
    }
    if !grants.items.is_empty() {
        sqlx::query(
            "insert into inventory (user_id, item_id, source) \
             select $1, item, 'iap' from unnest($2::text[]) as item on conflict do nothing",
        )
        .bind(user)
        .bind(&grants.items)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Purchase {
        granted,
        fresh: true,
        consumed: false,
    })
}

pub async fn mark_consumed(pool: &PgPool, store: &str, order_id: &str) -> Result<(), StoreError> {
    sqlx::query("update purchases set consumed_at = now() where store = $1 and order_id = $2")
        .bind(store)
        .bind(order_id)
        .execute(pool)
        .await?;
    Ok(())
}

// ---- rewarded ads -------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdReward {
    Coins,
    RoomCard,
}

impl AdReward {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            AdReward::Coins => "coins",
            AdReward::RoomCard => "room_card",
        }
    }
}

/// Issues a ticket for one rewarded ad, if today's cap allows another.
///
/// The cap counts rewards already credited today plus every ticket still
/// redeemable, whenever it was issued. Counting only credits would let a
/// client bank a stack of tickets first and redeem all of them past the
/// cap. A ticket counts until `expires_at`, which is also when it stops being
/// redeemable ([`redeem_ad`]): one horizon, so no ticket is ever outside the
/// cap and still worth something, not even one issued before midnight.
pub async fn issue_ad_ticket(
    pool: &PgPool,
    user: Uuid,
    reward: AdReward,
    cap: i64,
    day_start: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Result<String, EconomyError> {
    let mut tx = pool.begin().await?;
    sqlx::query("insert into wallets (user_id) values ($1) on conflict do nothing")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    // Serialises one player's ticket requests, so two cannot both see room
    // under the cap.
    sqlx::query("select 1 from wallets where user_id = $1 for update")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    let (used,): (i64,) = sqlx::query_as(
        "select (select count(*) from ad_rewards where user_id = $1 and created_at >= $2) \
              + (select count(*) from ad_tickets where user_id = $1 \
                    and redeemed_at is null and expires_at > now())",
    )
    .bind(user)
    .bind(day_start)
    .fetch_one(&mut *tx)
    .await?;
    if used >= cap {
        return Err(EconomyError::CapReached);
    }
    let ticket = {
        use base64::Engine as _;
        use rand::RngCore as _;
        let mut bytes = [0u8; 24];
        rand::rng().fill_bytes(&mut bytes);
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    };
    sqlx::query(
        "insert into ad_tickets (ticket, user_id, reward, expires_at) values ($1, $2, $3, $4)",
    )
    .bind(&ticket)
    .bind(user)
    .bind(reward.as_str())
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ticket)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Redeemed {
    Credited {
        user: Uuid,
    },
    /// This transaction, or this ticket, was credited before. Nothing moved.
    Duplicate,
    UnknownTicket,
    /// The ticket's time ran out before its callback came. It no longer
    /// counted against the cap, so it cannot pay either.
    Expired,
}

/// Credits one verified AdMob callback, exactly once per transaction and once
/// per ticket.
pub async fn redeem_ad(
    pool: &PgPool,
    transaction_id: &str,
    ticket: &str,
    ad_unit: Option<&str>,
    economy: &Economy,
) -> Result<Redeemed, StoreError> {
    let mut tx = pool.begin().await?;
    let found: Option<(Uuid, String, Option<DateTime<Utc>>, bool)> = sqlx::query_as(
        "select user_id, reward, redeemed_at, expires_at <= now() from ad_tickets \
         where ticket = $1 for update",
    )
    .bind(ticket)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((user, reward, redeemed_at, expired)) = found else {
        return Ok(Redeemed::UnknownTicket);
    };
    if redeemed_at.is_some() {
        return Ok(Redeemed::Duplicate);
    }
    if expired {
        return Ok(Redeemed::Expired);
    }
    let recorded = sqlx::query(
        "insert into ad_rewards (transaction_id, ticket, user_id, reward, ad_unit) \
         values ($1, $2, $3, $4, $5) on conflict (transaction_id) do nothing",
    )
    .bind(transaction_id)
    .bind(ticket)
    .bind(user)
    .bind(&reward)
    .bind(ad_unit)
    .execute(&mut *tx)
    .await?;
    if recorded.rows_affected() == 0 {
        return Ok(Redeemed::Duplicate);
    }
    sqlx::query("update ad_tickets set redeemed_at = now(), transaction_id = $2 where ticket = $1")
        .bind(ticket)
        .bind(transaction_id)
        .execute(&mut *tx)
        .await?;
    let (coins, room_cards) = if reward == "room_card" {
        (0, economy.ad_room_cards)
    } else {
        (economy.ad_coins, 0)
    };
    if coins != 0 || room_cards != 0 {
        let key = format!("ad:{transaction_id}");
        post(
            &mut tx,
            &Entry {
                user,
                coins,
                room_cards,
                reason: "ad",
                reference: Some(ticket),
                key: &key,
            },
        )
        .await
        .map_err(|e| match e {
            EconomyError::Store(e) => e,
            other => StoreError::Corrupt(other.to_string()),
        })?;
    }
    tx.commit().await?;
    Ok(Redeemed::Credited { user })
}

/// Midnight UTC at the start of `now`'s day: the boundary for every daily rule.
#[must_use]
pub fn day_start(now: DateTime<Utc>) -> DateTime<Utc> {
    now.date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("midnight exists")
        .and_utc()
}

#[cfg(test)]
mod refill_tests {
    use super::*;

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_790_000_000, 0).unwrap() + Duration::minutes(minutes)
    }

    /// The owner's rule (3 October 2026): a refill only at zero, to 10.
    fn owners() -> RoomCards {
        RoomCards::default()
    }

    /// The rule before it: a card every 30 minutes while below 4.
    fn old() -> RoomCards {
        RoomCards {
            refill_when_below: 4,
            refill_to: 4,
            refill_step: 1,
            ..RoomCards::default()
        }
    }

    #[test]
    fn no_refill_runs_while_a_player_holds_one_card_or_more() {
        for cards in [1, 2, 9] {
            assert_eq!(
                refill_due(&owners(), cards, None, at(0)),
                (0, None),
                "{cards} cards: the clock must not start"
            );
            assert_eq!(
                refill_due(&owners(), cards, Some(at(0)), at(600)),
                (0, None),
                "{cards} cards: a clock left over from before is stopped and pays nothing"
            );
        }
    }

    #[test]
    fn spending_the_last_card_starts_a_clock_that_tops_up_to_ten_after_thirty_minutes() {
        assert_eq!(
            refill_due(&owners(), 0, None, at(5)),
            (0, Some(at(5))),
            "at zero the clock starts when the wallet is first seen empty"
        );
        assert_eq!(
            refill_due(&owners(), 0, Some(at(5)), at(34)),
            (0, Some(at(5))),
            "nothing before 30 minutes"
        );
        assert_eq!(
            refill_due(&owners(), 0, Some(at(5)), at(35)),
            (10, None),
            "at 30 minutes the whole top-up lands in one step and the clock stops"
        );
        assert_eq!(
            refill_due(&owners(), 0, Some(at(5)), at(5_000)),
            (10, None),
            "a long absence still tops up to 10, never further"
        );
    }

    #[test]
    fn bought_rewarded_or_welcome_cards_above_the_cap_are_kept_and_never_refilled() {
        assert_eq!(
            refill_due(&owners(), 25, Some(at(0)), at(600)),
            (0, None),
            "25 cards stay 25: nothing is taken away and nothing is added"
        );
        let generous = RoomCards {
            refill_when_below: 50,
            ..owners()
        };
        assert_eq!(
            refill_due(&generous, 12, None, at(0)),
            (0, None),
            "a wallet at or above refill_to gets no free cards, even below refill_when_below"
        );
    }

    #[test]
    fn the_old_four_card_rule_is_reproducible_by_configuration() {
        assert_eq!(
            refill_due(&old(), 1, Some(at(0)), at(29)),
            (0, Some(at(0))),
            "not before 30 minutes"
        );
        assert_eq!(
            refill_due(&old(), 1, Some(at(0)), at(30)),
            (1, Some(at(30))),
            "one card at 30 minutes, and the clock moves on"
        );
        assert_eq!(
            refill_due(&old(), 1, Some(at(0)), at(65)),
            (2, Some(at(60))),
            "two at 65 minutes; the extra 5 carry over"
        );
        assert_eq!(
            refill_due(&old(), 2, Some(at(0)), at(600)),
            (2, None),
            "a long wait fills up to 4, no further"
        );
        assert_eq!(
            refill_due(&old(), 3, None, at(5)),
            (0, Some(at(5))),
            "below 4 the clock starts"
        );
    }

    #[test]
    fn a_step_smaller_than_the_gap_credits_one_step_per_tick() {
        let threes = RoomCards {
            refill_step: 3,
            ..owners()
        };
        assert_eq!(
            refill_due(&threes, 0, Some(at(0)), at(30)),
            (3, None),
            "one tick of 3 lifts the wallet off zero, which ends the refill"
        );
        let below_eight = RoomCards {
            refill_when_below: 8,
            ..threes
        };
        assert_eq!(
            refill_due(&below_eight, 0, Some(at(0)), at(95)),
            (9, None),
            "three ticks of 3 reach 9, past 8, so the clock stops there"
        );
        assert_eq!(
            refill_due(&below_eight, 0, Some(at(0)), at(65)),
            (6, Some(at(60))),
            "two ticks of 3; still below 8, so the clock runs on from the second tick"
        );
    }

    #[test]
    fn zero_minutes_credits_at_once() {
        let instant = RoomCards {
            refill_minutes: 0,
            ..owners()
        };
        assert_eq!(
            refill_due(&instant, 0, None, at(0)),
            (10, None),
            "no clock to wait on and no division by zero"
        );
        let old_instant = RoomCards {
            refill_minutes: 0,
            ..old()
        };
        assert_eq!(
            refill_due(&old_instant, 1, None, at(0)),
            (3, None),
            "every tick lands at once, still never past refill_to"
        );
    }

    #[test]
    fn silly_values_are_clamped_rather_than_breaking_the_wallet() {
        let negative = RoomCards {
            refill_when_below: -5,
            refill_to: -5,
            refill_step: -5,
            refill_minutes: -5,
            ..owners()
        };
        assert_eq!(
            refill_due(&negative, 0, Some(at(0)), at(600)),
            (0, None),
            "negative numbers mean no refill, never cards taken away"
        );
        let huge = RoomCards {
            refill_when_below: i64::MAX,
            refill_to: i64::MAX,
            refill_step: 1,
            refill_minutes: i64::MAX,
            ..owners()
        };
        let (credit, clock) = refill_due(&huge, 0, Some(at(0)), at(600));
        assert_eq!(
            (credit, clock.is_some()),
            (0, true),
            "an absurd period is clamped to a week, not an overflow"
        );
        let flood = RoomCards {
            refill_when_below: i64::MAX,
            refill_to: i64::MAX,
            refill_step: 1,
            refill_minutes: 0,
            ..owners()
        };
        assert_eq!(
            refill_due(&flood, 0, None, at(0)),
            (crate::carrom::config::MAX_FREE_CARDS, None),
            "an absurd cap is clamped, so a typo cannot hand out unlimited cards"
        );
    }
}
