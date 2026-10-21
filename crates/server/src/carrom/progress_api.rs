//! Progression's HTTP surface under `/carrom/v1`: api.md's "Progression,
//! Journey, career and ranked". The rules are carrom-core's and the records
//! [`super::progress`]'s; this file reads requests and shapes answers.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use carrom_core::ShotInput;
use carrom_core::challenge;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::CarromState;
use super::api::{current_user, unsupported_rules};
use super::live::notify_wallet;
use super::progress::{self, Done, OfflineGame, OfflineKind, ProgressError, Reported};
use super::store;
use super::versions::{Rules, StageRefusal, StageStatus};
use crate::api::{ApiError, ApiJson};

impl From<ProgressError> for ApiError {
    fn from(error: ProgressError) -> Self {
        let (status, code) = match &error {
            ProgressError::AlreadyClaimed => (StatusCode::CONFLICT, "already_claimed"),
            ProgressError::NothingBanked => (StatusCode::CONFLICT, "nothing_banked"),
            ProgressError::NoSuchMission => (StatusCode::NOT_FOUND, "no_such_mission"),
            ProgressError::NotComplete => (StatusCode::CONFLICT, "not_complete"),
            ProgressError::NotACheckpoint => (StatusCode::NOT_FOUND, "not_a_checkpoint"),
            ProgressError::NotCleared => (StatusCode::CONFLICT, "not_cleared"),
            ProgressError::NoSuchEvent => (StatusCode::NOT_FOUND, "no_such_event"),
            ProgressError::Locked { needs } => {
                return ApiError::new(StatusCode::CONFLICT, "locked", error.to_string())
                    .with("needs", needs.clone());
            }
            ProgressError::Store(_) => {
                let ProgressError::Store(inner) = error else {
                    unreachable!()
                };
                return inner.into();
            }
        };
        ApiError::new(status, code, error.to_string())
    }
}

/// The longest `local_id` a report may carry. Ids are the phone's own,
/// typically a UUID; anything past this is not one.
const MAX_LOCAL_ID: usize = 128;

fn local_id(raw: &str) -> Result<&str, ApiError> {
    let id = raw.trim();
    if id.is_empty() || id.len() > MAX_LOCAL_ID {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_local_id",
            format!("send a local_id of 1 to {MAX_LOCAL_ID} characters"),
        ));
    }
    Ok(id)
}

/// api.md's mutating answer, `{grants, progress, wallet}`, plus `extra`.
/// Tells the player's socket when money moved, as every other payment does.
async fn answer(
    state: &CarromState,
    user: Uuid,
    now: DateTime<Utc>,
    done: &Done,
    extra: Value,
) -> Result<Json<Value>, ApiError> {
    if done.money_moved {
        notify_wallet(state, user).await;
    }
    let mut body = json!({
        "grants": done.grants,
        "progress": progress::snapshot(&state.db, user, now).await?,
        "wallet": state.wallet(user).await?,
    });
    if let (Some(body), Value::Object(extra)) = (body.as_object_mut(), extra) {
        body.extend(extra);
    }
    Ok(Json(body))
}

pub async fn get_progress(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let now = Utc::now();
    let config = state.config.current().await;
    let welcomed = progress::welcome(
        &state.db,
        me,
        config.economy.welcome_coins(),
        config.room_cards.sane().welcome,
        now,
    )
    .await?;
    if welcomed.money_moved {
        notify_wallet(&state, me).await;
    }
    let mut body = json!(progress::snapshot(&state.db, me, now).await?);
    // Only the first call after an account is made carries the welcome grant.
    if let (false, Some(body)) = (welcomed.grants.is_empty(), body.as_object_mut()) {
        body.insert("grants".into(), json!(welcomed.grants));
    }
    Ok(Json(body))
}

/// The 7-day loop. The old fields stay for builds that read only them.
pub async fn daily_claim(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let now = Utc::now();
    let (done, reward) = progress::claim_daily(&state.db, me, now).await?;
    let next = store::day_start(now) + Duration::days(1);
    answer(
        &state,
        me,
        now,
        &done,
        json!({
            "granted": { "coins": reward.coins, "room_cards": reward.room_cards },
            "next_claim_at": next,
        }),
    )
    .await
}

pub async fn open_chest(
    State(state): State<CarromState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let now = Utc::now();
    let done = progress::open_chest(&state.db, me, now).await?;
    answer(&state, me, now, &done, json!({})).await
}

#[derive(Debug, Deserialize)]
pub struct MissionClaim {
    pub id: String,
}

pub async fn claim_mission(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<MissionClaim>,
) -> Result<Json<Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let now = Utc::now();
    let done = progress::claim_mission(&state.db, me, &request.id, now).await?;
    answer(&state, me, now, &done, json!({})).await
}

#[derive(Debug, Deserialize)]
pub struct StageClaim {
    pub stage_id: String,
    #[serde(default)]
    pub shots: Vec<ShotInput>,
    /// The rules version the stage was played on, stamped when the win was
    /// queued; absent from builds before versions, which play rules 1. Never
    /// the `x-client-rules` header: a claim queued before an update still
    /// replays on the core it was played on.
    #[serde(default)]
    pub rules: Option<u32>,
}

/// Replays the stage on a fresh layout of the version it was played on, with
/// that version's core, and pays what the replay earned. The client's own
/// star count is never read.
pub async fn verify_stage(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<StageClaim>,
) -> Result<Json<Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let rules = Rules::named(request.rules).map_err(unsupported_rules)?;
    // What the stars pay comes from the live tables, which the stage must be
    // in; whether they were earned is the claim's own version's to say.
    let stage = challenge::journey()
        .stage(&request.stage_id)
        .ok_or_else(no_such_stage)?;
    // A replay is up to a stage's worth of full physics simulations: off the
    // async workers, so one long claim does not stall every socket.
    let (stage_id, shots) = (request.stage_id, request.shots);
    let replayed = tokio::task::spawn_blocking(move || rules.replay_stage(&stage_id, &shots))
        .await
        .map_err(|e| {
            tracing::error!(%e, "a stage replay did not finish");
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "something went wrong on our side",
            )
        })?;
    let replay = match replayed {
        Ok(replay) => replay,
        // The live tables have it, the claim's version does not.
        Err(StageRefusal::NoSuchStage) => return Err(no_such_stage()),
        Err(StageRefusal::BadShot {
            index,
            code,
            message,
        }) => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "bad_shot",
                format!("strike {index} was refused: {message}"),
            )
            .with("index", index)
            .with("reason", code));
        }
    };
    let stars = match replay.status {
        StageStatus::Won { stars } => stars,
        StageStatus::Failed { reason } => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_won",
                "those strikes do not win the stage",
            )
            .with("reason", reason));
        }
        // The strikes ran out before the stage was decided.
        StageStatus::Unfinished => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_won",
                "those strikes do not finish the stage",
            )
            .with("reason", "incomplete"));
        }
    };
    let now = Utc::now();
    let done = progress::record_stage(&state.db, me, stage, stars, now).await?;
    // `rules` is additive: the version whose core replayed the claim.
    answer(
        &state,
        me,
        now,
        &done,
        json!({ "stars": stars, "rules": replay.played_by }),
    )
    .await
}

fn no_such_stage() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no_such_stage", "no such stage")
}

#[derive(Debug, Deserialize)]
pub struct CheckpointClaim {
    pub stage_id: String,
}

pub async fn claim_checkpoint(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<CheckpointClaim>,
) -> Result<Json<Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let now = Utc::now();
    let done = progress::claim_checkpoint(&state.db, me, &request.stage_id, now).await?;
    answer(&state, me, now, &done, json!({})).await
}

/// api.md's report. Counts are taken as plain integers and clamped rather
/// than refused, so a phone with a counting bug still syncs its game.
#[derive(Debug, Deserialize)]
pub struct GameReport {
    pub local_id: String,
    pub kind: String,
    pub won: bool,
    #[serde(default)]
    pub pieces: i64,
    #[serde(default)]
    pub queens: i64,
    #[serde(default)]
    pub cushion_pots: i64,
    #[serde(default)]
    pub multi_pots: i64,
    #[serde(default)]
    pub clean_sweep: bool,
    #[serde(default)]
    pub shots: i64,
    /// Read by nothing: the computer's XP does not depend on its strength.
    #[serde(default)]
    pub computer_level: Option<i64>,
    /// Not in api.md's list: whether the player fouled. A win reported
    /// without it does not count as a clean win.
    #[serde(default)]
    pub fouled: Option<bool>,
}

fn replayed_or_fresh(reported: Reported) -> Done {
    match reported {
        Reported::Fresh(done) => done,
        Reported::Replayed(grants) => Done {
            grants,
            money_moved: false,
        },
    }
}

pub async fn report_game(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<GameReport>,
) -> Result<Json<Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let local_id = local_id(&request.local_id)?;
    let kind = match request.kind.as_str() {
        "computer" => OfflineKind::Computer,
        "pass_and_play" => OfflineKind::PassAndPlay,
        _ => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_kind",
                "kind is computer or pass_and_play; online games settle on the server",
            ));
        }
    };
    let game = OfflineGame::clamped(
        kind,
        request.won,
        request.pieces,
        request.queens,
        request.cushion_pots,
        request.multi_pots,
        request.clean_sweep,
        request.shots,
        request.fouled,
    );
    let now = Utc::now();
    let reported = progress::report_game(&state.db, me, local_id, &game, now).await?;
    answer(&state, me, now, &replayed_or_fresh(reported), json!({})).await
}

#[derive(Debug, Deserialize)]
pub struct CareerResult {
    pub local_id: String,
    pub event_id: String,
}

pub async fn career_result(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<CareerResult>,
) -> Result<Json<Value>, ApiError> {
    let me = current_user(&state, &headers).await?.id;
    let local_id = local_id(&request.local_id)?;
    let now = Utc::now();
    let reported = progress::career_result(&state.db, me, local_id, &request.event_id, now).await?;
    answer(&state, me, now, &replayed_or_fresh(reported), json!({})).await
}
