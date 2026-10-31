//! Profile customization (`PATCH /me`): a display name and an avatar from the
//! game's shipped set (`avatar_01` .. `avatar_24`).

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::CarromState;
use super::api::current_user;
use crate::api::{ApiError, ApiJson};
use crate::auth::jwt::AgeBracket;
use crate::store::StoreError;

/// How many avatars the game ships.
pub const AVATARS: u32 = 24;
/// A short list of words no display name may contain, matched case-insensitively.
/// Kept small on purpose; the report form catches what it misses.
const BLOCKED: &[&str] = &[
    "admin",
    "moderator",
    "official",
    "support",
    "fuck",
    "shit",
    "bitch",
    "bastard",
    "slut",
    "whore",
    "nigger",
    "rape",
    "sex",
    "porn",
    "thevdiya",
    "otha",
    "punda",
    "sunni",
    "madarchod",
    "bhenchod",
    "chutiya",
    "randi",
    "gandu",
];

#[derive(Debug, Deserialize)]
pub struct ProfileRequest {
    pub display_name: Option<String>,
    pub avatar: Option<String>,
}

/// Checks a display name: 3–16 characters of letters (any script), digits,
/// spaces and `._-`, starting with a letter or digit, nothing blocked.
pub fn check_name(name: &str) -> Result<String, &'static str> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = name.chars().count();
    if !(3..=16).contains(&count) {
        return Err("a name is 3 to 16 characters");
    }
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || " ._-".contains(c) || is_mark(c))
    {
        return Err("letters, numbers, spaces and . _ - only");
    }
    if !name.chars().next().is_some_and(char::is_alphanumeric) {
        return Err("start with a letter or a number");
    }
    let lower = name.to_lowercase();
    if BLOCKED.iter().any(|w| lower.contains(w)) {
        return Err("please choose another name");
    }
    Ok(name)
}

/// Combining marks: Tamil, Hindi and other Indic names need their vowel signs.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0900..=0x0DFF)
}

#[must_use]
pub fn valid_avatar(avatar: &str) -> bool {
    avatar
        .strip_prefix("avatar_")
        .filter(|n| n.len() == 2)
        .and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|n| (1..=AVATARS).contains(&n))
}

pub async fn avatar(pool: &PgPool, user: Uuid) -> Result<Option<String>, StoreError> {
    let row: Option<(String,)> = sqlx::query_as("select avatar from profiles where user_id = $1")
        .bind(user)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(a,)| a))
}

pub async fn update(
    State(state): State<CarromState>,
    headers: HeaderMap,
    ApiJson(request): ApiJson<ProfileRequest>,
) -> Result<Json<Value>, ApiError> {
    let user = current_user(&state, &headers).await?;
    if let Some(name) = &request.display_name {
        // Children's accounts keep the name the game gave them: no free text.
        if matches!(user.age_bracket, AgeBracket::Under13) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "name_locked",
                "names can't be changed on this account",
            ));
        }
        let name = check_name(name)
            .map_err(|why| ApiError::new(StatusCode::BAD_REQUEST, "bad_name", why))?;
        sqlx::query("update users set display_name = $2 where id = $1")
            .bind(user.id)
            .bind(&name)
            .execute(&state.db)
            .await
            .map_err(StoreError::from)?;
    }
    if let Some(avatar) = &request.avatar {
        if !valid_avatar(avatar) {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_avatar",
                "pick one of the game's avatars",
            ));
        }
        sqlx::query(
            "insert into profiles (user_id, avatar) values ($1, $2) \
             on conflict (user_id) do update set avatar = excluded.avatar, updated_at = now()",
        )
        .bind(user.id)
        .bind(avatar)
        .execute(&state.db)
        .await
        .map_err(StoreError::from)?;
    }
    let fresh = crate::store::user(&state.db, user.id)
        .await?
        .ok_or_else(|| {
            ApiError::new(StatusCode::UNAUTHORIZED, "no_such_user", "unknown account")
        })?;
    Ok(Json(json!({
        "user": super::api::UserView::from(fresh),
        "avatar": avatar(&state.db, user.id).await?,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_rules_and_allow_indian_scripts() {
        assert_eq!(
            check_name("  Vicky   S "),
            Ok("Vicky S".to_string()),
            "spaces are tidied"
        );
        assert!(
            check_name("செல்வி").is_ok(),
            "Tamil with its vowel signs is a name"
        );
        assert!(check_name("अर्जुन").is_ok(), "so is Hindi");
        assert!(check_name("ab").is_err(), "too short");
        assert!(check_name("a".repeat(17).as_str()).is_err(), "too long");
        assert!(
            check_name("_vicky").is_err(),
            "must start with a letter or digit"
        );
        assert!(check_name("vicky<script>").is_err(), "no symbols");
        assert!(check_name("TheAdmin").is_err(), "no impersonating staff");
    }

    #[test]
    fn only_the_shipped_avatars_can_be_picked() {
        assert!(valid_avatar("avatar_01") && valid_avatar("avatar_24"));
        assert!(
            !valid_avatar("avatar_00")
                && !valid_avatar("avatar_25")
                && !valid_avatar("avatar_1")
                && !valid_avatar("mentor")
        );
    }
}
