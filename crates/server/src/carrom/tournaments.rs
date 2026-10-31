//! The tournament record (`tournaments`, migration 0013), trophies, and what
//! a restart does to the tournaments it interrupted (carrom-guys docs/api.md,
//! "The card, the record and restarts"; ADR 0007).
//!
//! A restart ends a running tournament rather than resuming it. The hub is
//! in memory, so every match in progress is lost at a restart like any
//! match; resuming would replay those from the start, unfair to whoever was
//! ahead, and would mean rebuilding gates and lobbies a restarted hub cannot
//! rebuild. So at boot each one still running is marked abandoned
//! (`server_restart`), its results so far kept, nobody crowned, and the card
//! its host paid is given back once.

use carrom_core::Mode;
use carrom_core::wire::{TournamentEnded, TournamentStatus, TournamentView};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::hub::{TournamentRecord, abandoned_view};
use super::store::{self, Posted};
use crate::store::StoreError;

fn corrupt(error: impl std::fmt::Display) -> StoreError {
    StoreError::Corrupt(error.to_string())
}

const fn status_name(status: TournamentStatus) -> &'static str {
    match status {
        TournamentStatus::Running => "running",
        TournamentStatus::Finished => "finished",
        TournamentStatus::Abandoned => "abandoned",
    }
}

const fn ended_name(ended: TournamentEnded) -> &'static str {
    match ended {
        TournamentEnded::ServerRestart => "server_restart",
        TournamentEnded::Closed => "closed",
        TournamentEnded::EveryoneLeft => "everyone_left",
    }
}

const fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Freestyle => "freestyle",
        Mode::Classic => "classic",
        Mode::DiscPool => "disc_pool",
    }
}

/// Writes a tournament down, unless the database holds a newer version of
/// it or it has already ended there: a finished or abandoned tournament is
/// never written again, so its result and its champion's trophy stand.
///
/// # Errors
/// If the database cannot be reached.
pub async fn record(pool: &PgPool, r: &TournamentRecord) -> Result<(), StoreError> {
    let bracket = serde_json::to_value(&r.bracket).map_err(corrupt)?;
    let view = serde_json::to_value(&r.view).map_err(corrupt)?;
    let started_at = i64::try_from(r.started_at_ms)
        .ok()
        .and_then(DateTime::from_timestamp_millis)
        .unwrap_or_else(Utc::now);
    sqlx::query(
        "insert into tournaments (id, room_id, host_id, rules, mode, entrants, status, ended, \
                                  bracket, view, champion_id, version, started_at, finished_at) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, \
                 case when $7 = 'running' then null else now() end) \
         on conflict (id) do update set \
             status = excluded.status, ended = excluded.ended, bracket = excluded.bracket, \
             view = excluded.view, champion_id = excluded.champion_id, \
             version = excluded.version, finished_at = excluded.finished_at, updated_at = now() \
         where tournaments.version < excluded.version and tournaments.status = 'running'",
    )
    .bind(r.id)
    .bind(r.room_id)
    .bind(r.payer)
    .bind(i32::try_from(r.rules).unwrap_or(i32::MAX))
    .bind(mode_name(r.mode))
    .bind(r.entrants.as_slice())
    .bind(status_name(r.status))
    .bind(r.ended.map(ended_name))
    .bind(bracket)
    .bind(view)
    .bind(r.champion)
    .bind(i32::try_from(r.version).unwrap_or(i32::MAX))
    .bind(started_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// The room's most recent tournament as it was last sent, for a lobby the
/// hub rebuilds after a restart.
///
/// # Errors
/// If the database cannot be reached.
pub async fn last_view(pool: &PgPool, room_id: Uuid) -> Result<Option<TournamentView>, StoreError> {
    let row: Option<(Value,)> = sqlx::query_as(
        "select view from tournaments where room_id = $1 order by started_at desc, id limit 1",
    )
    .bind(room_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(view,)| serde_json::from_value(view).ok()))
}

/// How many tournaments this player has won: finished ones they are the
/// champion of. Counted from the record, so a trophy is never counted twice.
///
/// # Errors
/// If the database cannot be reached.
pub async fn trophies(pool: &PgPool, user: Uuid) -> Result<u32, StoreError> {
    let (count,): (i64,) = sqlx::query_as(
        "select count(*) from tournaments where champion_id = $1 and status = 'finished'",
    )
    .bind(user)
    .fetch_one(pool)
    .await?;
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

/// What a boot did to the tournaments the last run left behind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Interrupted {
    /// Running tournaments now abandoned (`server_restart`).
    pub abandoned: u64,
    /// Cards given back.
    pub refunded: u64,
}

/// Ends every tournament a restart interrupted, at boot before the hub
/// serves anyone: each is abandoned (`server_restart`) with its results so
/// far, and its host's card is given back once
/// (`room:{room}:tournament:{id}:refund`). A card charged for a tournament
/// that never started (its start was refused after the charge, and the hub
/// that kept the id for a retry is gone) is given back too. Run twice, it
/// changes nothing the second time.
///
/// Only this server may run tournaments against this database: a second
/// instance booting would end the first's. Deploys wait until none runs.
///
/// # Errors
/// If the database cannot be reached.
pub async fn end_interrupted(pool: &PgPool) -> Result<Interrupted, StoreError> {
    let mut done = Interrupted::default();
    let running: Vec<(Uuid, Uuid, Option<Uuid>, Value)> = sqlx::query_as(
        "select id, room_id, host_id, view from tournaments where status = 'running' order by id",
    )
    .fetch_all(pool)
    .await?;
    for (id, room, payer, view) in running {
        let view = match serde_json::from_value::<TournamentView>(view.clone()) {
            Ok(mut parsed) => {
                abandoned_view(&mut parsed, TournamentEnded::ServerRestart);
                serde_json::to_value(parsed).map_err(corrupt)?
            }
            // Not one this server wrote: say at least how it ended.
            Err(_) => {
                let mut patched = view;
                if let Some(fields) = patched.as_object_mut() {
                    fields.insert("status".to_owned(), json!("abandoned"));
                    fields.insert("ended".to_owned(), json!("server_restart"));
                    fields.remove("round");
                }
                patched
            }
        };
        let mut tx = pool.begin().await?;
        let ended = sqlx::query(
            "update tournaments set status = 'abandoned', ended = 'server_restart', view = $2, \
                    version = version + 1, finished_at = now(), updated_at = now() \
             where id = $1 and status = 'running'",
        )
        .bind(id)
        .bind(view)
        .execute(&mut *tx)
        .await?;
        if ended.rows_affected() == 0 {
            continue;
        }
        done.abandoned += 1;
        if let Some(payer) = payer
            && store::refund_tournament_card(&mut tx, payer, room, id).await? == Posted::Applied
        {
            done.refunded += 1;
        }
        tx.commit().await?;
    }

    let orphans: Vec<(Uuid, String)> = sqlx::query_as(
        "select l.user_id, l.idempotency_key from ledger l \
         where l.reason = 'room_start' and l.idempotency_key like 'room:%:tournament:%' \
           and not exists (select 1 from tournaments t \
                           where t.id::text = split_part(l.idempotency_key, ':', 4)) \
           and not exists (select 1 from ledger r \
                           where r.idempotency_key = l.idempotency_key || ':refund') \
         order by l.id",
    )
    .fetch_all(pool)
    .await?;
    for (payer, key) in orphans {
        let mut parts = key.split(':').skip(1).step_by(2);
        let (Some(Ok(room)), Some(Ok(id))) = (
            parts.next().map(Uuid::parse_str),
            parts.next().map(Uuid::parse_str),
        ) else {
            continue;
        };
        let mut conn = pool.acquire().await?;
        if store::refund_tournament_card(&mut conn, payer, room, id).await? == Posted::Applied {
            done.refunded += 1;
        }
    }
    Ok(done)
}
