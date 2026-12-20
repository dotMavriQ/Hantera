//! One-time links (password resets and invites), the account log, and the password rules.
//!
//! Link tokens are 256-bit random values; only their SHA-256 is stored. Sessions and sign-in
//! throttling are Laravel's (the `sessions` table and the rate limiter).

use chrono::Duration;
use laravel::db::{self, FromRow};
use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::support::{AppResult, At};

/// A fresh random token, URL-safe.
#[must_use]
pub fn random_token() -> String {
    use base64::Engine;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[must_use]
pub fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

// ── One-time links ───────────────────────────────────────────────────────

/// Makes a reset or invite link token. Any earlier unused one of the same purpose stops working.
///
/// # Errors
/// On a database error.
pub async fn create_link(user_id: i64, purpose: &str, valid: Duration, now: At) -> AppResult<String> {
    let token = random_token();
    let token_hash = hash(&token);
    let expires = At(*now + valid);
    db::transaction(async |tx| {
        db::query!(
            tx,
            "UPDATE auth_tokens SET used_at = {now} WHERE user_id = {user_id} AND purpose = {purpose} AND used_at IS NULL"
        )
        .update()
        .await?;
        db::query!(
            tx,
            "INSERT INTO auth_tokens (user_id, purpose, token_hash, created_at, expires_at) \
             VALUES ({user_id}, {purpose}, {token_hash}, {now}, {expires})"
        )
        .insert()
        .await?;
        Ok(())
    })
    .await?;
    Ok(token)
}

/// Who a live link belongs to, and what it's for, without using it up.
///
/// # Errors
/// On a database error.
pub async fn peek_link(token: &str, now: At) -> AppResult<Option<(i64, String)>> {
    let token_hash = hash(token);
    db::query!(
        "SELECT user_id, purpose FROM auth_tokens WHERE token_hash = {token_hash} AND used_at IS NULL AND expires_at > {now}"
    )
    .select_one_as()
    .await
}

/// Uses a link up. Returns the user it belonged to, once; never again.
///
/// # Errors
/// On a database error.
pub async fn consume_link(token: &str, now: At) -> AppResult<Option<(i64, String)>> {
    let token_hash = hash(token);
    db::query!(
        "UPDATE auth_tokens SET used_at = {now} WHERE token_hash = {token_hash} AND used_at IS NULL AND expires_at > {now} \
         RETURNING user_id, purpose"
    )
    .update_returning_as()
    .await
}

/// Housekeeping: links that expired a month ago.
///
/// # Errors
/// On a database error.
pub async fn prune(now: At) -> AppResult<()> {
    let before = At(*now - Duration::days(30));
    db::query!("DELETE FROM auth_tokens WHERE expires_at < {before}").delete().await?;
    Ok(())
}

// ── Sessions (Laravel's table) ───────────────────────────────────────

/// Ends a person's sessions: all of them, or all but the one with id `keep`.
///
/// # Errors
/// On a database error.
pub async fn end_sessions(user_id: i64, keep: Option<&str>) -> AppResult<u64> {
    let keep = keep.unwrap_or("");
    db::query!("DELETE FROM sessions WHERE user_id = {user_id} AND id != {keep}").delete().await
}

/// A signed-in device, from Laravel's sessions table.
#[derive(Debug, Clone, FromRow)]
pub struct DeviceSession {
    pub id: String,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub last_activity: laravel::time::Timestamp,
}

impl DeviceSession {
    #[must_use]
    pub fn last_seen(&self) -> At {
        At(chrono::DateTime::from_timestamp(self.last_activity.as_second(), 0).unwrap_or_default())
    }
}

/// # Errors
/// On a database error.
pub async fn sessions_of(user_id: i64) -> AppResult<Vec<DeviceSession>> {
    db::query!(
        "SELECT id, ip_address, user_agent, last_activity FROM sessions WHERE user_id = {user_id} \
         ORDER BY last_activity DESC"
    )
    .select_as()
    .await
}

/// Ends one of a person's sessions, named by its public handle. Was there one?
///
/// # Errors
/// On a database error.
pub async fn end_session(user_id: i64, handle: &str) -> AppResult<bool> {
    for session in sessions_of(user_id).await? {
        if hash(&session.id)[..16] == *handle {
            let id = session.id;
            return Ok(db::query!("DELETE FROM sessions WHERE id = {id} AND user_id = {user_id}").delete().await? > 0);
        }
    }
    Ok(false)
}

// ── Account log ──────────────────────────────────────────────────────────

/// # Errors
/// On a database error.
pub async fn audit(user_id: Option<i64>, event: &str, ip: &str, detail: &str, now: At) -> AppResult<()> {
    db::query!(
        "INSERT INTO audit_log (user_id, event, ip, detail, at) VALUES ({user_id}, {event}, {ip}, {detail}, {now})"
    )
    .insert()
    .await?;
    Ok(())
}

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct AuditEntry {
    pub event: String,
    pub ip: String,
    pub detail: String,
    pub at: At,
}

/// # Errors
/// On a database error.
pub async fn audit_of(user_id: i64, limit: i64) -> AppResult<Vec<AuditEntry>> {
    db::query!(
        "SELECT event, ip, detail, at FROM audit_log WHERE user_id = {user_id} ORDER BY at DESC, id DESC LIMIT {limit}"
    )
    .select_as()
    .await
}

// ── Passwords ────────────────────────────────────────────────────────────

/// Hantera 1 stored Argon2id hashes. Laravel hashes with bcrypt, so a Hantera 1 hash is checked
/// here once, at the person's next sign-in, and then replaced with a bcrypt one.
#[must_use]
pub fn is_argon2(hash: &str) -> bool {
    hash.starts_with("$argon2")
}

#[must_use]
pub fn verify_argon2(password: &str, hash: &str) -> bool {
    use argon2::{Argon2, PasswordHash, PasswordVerifier};
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

pub const MIN_PASSWORD: usize = 10;

/// Why a new password won't do, if it won't.
#[must_use]
pub fn password_problem(password: &str, email: &str, name: &str) -> Option<&'static str> {
    let p = password.trim();
    let lower = p.to_lowercase();
    if p.chars().count() < MIN_PASSWORD {
        return Some("Use at least 10 characters.");
    }
    if p.len() > 72 {
        return Some("That's longer than Hantera accepts (72 bytes at most).");
    }
    let local = email.split('@').next().unwrap_or("").to_lowercase();
    if (local.chars().count() >= 3 && lower.contains(&local))
        || (name.len() >= 3 && lower.contains(&name.to_lowercase()))
    {
        return Some("Don't use your name or email address in it.");
    }
    if p.chars().collect::<std::collections::HashSet<_>>().len() < 4 {
        return Some("That's too repetitive.");
    }
    const COMMON: [&str; 12] = [
        "password",
        "1234567890",
        "qwertyuiop",
        "letmein",
        "iloveyou",
        "hantera",
        "welcome",
        "admin",
        "abc123",
        "qwerty123",
        "passw0rd",
        "123456789",
    ];
    if COMMON.iter().any(|c| lower.contains(c)) {
        return Some("That one is too easy to guess.");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hantera_1_hashes_verify() {
        use argon2::{Argon2, PasswordHasher, password_hash::SaltString};
        let salt = SaltString::generate(&mut argon2::password_hash::rand_core::OsRng);
        let h = Argon2::default().hash_password(b"correct horse battery", &salt).unwrap().to_string();
        assert!(is_argon2(&h));
        assert!(verify_argon2("correct horse battery", &h));
        assert!(!verify_argon2("wrong", &h));
        assert!(!verify_argon2("x", "!"), "an unusable hash never verifies");
    }

    #[test]
    fn password_rules() {
        assert!(password_problem("short", "a@b.c", "Ann").is_some());
        assert!(password_problem("alexander-is-great", "alexander@x.y", "Alexander").is_some());
        assert!(password_problem("aaaaaaaaaaaa", "a@b.c", "Ann").is_some());
        assert!(password_problem("mypassword99", "a@b.c", "Ann").is_some());
        assert!(password_problem("tram 28 to Graça", "a@b.c", "Ann").is_none());
    }

    #[test]
    fn tokens_are_random_and_hashed() {
        let (a, b) = (random_token(), random_token());
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
        assert_eq!(hash(&a).len(), 64);
        assert_ne!(hash(&a), a);
    }
}
