//! Personal access tokens for the JSON API.
//!
//! A token is `hantera_` plus 256 random bits, shown once when it's made. Only its SHA-256 is
//! stored, with the last four characters as a hint. A token acts as its person, with exactly
//! what they could do in the app, until it's revoked or their password changes.

use chrono::Duration;
use laravel::db::{self, FromRow};

use crate::domain::text;
use crate::repo::auth::{hash, random_token};
use crate::support::{AppError, AppResult, At};

/// What every token starts with, so it's easy to recognise (and for secret scanners to find).
pub const PREFIX: &str = "hantera_";

/// Enough for a person's scripts and devices; more is a sign something is leaking them.
pub const MAX_PER_USER: i64 = 20;

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct ApiToken {
    pub id: i64,
    pub name: String,
    pub hint: String,
    pub created_at: At,
    pub last_used_at: Option<At>,
}

/// Makes a token for `user_id` and returns it with its plain value, which is never stored.
///
/// # Errors
/// For an empty name, or when the person already has [`MAX_PER_USER`] live tokens.
pub async fn create(user_id: i64, name: &str, now: At) -> AppResult<(ApiToken, String)> {
    let name = text::title(name, 60).ok_or_else(|| AppError::invalid("Give the token a name, such as \"laptop\"."))?;
    let token = format!("{PREFIX}{}", random_token());
    let token_hash = hash(&token);
    let hint: String = token.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    let mut tx = crate::support::begin_write().await?;
    let live: i64 = db::query!(&mut tx, "SELECT COUNT(*) FROM api_tokens WHERE user_id = {user_id} AND revoked_at IS NULL")
        .select_one_as()
        .await
        .and_then(|row| row.ok_or_else(|| AppError::NotFound.into()))?;
    if live >= MAX_PER_USER {
        tx.rollback().await?;
        return Err(AppError::invalid(format!("That's {MAX_PER_USER} tokens already. Revoke one you no longer use first.")).into());
    }
    let id: i64 = db::query!(
        &mut tx,
        "INSERT INTO api_tokens (user_id, name, token_hash, hint, created_at) VALUES ({user_id}, {name}, {token_hash}, {hint}, {now}) RETURNING id"
    )
    .insert_returning_as()
    .await
    .and_then(|row| row.ok_or_else(|| AppError::NotFound.into()))?;
    tx.commit().await?;
    Ok((ApiToken { id, name, hint, created_at: now, last_used_at: None }, token))
}

/// The person's live tokens, newest first.
///
/// # Errors
/// On a database error.
pub async fn of_user(user_id: i64) -> AppResult<Vec<ApiToken>> {
    db::query!(
        "SELECT id, name, hint, created_at, last_used_at FROM api_tokens WHERE user_id = {user_id} AND revoked_at IS NULL ORDER BY created_at DESC, id DESC"
    )
    .select_as()
    .await
}

/// Stops one of the person's tokens working. Someone else's token is simply not found.
///
/// # Errors
/// `NotFound` when it isn't theirs or is already revoked.
pub async fn revoke(user_id: i64, id: i64, now: At) -> AppResult<String> {
    let name: Option<String> = db::query!(
        "UPDATE api_tokens SET revoked_at = {now} WHERE id = {id} AND user_id = {user_id} AND revoked_at IS NULL RETURNING name"
    )
    .insert_returning_as()
    .await?;
    name.ok_or_else(|| AppError::NotFound.into())
}

/// Stops every token of the person working (a new password does this).
///
/// # Errors
/// On a database error.
pub async fn revoke_all(user_id: i64, now: At) -> AppResult<u64> {
    db::query!("UPDATE api_tokens SET revoked_at = {now} WHERE user_id = {user_id} AND revoked_at IS NULL")
        .update()
        .await
}

/// Whose live token this is, if anyone's. Notes the use, at most once a minute per token.
///
/// # Errors
/// On a database error.
pub async fn owner(token: &str, now: At) -> AppResult<Option<i64>> {
    if !token.starts_with(PREFIX) || token.len() > 200 {
        return Ok(None);
    }
    let token_hash = hash(token);
    let found: Option<(i64, i64)> = db::query!(
        "SELECT id, user_id FROM api_tokens WHERE token_hash = {token_hash} AND revoked_at IS NULL"
    )
    .select_one_as()
    .await?;
    let Some((id, user_id)) = found else {
        return Ok(None);
    };
    let stale = At(*now - Duration::minutes(1));
    db::query!(
        "UPDATE api_tokens SET last_used_at = {now} WHERE id = {id} AND (last_used_at IS NULL OR last_used_at < {stale})"
    )
    .update()
    .await?;
    Ok(Some(user_id))
}
