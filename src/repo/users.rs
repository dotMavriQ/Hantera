//! People in the household. Reads go through the `User` model; the few writes are plain SQL.

use chrono::Duration;
use laravel::db;
use laravel::hash::PasswordHash;

use crate::domain::{COLORS, CardPrefs};
use crate::models::User;
use crate::support::{AppError, AppResult, At};

/// # Errors
/// On a database error.
pub async fn team() -> AppResult<Vec<User>> {
    User::query().order_by(User::id.asc()).get().await
}

/// # Errors
/// On a database error.
pub async fn by_id(id: i64) -> AppResult<Option<User>> {
    User::find(id).await
}

/// # Errors
/// On a database error.
pub async fn by_email(email: &str) -> AppResult<Option<User>> {
    let email = email.trim().to_lowercase();
    User::query().filter(User::email.eq(&email)).first().await
}

/// # Errors
/// On a database error.
pub async fn by_pid(pid: &str) -> AppResult<Option<User>> {
    User::query().filter(User::pid.eq(pid)).first().await
}

/// Adds someone to the team, without a password (they set one from the invite).
///
/// # Errors
/// When the address is taken or doesn't look like one, or on a database error.
pub async fn create(email: &str, name: &str, color: &str, now: At) -> AppResult<User> {
    let email = email.trim().to_lowercase();
    if !email.contains('@') || email.len() > 254 {
        return Err(AppError::invalid("That doesn't look like an email address.").into());
    }
    let name = crate::domain::text::title(name, 60).ok_or_else(|| AppError::invalid("A name, please."))?;
    let color = if COLORS.contains(&color) { color } else { "aqua" };
    if by_email(&email).await?.is_some() {
        return Err(AppError::invalid("Someone already uses that address.").into());
    }
    let pid = uuid::Uuid::new_v4().to_string();
    let id = db::query!(
        "INSERT INTO users (pid, email, name, color, created_at, updated_at) \
         VALUES ({pid}, {email}, {name}, {color}, {now}, {now}) RETURNING id"
    )
    .insert_returning_id()
    .await?
    .ok_or(AppError::NotFound)?;
    by_id(id).await?.ok_or_else(|| AppError::NotFound.into())
}

/// # Errors
/// On a database error.
pub async fn set_password(id: i64, hash: &PasswordHash, now: At) -> AppResult<()> {
    db::query!("UPDATE users SET password = {hash}, updated_at = {now} WHERE id = {id}")
        .update()
        .await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn set_card_prefs(id: i64, prefs: &CardPrefs, now: At) -> AppResult<()> {
    let prefs = serde_json::to_string(prefs)?;
    db::query!("UPDATE users SET card_prefs = {prefs}, updated_at = {now} WHERE id = {id}")
        .update()
        .await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn set_theme(id: i64, theme: &str, now: At) -> AppResult<()> {
    let theme = match theme {
        "light" => "light",
        "dark" => "dark",
        _ => "auto",
    };
    db::query!("UPDATE users SET theme = {theme}, updated_at = {now} WHERE id = {id}")
        .update()
        .await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn set_second_tab(id: i64, tab: &str, now: At) -> AppResult<()> {
    let tab = if tab == "lists" { "lists" } else { "week" };
    db::query!("UPDATE users SET second_tab = {tab}, updated_at = {now} WHERE id = {id}")
        .update()
        .await?;
    Ok(())
}

/// # Errors
/// For an unknown timezone, or on a database error.
pub async fn set_timezone(id: i64, tz: &str, now: At) -> AppResult<()> {
    if tz.parse::<chrono_tz::Tz>().is_err() {
        return Err(AppError::invalid("That isn't a timezone Hantera knows.").into());
    }
    db::query!("UPDATE users SET timezone = {tz}, updated_at = {now} WHERE id = {id}")
        .update()
        .await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn set_avatar(id: i64, webp: Option<Vec<u8>>, now: At) -> AppResult<()> {
    let version = webp.as_ref().map(|bytes| {
        use sha2::Digest;
        hex::encode(&sha2::Sha256::digest(bytes)[..6])
    });
    db::query!(
        "UPDATE users SET avatar = {webp}, avatar_version = {version}, updated_at = {now} WHERE id = {id}"
    )
    .update()
    .await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn avatar(pid: &str) -> AppResult<Option<Vec<u8>>> {
    let row = db::query!("SELECT avatar FROM users WHERE pid = {pid}").select_one().await?;
    match row {
        Some(row) => Ok(row.try_get::<Option<Vec<u8>>>("avatar")?),
        None => Ok(None),
    }
}

/// Removes someone and everything that is only theirs.
///
/// # Errors
/// On a database error.
pub async fn delete(id: i64) -> AppResult<()> {
    db::query!("DELETE FROM users WHERE id = {id}").delete().await?;
    Ok(())
}

/// How long an invite link stays valid.
#[must_use]
pub fn invite_validity() -> Duration {
    Duration::days(7)
}
