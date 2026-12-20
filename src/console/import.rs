//! `hantera:import <file>`: brings a Hantera 1 database over. Every person (passwords keep
//! working), card, subtask, check, finished task, list and item, with their ids, in one
//! transaction. Then it checks its own work: row counts and every person's points must match
//! the source exactly, or nothing is kept.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, SubsecRound, Utc};
use laravel::config::database::ConnectionConfig;
use laravel::console::{Console, command};
use laravel::container::Inject;
use laravel::db::{self, DatabaseManager, Row};

use crate::domain::{COLORS, recurrence::Recurrence, text};
use crate::support::{At, Day};

/// Reads either of Hantera 1's timestamp styles: "2026-10-23 15:37:04" (SQLite's
/// CURRENT_TIMESTAMP, UTC) or RFC 3339 with nanoseconds. Kept to the second.
fn ts(raw: Option<String>) -> laravel::Result<Option<At>> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    if let Ok(t) = DateTime::parse_from_rfc3339(&s) {
        return Ok(Some(At(t.with_timezone(&Utc).trunc_subsecs(0))));
    }
    for fmt in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S%.f"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(&s, fmt) {
            return Ok(Some(At(t.and_utc().trunc_subsecs(0))));
        }
    }
    if let Ok(t) = DateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S%.f %:z") {
        return Ok(Some(At(t.with_timezone(&Utc).trunc_subsecs(0))));
    }
    Err(laravel::Error::msg(format!("unreadable timestamp {s:?}")))
}

fn ts_req(raw: Option<String>) -> laravel::Result<At> {
    ts(raw)?.ok_or_else(|| laravel::Error::msg("missing timestamp"))
}

fn date(raw: Option<String>) -> laravel::Result<Option<Day>> {
    raw.filter(|s| !s.trim().is_empty())
        .map(|s| {
            NaiveDate::parse_from_str(s.get(..10).unwrap_or(&s), "%Y-%m-%d")
                .map(Day)
                .map_err(|e| laravel::Error::msg(format!("bad date {s:?}: {e}")))
        })
        .transpose()
}

fn s(row: &Row, col: &str) -> Option<String> {
    row.try_get::<Option<String>>(col).ok().flatten()
}

fn i(row: &Row, col: &str) -> Option<i64> {
    row.try_get::<Option<i64>>(col).ok().flatten()
}

fn b(row: &Row, col: &str) -> bool {
    i(row, col).unwrap_or(0) != 0
}

/// Hantera 1 stored pids as 16-byte blobs.
fn pid(row: &Row) -> String {
    if let Ok(Some(bytes)) = row.try_get::<Option<Vec<u8>>>("pid") {
        if let Ok(u) = uuid::Uuid::from_slice(&bytes) {
            return u.to_string();
        }
        if let Ok(u) = std::str::from_utf8(&bytes).map(uuid::Uuid::parse_str) {
            if let Ok(u) = u {
                return u.to_string();
            }
        }
    }
    if let Some(u) = s(row, "pid").and_then(|t| uuid::Uuid::parse_str(&t).ok()) {
        return u.to_string();
    }
    uuid::Uuid::new_v4().to_string()
}

fn ensure(ok: bool, message: impl FnOnce() -> String) -> laravel::Result<()> {
    if ok { Ok(()) } else { Err(laravel::Error::msg(message())) }
}

/// Import a Hantera 1 database into this (empty) one.
#[command("hantera:import")]
#[allow(clippy::too_many_lines)]
pub async fn import(
    /// The Hantera 1 SQLite file (a nightly backup works).
    source: std::path::PathBuf,
    /// Timezone for people Hantera 1 had none for.
    #[arg(long, default_value = "Europe/Lisbon")]
    timezone: String,
    database: Inject<DatabaseManager>,
    console: &mut Console,
) -> laravel::Result<()> {
    let users_now: i64 = db::query!("SELECT COUNT(*) FROM users").scalar().await?.unwrap_or(0);
    ensure(users_now == 0, || "the database already has people in it; import into a fresh one".into())?;
    ensure(source.is_file(), || format!("{} isn't a file", source.display()))?;

    let src = database.connect(ConnectionConfig::new(format!(
        "sqlite://{}?mode=ro&immutable=1",
        source.display()
    )))?;
    let has_tz: bool = db::query!(src, "SELECT COUNT(*) > 0 FROM pragma_table_info('users') WHERE name = 'timezone'")
        .scalar()
        .await?
        .unwrap_or(false);
    let mut tx = crate::support::begin_write().await?;

    // ── People ───────────────────────────────────────────────────────────
    for u in db::query!(src, "SELECT * FROM users ORDER BY id").select().await? {
        let (id, pid, name) = (i(&u, "id"), pid(&u), s(&u, "name"));
        let email = s(&u, "email").map(|e| e.trim().to_lowercase());
        let password = s(&u, "password").filter(|p| p.starts_with("$argon2") || p.starts_with("$2"));
        let color = s(&u, "color").filter(|c| COLORS.contains(&c.as_str())).unwrap_or_else(|| "aqua".into());
        let second_tab = if s(&u, "second_tab").as_deref() == Some("lists") { "lists" } else { "week" };
        let tz = if has_tz { s(&u, "timezone") } else { None }
            .filter(|t| t.parse::<chrono_tz::Tz>().is_ok())
            .unwrap_or_else(|| timezone.clone());
        let prefs = s(&u, "card_prefs")
            .filter(|p| serde_json::from_str::<serde_json::Value>(p).is_ok())
            .unwrap_or_else(|| "{}".into());
        let avatar = u.try_get::<Option<Vec<u8>>>("avatar").ok().flatten();
        let avatar_version = s(&u, "avatar_version");
        let (created, updated) = (ts_req(s(&u, "created_at"))?, ts_req(s(&u, "updated_at"))?);
        db::query!(
            &mut tx,
            "INSERT INTO users (id, pid, email, name, password, color, second_tab, card_prefs, timezone, avatar, \
             avatar_version, created_at, updated_at) VALUES ({id}, {pid}, {email}, {name}, {password}, {color}, \
             {second_tab}, {prefs}, {tz}, {avatar}, {avatar_version}, {created}, {updated})"
        )
        .insert()
        .await?;
    }

    // ── Cards and subtasks ───────────────────────────────────────────────
    for c in db::query!(src, "SELECT * FROM cards ORDER BY id").select().await? {
        let kind = s(&c, "kind").unwrap_or_default();
        let created = ts_req(s(&c, "created_at"))?;
        let (recurrence, start_on) = if kind == "routine" {
            let rule = Recurrence::parse(s(&c, "recurrence").as_deref());
            (Some(rule.to_json()), Some(date(s(&c, "start_on"))?.unwrap_or(Day(created.date_naive()))))
        } else {
            (None, None)
        };
        let id = i(&c, "id");
        let user_id = i(&c, "user_id");
        let title = s(&c, "title");
        let notes = s(&c, "notes");
        let difficulty = i(&c, "difficulty").unwrap_or(2).clamp(1, 5);
        let shared = b(&c, "shared");
        let due_on = if kind == "task" { date(s(&c, "due_on"))? } else { None };
        let daily_cap = if kind == "habit" { i(&c, "daily_cap") } else { None };
        let emoji = text::emoji(s(&c, "emoji").as_deref());
        let emoji_hue = i(&c, "emoji_hue").map(|h| h.rem_euclid(360)).filter(|h| *h != 0);
        let position = i(&c, "position").unwrap_or(0);
        let archived_at = ts(s(&c, "archived_at"))?;
        let deleted_at = ts(s(&c, "deleted_at"))?;
        let updated = ts_req(s(&c, "updated_at"))?;
        db::query!(
            &mut tx,
            "INSERT INTO cards (id, user_id, kind, title, notes, difficulty, shared, recurrence, start_on, due_on, \
             daily_cap, emoji, emoji_hue, position, archived_at, deleted_at, created_at, updated_at) VALUES ({id}, \
             {user_id}, {kind}, {title}, {notes}, {difficulty}, {shared}, {recurrence}, {start_on}, {due_on}, \
             {daily_cap}, {emoji}, {emoji_hue}, {position}, {archived_at}, {deleted_at}, {created}, {updated})"
        )
        .insert()
        .await
        .map_err(|e| laravel::Error::msg(format!("card {}: {e}", id.unwrap_or(0))))?;
    }
    for st in db::query!(src, "SELECT * FROM subtasks ORDER BY id").select().await? {
        let (id, card_id, title, done) = (i(&st, "id"), i(&st, "card_id"), s(&st, "title"), b(&st, "done"));
        let (done_by, done_at) = (i(&st, "user_id"), ts(s(&st, "done_at"))?);
        let position = i(&st, "position").unwrap_or(0);
        let (created, updated) = (ts_req(s(&st, "created_at"))?, ts_req(s(&st, "updated_at"))?);
        db::query!(
            &mut tx,
            "INSERT INTO subtasks (id, card_id, title, done, done_by, done_at, position, created_at, updated_at) \
             VALUES ({id}, {card_id}, {title}, {done}, {done_by}, {done_at}, {position}, {created}, {updated})"
        )
        .insert()
        .await?;
    }

    // ── Finished tasks, then checks (with a tap for each) ────────────────
    for d in db::query!(src, "SELECT * FROM done_tasks ORDER BY id").select().await? {
        let (id, user_id, title, notes) = (i(&d, "id"), i(&d, "user_id"), s(&d, "title"), s(&d, "notes"));
        let difficulty = i(&d, "difficulty").unwrap_or(2).clamp(1, 5);
        let (shared, emoji, emoji_hue) = (b(&d, "shared"), s(&d, "emoji"), i(&d, "emoji_hue"));
        let due_on = date(s(&d, "due_on"))?;
        let subtasks = s(&d, "subtasks").filter(|j| serde_json::from_str::<serde_json::Value>(j).is_ok());
        let card_created_at = ts(s(&d, "card_created_at"))?;
        let done_on = date(s(&d, "done_on"))?;
        let created = ts_req(s(&d, "created_at"))?;
        db::query!(
            &mut tx,
            "INSERT INTO done_tasks (id, user_id, title, notes, difficulty, shared, emoji, emoji_hue, due_on, subtasks, \
             card_created_at, done_on, created_at) VALUES ({id}, {user_id}, {title}, {notes}, {difficulty}, {shared}, \
             {emoji}, {emoji_hue}, {due_on}, {subtasks}, {card_created_at}, {done_on}, {created})"
        )
        .insert()
        .await?;
    }
    let mut taps = 0;
    for k in db::query!(src, "SELECT * FROM completions ORDER BY id").select().await? {
        let created = ts_req(s(&k, "created_at"))?;
        let updated = ts(s(&k, "updated_at"))?.unwrap_or(created).max(created);
        let count = i(&k, "count").unwrap_or(1).max(1);
        let points = i(&k, "points").unwrap_or(0);
        let day = date(s(&k, "day"))?;
        let (id, card_id, done_task_id, user_id) =
            (i(&k, "id"), i(&k, "card_id"), i(&k, "done_task_id"), i(&k, "user_id"));
        db::query!(
            &mut tx,
            "INSERT INTO completions (id, card_id, done_task_id, user_id, day, count, points, created_at, updated_at) \
             VALUES ({id}, {card_id}, {done_task_id}, {user_id}, {day}, {count}, {points}, {created}, {updated})"
        )
        .insert()
        .await?;
        // Hantera 1 kept the first tap's time and the last; the ones between are spread evenly.
        let span = (*updated - *created).num_seconds();
        let each = points / count;
        for n in 0..count {
            let at = if count == 1 { created } else { At(*created + Duration::seconds(span * n / (count - 1))) };
            db::query!(
                &mut tx,
                "INSERT INTO taps (card_id, user_id, day, points, at) VALUES ({card_id}, {user_id}, {day}, {each}, {at})"
            )
            .insert()
            .await?;
            taps += 1;
        }
    }

    // ── Lists ────────────────────────────────────────────────────────────
    for l in db::query!(src, "SELECT * FROM lists ORDER BY id").select().await? {
        let (id, user_id, title) = (i(&l, "id"), i(&l, "user_id"), s(&l, "title"));
        let kind = if s(&l, "kind").as_deref() == Some("wish") { "wish" } else { "shopping" };
        let (shared, emoji) = (b(&l, "shared"), s(&l, "emoji"));
        let emoji_hue = i(&l, "emoji_hue").map(|h| h.rem_euclid(360)).filter(|h| *h != 0);
        let (version, position) = (i(&l, "version").unwrap_or(1), i(&l, "position").unwrap_or(0));
        let deleted_at = ts(s(&l, "deleted_at"))?;
        let (created, updated) = (ts_req(s(&l, "created_at"))?, ts_req(s(&l, "updated_at"))?);
        db::query!(
            &mut tx,
            "INSERT INTO lists (id, user_id, title, kind, shared, emoji, emoji_hue, version, position, deleted_at, \
             created_at, updated_at) VALUES ({id}, {user_id}, {title}, {kind}, {shared}, {emoji}, {emoji_hue}, \
             {version}, {position}, {deleted_at}, {created}, {updated})"
        )
        .insert()
        .await?;
    }
    for it in db::query!(src, "SELECT * FROM list_items ORDER BY id").select().await? {
        let (id, list_id, user_id, title) = (i(&it, "id"), i(&it, "list_id"), i(&it, "user_id"), s(&it, "title"));
        let (quantity, note, emoji) = (s(&it, "quantity"), s(&it, "note"), s(&it, "emoji"));
        let link = text::link(s(&it, "link").as_deref());
        let state = match s(&it, "state").as_deref() {
            Some("got") => "got",
            Some("missing") => "missing",
            _ => "open",
        };
        let (missed, state_at, state_by) = (b(&it, "missed"), ts(s(&it, "state_at"))?, i(&it, "state_by"));
        let position = i(&it, "position").unwrap_or(0);
        let (created, updated) = (ts_req(s(&it, "created_at"))?, ts_req(s(&it, "updated_at"))?);
        db::query!(
            &mut tx,
            "INSERT INTO list_items (id, list_id, user_id, title, quantity, note, link, emoji, state, missed, state_at, \
             state_by, position, created_at, updated_at) VALUES ({id}, {list_id}, {user_id}, {title}, {quantity}, \
             {note}, {link}, {emoji}, {state}, {missed}, {state_at}, {state_by}, {position}, {created}, {updated})"
        )
        .insert()
        .await?;
    }

    // ── Check our own work before keeping any of it ──────────────────────
    for (table, count_sql) in [
        ("users", "SELECT COUNT(*) FROM users"),
        ("cards", "SELECT COUNT(*) FROM cards"),
        ("subtasks", "SELECT COUNT(*) FROM subtasks"),
        ("done_tasks", "SELECT COUNT(*) FROM done_tasks"),
        ("completions", "SELECT COUNT(*) FROM completions"),
        ("lists", "SELECT COUNT(*) FROM lists"),
        ("list_items", "SELECT COUNT(*) FROM list_items"),
    ] {
        let before: i64 = src.query(count_sql).scalar().await?.unwrap_or(0);
        let after: i64 = tx.query(count_sql).scalar().await?.unwrap_or(0);
        ensure(before == after, || format!("{table}: {before} rows in the source but {after} imported"))?;
        console.info(format!("{table:<12} {after:>5}"));
    }
    let totals = "SELECT user_id, SUM(points), SUM(count) FROM completions GROUP BY user_id ORDER BY user_id";
    let points_src: Vec<(i64, i64, i64)> = src.query(totals).select_as().await?;
    let points_new: Vec<(i64, i64, i64)> = tx.query(totals).select_as().await?;
    ensure(points_src == points_new, || format!("points don't add up: {points_src:?} vs {points_new:?}"))?;
    let tap_points: i64 = db::query!(&mut tx, "SELECT COALESCE(SUM(points), 0) FROM taps").scalar().await?.unwrap_or(0);
    console.info(format!("{:<12} {taps:>5}  (rebuilt from checks, {tap_points} points)", "taps"));
    for (user, points, count) in &points_new {
        console.info(format!("user {user}: {points} points from {count} checks, identical to the source"));
    }
    let broken: Vec<(String,)> = db::query!(&mut tx, "SELECT \"table\" FROM pragma_foreign_key_check").select_as().await?;
    ensure(broken.is_empty(), || format!("broken references after import: {broken:?}"))?;
    let integrity: String = db::query!(&mut tx, "PRAGMA integrity_check").scalar().await?.unwrap_or_default();
    ensure(integrity == "ok", || format!("integrity check: {integrity}"))?;
    let from = source.display().to_string();
    db::query!(
        &mut tx,
        "INSERT INTO settings (key, value) VALUES ('imported_from', {from}) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value"
    )
    .insert()
    .await?;
    tx.commit().await?;
    console.info("Imported. Every count and every person's points match the source.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_timestamp_styles() {
        let a = ts(Some("2026-10-23 15:37:04".into())).unwrap().unwrap();
        let b = ts(Some("2026-10-23T15:37:04.334116625+00:00".into())).unwrap().unwrap();
        assert_eq!(a, b);
        assert!(ts(Some("yesterday".into())).is_err());
        assert_eq!(ts(None).unwrap(), None);
    }
}
