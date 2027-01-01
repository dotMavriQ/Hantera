//! Push subscriptions, notification preferences and the sent-notification log.

use serde::Deserialize;

use laravel::db::{self, FromRow};

use crate::support::{AppError, AppResult, At};

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct Subscription {
    pub id: i64,
    pub user_id: i64,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub user_agent: String,
    pub created_at: At,
    pub last_success_at: Option<At>,
    pub last_error: Option<String>,
    pub failures: i64,
}

/// What `PushSubscription.toJSON()` gives in the browser.
#[derive(Debug, Deserialize, serde::Serialize)]
pub struct SubscriptionJson {
    pub endpoint: String,
    pub keys: Keys,
}

#[derive(Debug, Deserialize, serde::Serialize)]
pub struct Keys {
    pub p256dh: String,
    pub auth: String,
}

/// Push services Hantera will deliver to. Anything else is refused, so a subscription
/// can't turn the server into a tool for requesting arbitrary URLs.
/// ntfy.sh is a UnifiedPush server, for Android phones without Google's push service.
const PUSH_HOSTS: [&str; 5] = [
    "fcm.googleapis.com",
    "push.services.mozilla.com",
    "web.push.apple.com",
    "notify.windows.com",
    "ntfy.sh",
];

#[must_use]
pub fn endpoint_allowed(endpoint: &str) -> bool {
    let Some(rest) = endpoint.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("");
    !host.is_empty()
        && endpoint.len() <= 1024
        && PUSH_HOSTS
            .iter()
            .any(|h| host == *h || host.ends_with(&format!(".{h}")))
}

/// Saves (or moves to this person) a browser's subscription.
///
/// # Errors
/// For an endpoint that isn't a known push service, or keys that don't decode.
pub async fn save(
    user_id: i64,
    s: &SubscriptionJson,
    user_agent: &str,
    now: At,
) -> AppResult<()> {
    if !endpoint_allowed(&s.endpoint) {
        return Err(AppError::invalid("That push service isn't supported.").into());
    }
    crate::push::decode_keys(&s.keys.p256dh, &s.keys.auth)
        .map_err(|_| AppError::invalid("That subscription's keys don't work."))?;
    { let b4 = user_agent.chars().take(300).collect::<String>(); db::query!("INSERT INTO push_subscriptions (user_id, endpoint, p256dh, auth, user_agent, created_at) VALUES ({user_id},{s.endpoint},{s.keys.p256dh},{s.keys.auth},{b4},{now}) ON CONFLICT (endpoint) DO UPDATE SET user_id = excluded.user_id, p256dh = excluded.p256dh, auth = excluded.auth, user_agent = excluded.user_agent, failures = 0, last_error = NULL").insert().await }?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn remove(user_id: i64, endpoint: &str) -> AppResult<()> {
    db::query!("DELETE FROM push_subscriptions WHERE user_id = {user_id} AND endpoint = {endpoint}").delete().await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn remove_by_id(user_id: i64, id: i64) -> AppResult<()> {
    db::query!("DELETE FROM push_subscriptions WHERE user_id = {user_id} AND id = {id}").delete().await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn of_user(user_id: i64) -> AppResult<Vec<Subscription>> {
    Ok(db::query!("SELECT id, user_id, endpoint, p256dh, auth, user_agent, created_at, last_success_at, last_error, failures FROM push_subscriptions WHERE user_id = {user_id} ORDER BY created_at").select_as().await?)
}

/// # Errors
/// On a database error.
pub async fn delivered(id: i64, now: At) -> AppResult<()> {
    db::query!("UPDATE push_subscriptions SET last_success_at = {now}, failures = 0, last_error = NULL WHERE id = {id}").update().await?;
    Ok(())
}

/// A failed delivery. After five in a row the subscription is considered dead and removed.
///
/// # Errors
/// On a database error.
pub async fn failed(id: i64, error: &str) -> AppResult<()> {
    { let b0 = error.chars().take(300).collect::<String>(); db::query!("UPDATE push_subscriptions SET failures = failures + 1, last_error = {b0} WHERE id = {id}").update().await }?;
    db::query!("DELETE FROM push_subscriptions WHERE id = {id} AND failures >= 5").delete().await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn gone(id: i64) -> AppResult<()> {
    db::query!("DELETE FROM push_subscriptions WHERE id = {id}").delete().await?;
    Ok(())
}

// ── Preferences ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct Prefs {
    pub morning: bool,
    pub morning_hour: i64,
    pub evening: bool,
    pub evening_hour: i64,
    pub tasks_due: bool,
    pub team_activity: bool,
    pub list_activity: bool,
    pub weekly_recap: bool,
    pub quiet_start: i64,
    pub quiet_end: i64,
    /// Smart reminders a day: "off", "gentle", "normal" or "firm".
    pub nudges: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            morning: true,
            morning_hour: 8,
            evening: true,
            evening_hour: 20,
            tasks_due: true,
            team_activity: false,
            list_activity: true,
            weekly_recap: true,
            quiet_start: 22,
            quiet_end: 7,
            nudges: "gentle".into(),
        }
    }
}

impl Prefs {
    /// Inside quiet hours (start inclusive, end exclusive; may wrap past midnight).
    #[must_use]
    pub fn is_quiet(&self, hour: u32) -> bool {
        let h = i64::from(hour);
        let (s, e) = (self.quiet_start, self.quiet_end);
        match s.cmp(&e) {
            std::cmp::Ordering::Equal => false,
            std::cmp::Ordering::Less => h >= s && h < e,
            std::cmp::Ordering::Greater => h >= s || h < e,
        }
    }
}

/// # Errors
/// On a database error.
pub async fn prefs(user_id: i64) -> AppResult<Prefs> {
    Ok(db::query!("SELECT morning, morning_hour, evening, evening_hour, tasks_due, team_activity, list_activity, weekly_recap, quiet_start, quiet_end, nudges FROM notification_prefs WHERE user_id = {user_id}").select_one_as().await?
    .unwrap_or_default())
}

/// # Errors
/// On a database error.
pub async fn save_prefs(user_id: i64, p: &Prefs) -> AppResult<()> {
    { let b2 = p.morning_hour.clamp(0, 23); let b4 = p.evening_hour.clamp(0, 23); let b9 = p.quiet_start.clamp(0, 23); let b10 = p.quiet_end.clamp(0, 23); let b11 = p.nudges.as_str(); db::query!("INSERT INTO notification_prefs (user_id, morning, morning_hour, evening, evening_hour, tasks_due, team_activity, list_activity, weekly_recap, quiet_start, quiet_end, nudges) VALUES ({user_id},{p.morning},{b2},{p.evening},{b4},{p.tasks_due},{p.team_activity},{p.list_activity},{p.weekly_recap},{b9},{b10},{b11}) ON CONFLICT (user_id) DO UPDATE SET morning = excluded.morning, morning_hour = excluded.morning_hour, evening = excluded.evening, evening_hour = excluded.evening_hour, tasks_due = excluded.tasks_due, team_activity = excluded.team_activity, list_activity = excluded.list_activity, weekly_recap = excluded.weekly_recap, quiet_start = excluded.quiet_start, quiet_end = excluded.quiet_end, nudges = excluded.nudges").insert().await }?;
    Ok(())
}

// ── The log ──────────────────────────────────────────────────────────────

/// Claims a notification slot. `false` when this (user, kind, key) was already claimed:
/// the caller must then not send. This is what makes the scheduler exactly-once.
///
/// # Errors
/// On a database error.
#[allow(clippy::too_many_arguments)]
pub async fn claim(
    user_id: i64,
    kind: &str,
    key: &str,
    title: &str,
    body: &str,
    url: &str,
    now: At,
) -> AppResult<Option<i64>> {
    Ok(db::query!("INSERT INTO notifications (user_id, kind, dedupe_key, title, body, url, status, created_at) VALUES ({user_id},{kind},{key},{title},{body},{url},'queued',{now}) ON CONFLICT (user_id, kind, dedupe_key) DO NOTHING RETURNING id").insert_returning_as().await?)
}

/// # Errors
/// On a database error.
pub async fn finish(id: i64, status: &str, delivered: i64) -> AppResult<()> {
    db::query!("UPDATE notifications SET status = {status}, delivered = {delivered} WHERE id = {id}").update().await?;
    Ok(())
}

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct Sent {
    pub kind: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub delivered: i64,
    pub created_at: At,
}

/// # Errors
/// On a database error.
pub async fn recent(user_id: i64, limit: i64) -> AppResult<Vec<Sent>> {
    Ok(db::query!("SELECT kind, title, body, status, delivered, created_at FROM notifications WHERE user_id = {user_id} ORDER BY created_at DESC, id DESC LIMIT {limit}").select_as().await?)
}

// ── Server settings ──────────────────────────────────────────────────────

/// # Errors
/// On a database error.
pub async fn setting(key: &str) -> AppResult<Option<String>> {
    Ok(
        db::query!("SELECT value FROM settings WHERE key = {key}").select_one_as().await?,
    )
}

/// # Errors
/// On a database error.
pub async fn set_setting(key: &str, value: &str) -> AppResult<()> {
    db::query!("INSERT INTO settings (key, value) VALUES ({key}, {value}) ON CONFLICT (key) DO UPDATE SET value = excluded.value").insert().await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn set_setting_tx(
    tx: &mut db::Transaction<'_>,
    key: &str,
    value: &str,
) -> AppResult<()> {
    db::query!(tx, "INSERT INTO settings (key, value) VALUES ({key}, {value}) ON CONFLICT (key) DO UPDATE SET value = excluded.value").insert().await?;
    Ok(())
}

// ── Smart reminders ──────────────────────────────────────────────────────

/// Notes which card a claimed reminder is about.
///
/// # Errors
/// On a database error.
pub async fn set_card(id: i64, card_id: i64) -> AppResult<()> {
    db::query!("UPDATE notifications SET card_id = {card_id} WHERE id = {id}").update().await?;
    Ok(())
}

/// Smart reminders sent to `user_id` since `since`: (card, when).
///
/// # Errors
/// On a database error.
pub async fn smart_since(user_id: i64, since: At) -> AppResult<Vec<(Option<i64>, At)>> {
    Ok(db::query!("SELECT card_id, created_at FROM notifications WHERE user_id = {user_id} AND kind = 'smart' AND created_at >= {since} ORDER BY created_at").select_as().await?)
}

/// One reminder of `user_id`'s, with the card it was about.
///
/// # Errors
/// On a database error.
pub async fn smart_card(user_id: i64, id: i64) -> AppResult<Option<i64>> {
    let row: Option<(Option<i64>,)> = db::query!("SELECT card_id FROM notifications WHERE id = {id} AND user_id = {user_id} AND kind IN ('smart', 'smart-test', 'at')").select_one_as().await?;
    Ok(row.and_then(|r| r.0))
}

/// No reminders about `card_id` today until `until` (`None`: for the rest of the day).
///
/// # Errors
/// On a database error.
pub async fn hold(user_id: i64, card_id: i64, day: crate::support::Day, until: Option<At>) -> AppResult<()> {
    db::query!("INSERT INTO nudge_holds (user_id, card_id, day, until) VALUES ({user_id},{card_id},{day},{until}) ON CONFLICT (user_id, card_id, day) DO UPDATE SET until = excluded.until").insert().await?;
    Ok(())
}

/// Cards on hold for `user_id` right now.
///
/// # Errors
/// On a database error.
pub async fn held(user_id: i64, day: crate::support::Day, now: At) -> AppResult<Vec<i64>> {
    let rows: Vec<(i64,)> = db::query!("SELECT card_id FROM nudge_holds WHERE user_id = {user_id} AND day = {day} AND (until IS NULL OR until > {now})").select_as().await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_push_services() {
        assert!(endpoint_allowed("https://fcm.googleapis.com/fcm/send/abc"));
        assert!(endpoint_allowed(
            "https://updates.push.services.mozilla.com/wpush/v2/abc"
        ));
        assert!(endpoint_allowed("https://web.push.apple.com/QK"));
        assert!(endpoint_allowed("https://ntfy.sh/upAbC123?up=1"));
        assert!(!endpoint_allowed("https://ntfy.sh.evil.com/up"));
        assert!(!endpoint_allowed("http://fcm.googleapis.com/x"));
        assert!(!endpoint_allowed("https://localhost/x"));
        assert!(!endpoint_allowed("https://169.254.169.254/latest"));
        assert!(!endpoint_allowed("https://fcm.googleapis.com.evil.com/x"));
    }

    #[test]
    fn quiet_hours_wrap_midnight() {
        let p = Prefs::default(); // 22–7
        assert!(p.is_quiet(23) && p.is_quiet(0) && p.is_quiet(6));
        assert!(!p.is_quiet(7) && !p.is_quiet(21));
        let day = Prefs {
            quiet_start: 13,
            quiet_end: 15,
            ..Prefs::default()
        };
        assert!(day.is_quiet(14) && !day.is_quiet(15));
        let none = Prefs {
            quiet_start: 0,
            quiet_end: 0,
            ..Prefs::default()
        };
        assert!(!none.is_quiet(3));
    }
}
