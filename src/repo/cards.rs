//! Cards (routines, habits, tasks), their subtasks, and the checks and taps on them.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use laravel::db::{self, FromRow};

use crate::{
    support::{At, Day},
    domain::{recurrence::Recurrence, text, Kind},
    support::{AppError, AppResult},
};

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct Card {
    pub id: i64,
    pub user_id: i64,
    pub kind: String,
    pub title: String,
    pub notes: Option<String>,
    pub difficulty: i64,
    pub shared: bool,
    pub recurrence: Option<String>,
    pub start_on: Option<Day>,
    pub due_on: Option<Day>,
    pub daily_cap: Option<i64>,
    /// Routines: times a day (none = once).
    pub per_day: Option<i64>,
    /// Roughly when in the day: "morning", "day", "evening", comma-separated. None = any time.
    pub parts: Option<String>,
    /// The last day it was done (by anyone it counts for).
    pub last_done_on: Option<Day>,
    /// A set time for its reminder, minutes after midnight.
    pub at_time: Option<i64>,
    pub emoji: Option<String>,
    pub emoji_hue: Option<i64>,
    pub position: i64,
    pub archived_at: Option<At>,
    pub created_at: At,
}


impl Card {
    #[must_use]
    pub fn kind(&self) -> Kind {
        Kind::parse(&self.kind).unwrap_or(Kind::Routine)
    }

    #[must_use]
    pub fn emoji(&self) -> &str {
        self.emoji.as_deref().unwrap_or(self.kind().default_emoji())
    }

    #[must_use]
    pub fn hue(&self) -> i64 {
        self.emoji_hue.unwrap_or(0).rem_euclid(360)
    }

    #[must_use]
    pub fn rule(&self) -> Recurrence {
        Recurrence::parse(self.recurrence.as_deref())
    }

    /// The day a routine's schedule counts from.
    #[must_use]
    pub fn anchor(&self) -> NaiveDate {
        self.start_on
            .map_or_else(|| self.created_at.date_naive(), |d| d.0)
    }

    /// Is it due on `day`? For a rolling routine ("every 2 days after the last time") this
    /// asks about today and later only: past days need the whole history, see
    /// [`Card::due_days_given`].
    #[must_use]
    pub fn is_due_on(&self, day: NaiveDate) -> bool {
        let rule = self.rule();
        if rule.is_rolling() {
            return match self.last_done_on.map(|d| d.0) {
                // Done today: it was due today.
                Some(l) if l >= day => true,
                last => rule.rolling_due(self.anchor(), day, last),
            };
        }
        rule.is_due(self.anchor(), day)
    }

    #[must_use]
    pub fn next_due_after(&self, day: NaiveDate) -> Option<NaiveDate> {
        let rule = self.rule();
        if rule.is_rolling() {
            let every = i64::from(rule.every.max(1));
            let next = self.last_done_on.map_or(day + chrono::Duration::days(1), |l| l.0 + chrono::Duration::days(every));
            return Some(next.max(day + chrono::Duration::days(1)));
        }
        rule.next_due(self.anchor(), day)
    }

    /// The answer to the card sheet's "How often?": once, daily, days, every, count.
    #[must_use]
    pub fn often(&self) -> &'static str {
        use crate::domain::recurrence::Unit;
        match self.kind() {
            Kind::Task => "once",
            Kind::Habit => "count",
            Kind::Routine => {
                let rule = self.rule();
                match (rule.unit, rule.every) {
                    (Unit::Day, 1) => "daily",
                    (Unit::Week, 1) if rule.on_weekdays(self.anchor()).len() == 7 => "daily",
                    (Unit::Week, 1 | 2) => "days",
                    _ => "every",
                }
            }
        }
    }

    /// What this card will do, for [`crate::domain::plan`].
    #[must_use]
    pub fn plan(&self, reminders: bool) -> crate::domain::plan::Plan {
        crate::domain::plan::Plan {
            kind: self.kind(),
            rule: (self.kind() == Kind::Routine).then(|| self.rule()),
            start: self.anchor(),
            per_day: self.times_a_day(),
            parts: crate::domain::smart::parse_parts(self.parts.as_deref()),
            at: self.at_time.and_then(|m| i32::try_from(m).ok()),
            due_on: self.due_on.map(|d| d.0),
            cap: self.daily_cap,
            reminders,
        }
    }

    /// The days a routine was due between `from` and `to`, given every day it was done.
    /// Calendar rules ignore `done`; rolling ones count from it.
    #[must_use]
    pub fn due_days_given(&self, done: &[NaiveDate], from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
        let rule = self.rule();
        if rule.is_rolling() {
            rule.rolling_due_days(self.anchor(), done, from, to)
        } else {
            rule.due_days(self.anchor(), from, to).collect()
        }
    }

    #[must_use]
    pub fn schedule_label(&self) -> String {
        self.rule().label(self.anchor())
    }

    /// How many times a day a routine is done (once, unless it says otherwise).
    #[must_use]
    pub fn times_a_day(&self) -> i64 {
        if self.kind() == Kind::Routine { self.per_day.unwrap_or(1).max(1) } else { 1 }
    }


    /// Does a check by `user_id` count on this card for `viewer`? A shared card counts
    /// anyone's; a personal one only its owner's.
    #[must_use]
    pub fn counts(&self, by: i64, viewer: i64) -> bool {
        self.shared || by == viewer
    }
}

/// What the card sheet posts. Fields that don't apply to the chosen kind are ignored.
#[derive(Debug, Default, Deserialize)]
pub struct CardForm {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub difficulty: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub shared: Option<String>,
    #[serde(default)]
    pub repeat: Option<String>,
    #[serde(default)]
    pub interval: Option<String>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub weekdays: Vec<String>,
    #[serde(default)]
    pub start_on: Option<String>,
    #[serde(default)]
    pub due_on: Option<String>,
    #[serde(default)]
    pub daily_cap: Option<String>,
    /// Routines: times a day.
    #[serde(default)]
    pub per_day: Option<String>,
    /// Morning / day / evening, any of them; none = any time.
    #[serde(default)]
    pub parts: Vec<String>,
    /// The card sheet's one question: how often? `once`, `daily`, `days`, `every`, `count`.
    /// Decides the kind. Absent (older clients, tests): `kind` decides, as before.
    #[serde(default)]
    pub often: Option<String>,
    /// "On certain days": every week (1) or every other week (2).
    #[serde(default)]
    pub days_every: Option<String>,
    /// "Every N days": counted from the last time it was done.
    #[serde(default)]
    pub after: Option<String>,
    /// "At a set time": ticked, and the time ("17:00").
    #[serde(default)]
    pub at_on: Option<String>,
    #[serde(default)]
    pub at_time: Option<String>,
    #[serde(default)]
    pub emoji: Option<String>,
    #[serde(default)]
    pub emoji_hue: Option<String>,
    /// The subtask editor: present whenever the sheet had one, even with every row removed.
    #[serde(default)]
    pub sub_editor: Option<String>,
    #[serde(default)]
    pub sub_id: Vec<String>,
    #[serde(default)]
    pub sub_title: Vec<String>,
}

/// A card's fields after cleaning, ready to store.
#[derive(Debug, Clone, PartialEq)]
pub struct Fields {
    pub title: String,
    pub notes: Option<String>,
    pub difficulty: i64,
    pub recurrence: Option<String>,
    pub start_on: Option<Day>,
    pub due_on: Option<Day>,
    pub daily_cap: Option<i64>,
    pub per_day: Option<i64>,
    pub parts: Option<String>,
    pub at_time: Option<i64>,
    pub emoji: Option<String>,
    pub emoji_hue: Option<i64>,
}

fn date(s: Option<&str>) -> Option<Day> {
    s.filter(|s| !s.is_empty())
        .and_then(|s| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok())
        .map(Day)
}

impl Fields {
    /// What a card saved with these fields would do.
    #[must_use]
    pub fn plan(&self, kind: Kind, today: NaiveDate, reminders: bool) -> crate::domain::plan::Plan {
        crate::domain::plan::Plan {
            kind,
            rule: self.recurrence.as_deref().map(|r| Recurrence::parse(Some(r))),
            start: self.start_on.map_or(today, |d| d.0),
            per_day: self.per_day.unwrap_or(1),
            parts: crate::domain::smart::parse_parts(self.parts.as_deref()),
            at: self.at_time.and_then(|m| i32::try_from(m).ok()),
            due_on: self.due_on.map(|d| d.0),
            cap: self.daily_cap,
            reminders,
        }
    }
}

impl CardForm {
    /// The kind the answer to "How often?" makes, or `fallback` when there's no answer.
    #[must_use]
    pub fn kind_or(&self, fallback: Kind) -> Kind {
        match self.often.as_deref() {
            Some("once") => Kind::Task,
            Some("count") => Kind::Habit,
            Some("daily" | "days" | "every") => Kind::Routine,
            _ => fallback,
        }
    }

    /// The "Repeats" controls the answer to "How often?" stands for.
    fn repeat(&self) -> (&str, Option<&str>, Option<&str>, bool) {
        let interval = self.interval.as_deref();
        let unit = self.unit.as_deref();
        match self.often.as_deref() {
            Some("daily") => ("daily", None, None, false),
            Some("days") if self.days_every.as_deref() == Some("2") => ("biweekly", None, None, false),
            Some("days") => ("weekly", None, None, false),
            Some("every") => ("custom", interval, unit, self.after.is_some()),
            _ => (self.repeat.as_deref().unwrap_or("daily"), interval, unit, self.after.is_some()),
        }
    }

    /// "17:00" → 1020, when "At a set time" is ticked.
    fn at(&self) -> Option<i64> {
        self.at_on.as_ref()?;
        let (h, m) = self.at_time.as_deref()?.trim().split_once(':')?;
        let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
        ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
    }

    /// # Errors
    /// When the title is empty.
    pub fn fields(&self, kind: Kind, today: impl Into<Day>) -> AppResult<Fields> {
        let today: Day = today.into();
        let title = text::title(&self.title, 120)
            .ok_or_else(|| AppError::invalid("A card needs a title."))?;
        let (recurrence, start_on) = if kind == Kind::Routine {
            let start = date(self.start_on.as_deref()).unwrap_or(today);
            let (repeat, interval, unit, after) = self.repeat();
            let rule = Recurrence::from_form(repeat, interval, unit, &self.weekdays, start.0, after);
            (Some(rule.to_json()), Some(start))
        } else {
            (None, None)
        };
        let emoji = text::emoji(self.emoji.as_deref());
        Ok(Fields {
            title,
            notes: text::clip(self.notes.as_deref(), 1000),
            difficulty: self
                .difficulty
                .as_deref()
                .and_then(|d| d.trim().parse::<i64>().ok())
                .unwrap_or(2)
                .clamp(1, 5),
            recurrence,
            start_on,
            due_on: if kind == Kind::Task {
                date(self.due_on.as_deref())
            } else {
                None
            },
            daily_cap: if kind == Kind::Habit {
                self.daily_cap
                    .as_deref()
                    .and_then(|n| n.trim().parse::<i64>().ok())
                    .filter(|n| (1..=50).contains(n))
            } else {
                None
            },
            // Times a day: routines only (habits just count). Once a day is the default.
            per_day: if kind == Kind::Routine && matches!(self.often.as_deref(), None | Some("daily")) {
                self.per_day
                    .as_deref()
                    .and_then(|n| n.trim().parse::<i64>().ok())
                    .filter(|n| (2..=50).contains(n))
            } else {
                None
            },
            // A set time: for something done once that day (a routine once a day, a task
            // with a date). It replaces the parts of the day.
            at_time: match kind {
                Kind::Routine if self.per_day.as_deref().and_then(|n| n.trim().parse::<i64>().ok()).unwrap_or(1) <= 1
                    || !matches!(self.often.as_deref(), None | Some("daily")) => self.at(),
                Kind::Task if date(self.due_on.as_deref()).is_some() => self.at(),
                _ => None,
            },
            parts: if kind == Kind::Routine && self.at().is_none() {
                crate::domain::smart::store_parts(&self.parts)
            } else {
                None
            },
            emoji_hue: if emoji.is_some() {
                text::hue(self.emoji_hue.as_deref())
            } else {
                None
            },
            emoji,
        })
    }

    /// The editor's rows, in order: (existing id, title).
    #[must_use]
    pub fn subtask_rows(&self) -> Option<Vec<(Option<i64>, String)>> {
        self.sub_editor.as_ref()?;
        Some(
            self.sub_title
                .iter()
                .enumerate()
                .map(|(i, t)| (self.sub_id.get(i).and_then(|id| id.parse().ok()), t.clone()))
                .collect(),
        )
    }
}

/// Every live card `user_id` can see: their own, plus everything shared.
///
/// # Errors
/// On a database error.
pub async fn visible_to(user_id: i64) -> AppResult<Vec<Card>> {
    Ok(db::query!("SELECT id, user_id, kind, title, notes, difficulty, shared, recurrence, start_on, due_on, daily_cap, per_day, parts, last_done_on, at_time, emoji, emoji_hue, position, archived_at, created_at FROM cards WHERE deleted_at IS NULL AND archived_at IS NULL AND (user_id = {user_id} OR shared = 1) ORDER BY position, id").select_as().await?)
}

/// Every card `user_id` can see, archived ones too (their history still counts).
///
/// # Errors
/// On a database error.
pub async fn history_for(user_id: i64) -> AppResult<Vec<Card>> {
    Ok(db::query!("SELECT id, user_id, kind, title, notes, difficulty, shared, recurrence, start_on, due_on, daily_cap, per_day, parts, last_done_on, at_time, emoji, emoji_hue, position, archived_at, created_at FROM cards WHERE deleted_at IS NULL AND (user_id = {user_id} OR shared = 1) ORDER BY position, id").select_as().await?)
}

/// # Errors
/// On a database error.
pub async fn archived_for(user_id: i64) -> AppResult<Vec<Card>> {
    Ok(db::query!("SELECT id, user_id, kind, title, notes, difficulty, shared, recurrence, start_on, due_on, daily_cap, per_day, parts, last_done_on, at_time, emoji, emoji_hue, position, archived_at, created_at FROM cards WHERE deleted_at IS NULL AND archived_at IS NOT NULL AND (user_id = {user_id} OR shared = 1) ORDER BY archived_at DESC").select_as().await?)
}

/// One card, if `user_id` may see it. Someone else's private card is simply not found.
///
/// # Errors
/// `NotFound` otherwise.
pub async fn find_visible(id: i64, user_id: i64) -> AppResult<Card> {
    db::query!("SELECT id, user_id, kind, title, notes, difficulty, shared, recurrence, start_on, due_on, daily_cap, per_day, parts, last_done_on, at_time, emoji, emoji_hue, position, archived_at, created_at FROM cards WHERE id = {id} AND deleted_at IS NULL AND (user_id = {user_id} OR shared = 1)").select_one_as().await?
    .ok_or_else(|| AppError::NotFound.into())
}

/// # Errors
/// On a database error.
pub async fn find(tx: &mut db::Transaction<'_>, id: i64) -> AppResult<Option<Card>> {
    Ok(
        db::query!(tx, "SELECT id, user_id, kind, title, notes, difficulty, shared, recurrence, start_on, due_on, daily_cap, per_day, parts, last_done_on, at_time, emoji, emoji_hue, position, archived_at, created_at FROM cards WHERE id = {id} AND deleted_at IS NULL").select_one_as().await?,
    )
}

/// # Errors
/// On a database error.
pub async fn create(
    user_id: i64,
    kind: Kind,
    shared: bool,
    f: &Fields,
    subtasks: Option<Vec<(Option<i64>, String)>>,
    now: At,
) -> AppResult<Card> {
    let mut tx = crate::support::begin_write().await?;
    let position: i64 = db::query!(&mut tx, "SELECT COALESCE(MAX(position), -1) + 1 FROM cards").select_one_as().await.and_then(|row| row.ok_or_else(|| crate::support::AppError::NotFound.into()))?;
    let id: i64 = { let b1 = kind.as_str(); db::query!(&mut tx, "INSERT INTO cards (user_id, kind, title, notes, difficulty, shared, recurrence, start_on, due_on, daily_cap, per_day, parts, at_time, emoji, emoji_hue, position, created_at, updated_at) VALUES ({user_id},{b1},{f.title},{f.notes},{f.difficulty},{shared},{f.recurrence},{f.start_on},{f.due_on},{f.daily_cap},{f.per_day},{f.parts},{f.at_time},{f.emoji},{f.emoji_hue},{position},{now},{now}) RETURNING id").insert_returning_as().await.and_then(|row| row.ok_or_else(|| crate::support::AppError::NotFound.into())) }?;
    if kind == Kind::Task {
        if let Some(rows) = subtasks {
            sync_subtasks(&mut tx, id, rows, now).await?;
        }
    }
    let card = find(&mut tx, id).await?.ok_or(AppError::NotFound)?;
    tx.commit().await?;
    Ok(card)
}

/// Saves the sheet's changes. The kind never changes (its history means different things
/// per kind); sharing changes only for the owner. Points already earned stay as they were.
///
/// # Errors
/// On a database error.
pub async fn update(
    card: &Card,
    kind: Kind,
    shared: Option<bool>,
    f: &Fields,
    subtasks: Option<Vec<(Option<i64>, String)>>,
    now: At,
) -> AppResult<()> {
    // The caller decides; a task never changes kind (its subtasks and date would be lost).
    let kind = if card.kind() == Kind::Task || kind == Kind::Task { card.kind() } else { kind };
    let mut tx = crate::support::begin_write().await?;
    let k = kind.as_str();
    db::query!(&mut tx, "UPDATE cards SET kind = {k}, title = {f.title}, notes = {f.notes}, difficulty = {f.difficulty}, shared = COALESCE({shared}, shared), recurrence = {f.recurrence}, start_on = {f.start_on}, due_on = {f.due_on}, daily_cap = {f.daily_cap}, per_day = {f.per_day}, parts = {f.parts}, at_time = {f.at_time}, emoji = {f.emoji}, emoji_hue = {f.emoji_hue}, updated_at = {now} WHERE id = {card.id}").update().await?;
    if card.kind() == Kind::Task {
        if let Some(rows) = subtasks {
            sync_subtasks(&mut tx, card.id, rows, now).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn set_archived(
    id: i64,
    archived: bool,
    now: At,
) -> AppResult<()> {
    { let b0 = archived.then_some(now); db::query!("UPDATE cards SET archived_at = {b0}, updated_at = {now} WHERE id = {id}").update().await }?;
    Ok(())
}

/// Gone from every list for good. The row stays, so its points stay on past weeks.
///
/// # Errors
/// On a database error.
pub async fn delete_for_good(id: i64, now: At) -> AppResult<()> {
    db::query!("UPDATE cards SET deleted_at = {now}, updated_at = {now} WHERE id = {id}").update().await?;
    Ok(())
}

// ── Subtasks ─────────────────────────────────────────────────────────────

pub const MAX_SUBTASKS: usize = 50;

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct Subtask {
    pub id: i64,
    pub card_id: i64,
    pub title: String,
    pub done: bool,
    pub done_by: Option<i64>,
    pub done_at: Option<At>,
    pub position: i64,
}

/// # Errors
/// On a database error.
pub async fn subtasks_of(tx: &mut db::Transaction<'_>, card_ids: &[i64]) -> AppResult<Vec<Subtask>> {
    Ok({ let b0 = serde_json::to_string(card_ids).map_err(anyhow::Error::from)?; db::query!(tx, "SELECT id, card_id, title, done, done_by, done_at, position FROM subtasks WHERE card_id IN (SELECT value FROM json_each({b0})) ORDER BY position, id").select_as().await }?)
}

/// Makes a card's subtasks match the editor's rows, in order. Existing rows keep their
/// done state even when renamed; new rows start open; rows that are gone are removed.
/// Empty rows are dropped, and ids from other cards are treated as new rows.
async fn sync_subtasks(
    tx: &mut db::Transaction<'_>,
    card_id: i64,
    rows: Vec<(Option<i64>, String)>,
    now: At,
) -> AppResult<()> {
    let mut existing = subtasks_of(tx, &[card_id]).await?;
    let mut position = 0i64;
    for (id, title) in rows.into_iter().take(MAX_SUBTASKS) {
        let Some(title) = text::title(&title, 120) else {
            continue;
        };
        match id.and_then(|id| existing.iter().position(|s| s.id == id)) {
            Some(i) => {
                let kept = existing.remove(i);
                if kept.title != title || kept.position != position {
                    db::query!(tx, "UPDATE subtasks SET title = {title}, position = {position}, updated_at = {now} WHERE id = {kept.id}").update().await?;
                }
            }
            None => {
                db::query!(tx, "INSERT INTO subtasks (card_id, title, position, created_at, updated_at) VALUES ({card_id},{title},{position},{now},{now})").insert().await?;
            }
        }
        position += 1;
    }
    for gone in existing {
        db::query!(tx, "DELETE FROM subtasks WHERE id = {gone.id}").delete().await?;
    }
    Ok(())
}

/// Adds one subtask to the end of a card's list.
///
/// # Errors
/// For an empty title or a full list.
pub async fn append_subtask(
    card_id: i64,
    title: &str,
    now: At,
) -> AppResult<()> {
    let title =
        text::title(title, 120).ok_or_else(|| AppError::invalid("A subtask needs a name."))?;
    let mut tx = crate::support::begin_write().await?;
    let (count, last): (i64, Option<i64>) =
        db::query!(&mut tx, "SELECT COUNT(*), MAX(position) FROM subtasks WHERE card_id = {card_id}").select_one_as().await.and_then(|row| row.ok_or_else(|| crate::support::AppError::NotFound.into()))?;
    if usize::try_from(count).unwrap_or(0) >= MAX_SUBTASKS {
        tx.rollback().await?;
        return Err(AppError::invalid(
            "That's as many subtasks as a card can hold.",
        ).into());
    }
    { let b2 = last.map_or(0, |p| p + 1); db::query!(&mut tx, "INSERT INTO subtasks (card_id, title, position, created_at, updated_at) VALUES ({card_id},{title},{b2},{now},{now})").insert().await }?;
    tx.commit().await?;
    Ok(())
}

/// Ticks a subtask off (recording who) or puts it back. Only on `card_id`.
///
/// # Errors
/// `NotFound` when the subtask isn't on that card.
pub async fn set_subtask_done(
    card_id: i64,
    id: i64,
    done: bool,
    user_id: i64,
    now: At,
) -> AppResult<()> {
    let r = { let b1 = done.then_some(user_id); let b2 = done.then_some(now); db::query!("UPDATE subtasks SET done = {done}, done_by = {b1}, done_at = {b2}, updated_at = {now} WHERE id = {id} AND card_id = {card_id}").update().await }?;
    if r == 0 {
        return Err(AppError::NotFound.into());
    }
    Ok(())
}

// ── Checks, taps and points ──────────────────────────────────────────────

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct Completion {
    pub id: i64,
    pub card_id: Option<i64>,
    pub done_task_id: Option<i64>,
    pub user_id: i64,
    pub day: Day,
    pub count: i64,
    pub points: i64,
    pub created_at: At,
}


/// # Errors
/// On a database error.
pub async fn completions_on(
    tx: &mut db::Transaction<'_>,
    card_ids: &[i64],
    day: impl Into<Day>,
) -> AppResult<Vec<Completion>> {
    let day: Day = day.into();
    Ok({ let b0 = serde_json::to_string(card_ids).map_err(anyhow::Error::from)?; db::query!(tx, "SELECT id, card_id, done_task_id, user_id, day, count, points, created_at FROM completions WHERE card_id IN (SELECT value FROM json_each({b0})) AND day = {day} ORDER BY created_at, id").select_as().await }?)
}

/// Every completion of these cards, ever (tasks: once done, done).
///
/// # Errors
/// On a database error.
pub async fn completions_ever(
    tx: &mut db::Transaction<'_>,
    card_ids: &[i64],
) -> AppResult<Vec<Completion>> {
    Ok({ let b0 = serde_json::to_string(card_ids).map_err(anyhow::Error::from)?; db::query!(tx, "SELECT id, card_id, done_task_id, user_id, day, count, points, created_at FROM completions WHERE card_id IN (SELECT value FROM json_each({b0})) ORDER BY created_at, id").select_as().await }?)
}

/// # Errors
/// On a database error.
pub async fn completions_between(
    from: impl Into<Day>,
    to: impl Into<Day>,
) -> AppResult<Vec<Completion>> {
    let from: Day = from.into();
    let to: Day = to.into();
    Ok(db::query!("SELECT id, card_id, done_task_id, user_id, day, count, points, created_at FROM completions WHERE day BETWEEN {from} AND {to}").select_as().await?)
}

/// # Errors
/// On a database error.
pub async fn completions_of_done_tasks(ids: &[i64]) -> AppResult<Vec<Completion>> {
    Ok({ let b0 = serde_json::to_string(ids).map_err(anyhow::Error::from)?; db::query!("SELECT id, card_id, done_task_id, user_id, day, count, points, created_at FROM completions WHERE done_task_id IN (SELECT value FROM json_each({b0})) ORDER BY created_at").select_as().await }?)
}

/// What a check did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checked {
    /// Points earned.
    Earned(i64),
    /// It was already done (a double tap, or someone else got there first): nothing changed.
    AlreadyDone,
}

/// `user_id` ticks off `card` on `day` (a habit: counts `times` more taps, up to its cap).
///
/// Runs in an IMMEDIATE transaction, so two people (or two taps) can't both tick a shared
/// routine: the second one sees the first and gets `AlreadyDone`, not an error.
///
/// # Errors
/// `Invalid` when it can't be checked: a routine not due today, a task with open subtasks,
/// a habit at its cap.
pub async fn check(
    card_id: i64,
    viewer: i64,
    day: impl Into<Day>,
    times: i64,
    now: At,
) -> AppResult<Checked> {
    let day: Day = day.into();
    let mut tx = crate::support::begin_write().await?;
    // Every way out before the commit rolls back: a write transaction that is only dropped keeps
    // the database locked until the connection is discarded.
    let Some(card) = find(&mut tx, card_id).await?.filter(|c| c.shared || c.user_id == viewer) else {
        tx.rollback().await?;
        return Err(AppError::NotFound.into());
    };
    if card.archived_at.is_some() {
        tx.rollback().await?;
        return Err(AppError::invalid("That card is archived.").into());
    }
    let per_tap = card.difficulty.clamp(1, 5);
    let counts = |c: &Completion| card.counts(c.user_id, viewer);
    let mut times = times.clamp(1, 50);
    match card.kind() {
        Kind::Routine => {
            // "Every few days, after the last time" can be done early: it just moves the next one.
            if !card.is_due_on(*day) && !card.rule().is_rolling() {
                tx.rollback().await?;
                return Err(AppError::invalid("That isn't due today.").into());
            }
            let done: i64 = completions_on(&mut tx, &[card.id], day)
                .await?
                .iter()
                .filter(|c| counts(c))
                .map(|c| c.count)
                .sum();
            if done >= card.times_a_day() {
                tx.rollback().await?;
                return Ok(Checked::AlreadyDone);
            }
            times = 1;
        }
        Kind::Task => {
            if completions_ever(&mut tx, &[card.id])
                .await?
                .iter()
                .any(counts)
            {
                tx.rollback().await?;
                return Ok(Checked::AlreadyDone);
            }
            let open: i64 =
                db::query!(&mut tx, "SELECT COUNT(*) FROM subtasks WHERE card_id = {card.id} AND done = 0").select_one_as().await.and_then(|row| row.ok_or_else(|| crate::support::AppError::NotFound.into()))?;
            if open > 0 {
                tx.rollback().await?;
                return Err(AppError::invalid(format!(
                    "Finish the {open} subtask{} first.",
                    if open == 1 { "" } else { "s" }
                )).into());
            }
            times = 1;
        }
        Kind::Habit => {
            let today: i64 = completions_on(&mut tx, &[card.id], day)
                .await?
                .iter()
                .filter(|c| counts(c))
                .map(|c| c.count)
                .sum();
            if let Some(cap) = card.daily_cap {
                if today >= cap {
                    tx.rollback().await?;
                    return Err(AppError::invalid("That's the cap for today.").into());
                }
                times = times.min(cap - today);
            }
        }
    }
    let points = per_tap * times;
    db::query!(&mut tx, "INSERT INTO completions (card_id, user_id, day, count, points, created_at, updated_at) VALUES ({card.id},{viewer},{day},{times},{points},{now},{now}) ON CONFLICT (card_id, user_id, day) DO UPDATE SET count = count + excluded.count, points = points + excluded.points, updated_at = excluded.updated_at").insert().await?;
    for _ in 0..times {
        db::query!(&mut tx, "INSERT INTO taps (card_id, user_id, day, points, at) VALUES ({card.id},{viewer},{day},{per_tap},{now})").insert().await?;
    }
    db::query!(&mut tx, "UPDATE cards SET last_done_on = (SELECT MAX(day) FROM completions WHERE card_id = {card.id}) WHERE id = {card.id}").update().await?;
    tx.commit().await?;
    Ok(Checked::Earned(points))
}

/// Takes back `user_id`'s latest tap on `card` on `day`. Earlier days are final.
/// Taking back something that's already gone is fine: nothing happens.
///
/// # Errors
/// On a database error.
pub async fn undo(
    card_id: i64,
    user_id: i64,
    day: impl Into<Day>,
    now: At,
) -> AppResult<bool> {
    let day: Day = day.into();
    let mut tx = crate::support::begin_write().await?;
    let row: Option<(i64, i64, i64)> = db::query!(&mut tx, "SELECT id, count, points FROM completions WHERE card_id = {card_id} AND user_id = {user_id} AND day = {day}").select_one_as().await?;
    let Some((id, count, points)) = row else {
        tx.rollback().await?;
        return Ok(false);
    };
    if count > 1 {
        // What one tap was worth that day, even if the card's difficulty has changed since.
        let per_tap = points / count;
        db::query!(&mut tx, "UPDATE completions SET count = count - 1, points = points - {per_tap}, updated_at = {now} WHERE id = {id}").update().await?;
    } else {
        db::query!(&mut tx, "DELETE FROM completions WHERE id = {id}").delete().await?;
    }
    db::query!(&mut tx, "DELETE FROM taps WHERE id = (SELECT id FROM taps WHERE card_id = {card_id} AND user_id = {user_id} AND day = {day} ORDER BY at DESC, id DESC LIMIT 1)").delete().await?;
    db::query!(&mut tx, "UPDATE cards SET last_done_on = (SELECT MAX(day) FROM completions WHERE card_id = {card_id}) WHERE id = {card_id}").update().await?;
    tx.commit().await?;
    Ok(true)
}

// ── Finished tasks ───────────────────────────────────────────────────────

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct DoneTask {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
    pub notes: Option<String>,
    pub difficulty: i64,
    pub shared: bool,
    pub emoji: Option<String>,
    pub emoji_hue: Option<i64>,
    pub due_on: Option<Day>,
    pub subtasks: Option<String>,
    pub card_created_at: Option<At>,
    pub done_on: Day,
}

/// A subtask as it was when its task was finished. JSON-compatible with Hantera 1.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub title: String,
    pub done: bool,
    pub by: Option<i64>,
    pub done_at: Option<String>,
}

impl DoneTask {
    #[must_use]
    pub fn steps(&self) -> Vec<Step> {
        self.subtasks
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default()
    }
}

/// # Errors
/// On a database error.
pub async fn done_tasks_seen_by(user_id: i64) -> AppResult<Vec<DoneTask>> {
    Ok(db::query!("SELECT id, user_id, title, notes, difficulty, shared, emoji, emoji_hue, due_on, subtasks, card_created_at, done_on FROM done_tasks WHERE user_id = {user_id} OR shared = 1 ORDER BY done_on DESC, id DESC").select_as().await?)
}

/// A task is one-off: once the day it was finished on has rolled over (for its owner),
/// it leaves the cards and becomes a done task, keeping everything it was and its points.
/// Idempotent and safe to run at any time; the scheduler runs it every minute.
///
/// # Errors
/// On a database error.
pub async fn retire_finished(
    today_for: impl Fn(i64) -> NaiveDate,
    now: At,
) -> AppResult<usize> {
    let finished: Vec<(i64, i64, Day)> = db::query!("SELECT c.id, c.user_id, MAX(k.day) FROM cards c JOIN completions k ON k.card_id = c.id WHERE c.kind = 'task' GROUP BY c.id").select_as().await?;
    let mut moved = 0;
    for (card_id, owner, last_day) in finished {
        if last_day >= today_for(owner) {
            continue;
        }
        let mut tx = crate::support::begin_write().await?;
        let Some(card): Option<Card> = db::query!(&mut tx, "SELECT id, user_id, kind, title, notes, difficulty, shared, recurrence, start_on, due_on, daily_cap, per_day, parts, last_done_on, at_time, emoji, emoji_hue, position, archived_at, created_at FROM cards WHERE id = {card_id}").select_one_as().await?
        else {
            continue;
        };
        let steps: Vec<Step> = subtasks_of(&mut tx, &[card.id])
            .await?
            .into_iter()
            .map(|s| Step {
                title: s.title,
                done: s.done,
                by: s.done_by,
                done_at: s.done_at.map(|t| t.to_rfc3339()),
            })
            .collect();
        let steps = (!steps.is_empty())
            .then(|| serde_json::to_string(&steps))
            .transpose()
            .map_err(anyhow::Error::from)?;
        let done_id: i64 = db::query!(&mut tx, "INSERT INTO done_tasks (user_id, title, notes, difficulty, shared, emoji, emoji_hue, due_on, subtasks, card_created_at, done_on, created_at) VALUES ({card.user_id},{card.title},{card.notes},{card.difficulty},{card.shared},{card.emoji},{card.emoji_hue},{card.due_on},{steps},{card.created_at},{last_day},{now}) RETURNING id").insert_returning_as().await.and_then(|row| row.ok_or_else(|| crate::support::AppError::NotFound.into()))?;
        db::query!(&mut tx, "UPDATE completions SET done_task_id = {done_id}, card_id = NULL WHERE card_id = {card.id}").update().await?;
        db::query!(&mut tx, "UPDATE taps SET card_id = NULL WHERE card_id = {card.id}").update().await?;
        db::query!(&mut tx, "DELETE FROM cards WHERE id = {card.id}").delete().await?;
        tx.commit().await?;
        moved += 1;
    }
    Ok(moved)
}

// ── Taps, for the rhythm stats ───────────────────────────────────────────

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct Tap {
    pub card_id: Option<i64>,
    pub user_id: i64,
    pub day: Day,
    pub points: i64,
    pub at: At,
}

/// Every tap by `user_id` from `since` on.
///
/// # Errors
/// On a database error.
pub async fn taps_of(user_id: i64, since: impl Into<Day>) -> AppResult<Vec<Tap>> {
    let since: Day = since.into();
    Ok(db::query!("SELECT card_id, user_id, day, points, at FROM taps WHERE user_id = {user_id} AND day >= {since} ORDER BY at").select_as().await?)
}
