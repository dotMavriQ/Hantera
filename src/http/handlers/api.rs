//! The JSON API under `/api/v1`, for scripts and the `hantera` command line tool.
//!
//! A personal access token from Settings stands in for the person: every handler goes through
//! the same repository calls as the pages, so the same rules hold (who sees what, what a
//! check is worth, what a card of each kind may hold). Errors come back as
//! `{"error": "sentence"}` with the matching status.

use std::collections::HashMap;

use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::{Duration, NaiveDate};
use laravel::auth::Authenticated;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;

use super::AppState;
use crate::{
    domain::{Kind, text},
    models::User,
    push::scheduler,
    repo::{
        cards::{self, Card, CardForm, Checked, Fields},
        lists::{self, ItemForm},
        users,
    },
    support::{AppError, AppResult, Day},
};

type Me = Authenticated<User>;

/// A JSON body, or a 422 that says what's wrong with it.
fn body<T: serde::de::DeserializeOwned + Default>(bytes: &Bytes) -> AppResult<T> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(bytes).map_err(|e| AppError::invalid(format!("That JSON doesn't fit: {e}")).into())
}

/// Distinguishes a field left out (`None`) from one set to `null` (`Some(None)`).
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

/// `today`, `tomorrow`, `+3` (days from today) or `YYYY-MM-DD`.
fn day_from(raw: &str, today: NaiveDate) -> AppResult<NaiveDate> {
    let raw = raw.trim();
    let parsed = match raw {
        "today" => Some(today),
        "tomorrow" => Some(today + Duration::days(1)),
        _ if raw.starts_with('+') => raw[1..].parse::<i64>().ok().filter(|n| (0..=3650).contains(n)).map(|n| today + Duration::days(n)),
        _ => NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok(),
    };
    parsed.ok_or_else(|| AppError::invalid(format!("\"{raw}\" isn't a day: use YYYY-MM-DD, today, tomorrow or +N.")).into())
}

/// "17:00" → 1020.
fn minutes_from(raw: &str) -> AppResult<i64> {
    raw.trim()
        .split_once(':')
        .and_then(|(h, m)| Some((h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)))
        .filter(|(h, m)| (0..24).contains(h) && (0..60).contains(m))
        .map(|(h, m)| h * 60 + m)
        .ok_or_else(|| AppError::invalid(format!("\"{raw}\" isn't a time: use HH:MM.")).into())
}

fn clock(minutes: i64) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

// ── Who's asking ─────────────────────────────────────────────────────────

pub async fn me(state: AppState, Authenticated(user): Me) -> AppResult<Response> {
    Ok(Json(json!({
        "id": user.id,
        "name": user.name,
        "email": user.email,
        "timezone": user.timezone,
        "today": state.clock.today(user.tz()),
    }))
    .into_response())
}

// ── Cards ────────────────────────────────────────────────────────────────

#[derive(Serialize)]
pub struct StepJson {
    id: i64,
    title: String,
    done: bool,
}

#[derive(Serialize)]
pub struct CardJson {
    id: i64,
    title: String,
    kind: &'static str,
    /// The card sheet's "How often?": once, daily, days, every, count.
    often: &'static str,
    /// What it does, in the sheet's words.
    schedule: String,
    emoji: String,
    notes: Option<String>,
    difficulty: i64,
    shared: bool,
    owner: String,
    mine: bool,
    archived: bool,
    /// Tasks: the day it's for.
    due_on: Option<Day>,
    /// A set time, `HH:MM`.
    at: Option<String>,
    /// Morning, day, evening (routines without a set time).
    parts: Vec<String>,
    per_day: i64,
    daily_cap: Option<i64>,
    /// Routines and habits: due on the day asked about.
    due_today: bool,
    /// Tasks: done at all. Routines: done as often as it should be today. Habits: tapped today.
    done: bool,
    /// Today's count (habit taps, routine checks).
    count_today: i64,
    subtasks: Vec<StepJson>,
}

/// Cards as JSON, with their subtasks and today's checks, in two queries.
async fn to_json(cards: &[Card], viewer: &User, day: NaiveDate) -> AppResult<Vec<CardJson>> {
    let ids: Vec<i64> = cards.iter().map(|c| c.id).collect();
    let team = users::team().await?;
    let reminders = crate::repo::push::prefs(viewer.id).await?.nudges != "off";
    let mut conn = laravel::db::begin().await?;
    let steps = cards::subtasks_of(&mut conn, &ids).await?;
    let today = cards::completions_on(&mut conn, &ids, day).await?;
    let ever = cards::completions_ever(&mut conn, &ids).await?;
    // Commit, not drop: Laravel discards a connection whose transaction is dropped open.
    conn.commit().await?;
    let mut counted: HashMap<i64, i64> = HashMap::new();
    for c in &today {
        if let Some(card) = c.card_id.and_then(|id| cards.iter().find(|k| k.id == id))
            && card.counts(c.user_id, viewer.id)
        {
            *counted.entry(card.id).or_default() += c.count;
        }
    }
    Ok(cards
        .iter()
        .map(|c| {
            let count = counted.get(&c.id).copied().unwrap_or(0);
            let done = match c.kind() {
                Kind::Task => ever.iter().any(|e| e.card_id == Some(c.id)),
                Kind::Routine => count >= c.times_a_day(),
                Kind::Habit => count > 0,
            };
            CardJson {
                id: c.id,
                title: c.title.clone(),
                kind: c.kind().as_str(),
                often: c.often(),
                schedule: c.plan(reminders).sentence(day),
                emoji: c.emoji().to_string(),
                notes: c.notes.clone(),
                difficulty: c.difficulty,
                shared: c.shared,
                owner: team.iter().find(|u| u.id == c.user_id).map(|u| u.name.clone()).unwrap_or_default(),
                mine: c.user_id == viewer.id,
                archived: c.archived_at.is_some(),
                due_on: c.due_on,
                at: c.at_time.map(clock),
                parts: c.parts.as_deref().unwrap_or("").split(',').filter(|p| !p.is_empty()).map(str::to_owned).collect(),
                per_day: c.times_a_day(),
                daily_cap: c.daily_cap,
                due_today: match c.kind() {
                    Kind::Task => c.due_on.is_none_or(|d| d.0 <= day),
                    Kind::Routine => c.is_due_on(day),
                    Kind::Habit => true,
                },
                done,
                count_today: count,
                subtasks: steps
                    .iter()
                    .filter(|s| s.card_id == c.id)
                    .map(|s| StepJson { id: s.id, title: s.title.clone(), done: s.done })
                    .collect(),
            }
        })
        .collect())
}

async fn one(state: &AppState, user: &User, id: i64) -> AppResult<Response> {
    let card = cards::find_visible(id, user.id).await?;
    let day = state.clock.today(user.tz());
    let mut json = to_json(std::slice::from_ref(&card), user, day).await?;
    Ok(Json(json.remove(0)).into_response())
}

#[derive(Deserialize, Default)]
pub struct CardQuery {
    /// Words in the title or notes, any case.
    q: Option<String>,
    /// Only what's on for that day: routines due then, tasks for then (today: also overdue
    /// and undated ones), habits.
    due: Option<String>,
    /// routine, habit or task.
    kind: Option<String>,
    /// `true`: the archived cards instead.
    archived: Option<bool>,
}

pub async fn cards_index(state: AppState, Authenticated(user): Me, Query(q): Query<CardQuery>) -> AppResult<Response> {
    let today = state.clock.today(user.tz());
    let mut list = if q.archived == Some(true) { cards::archived_for(user.id).await? } else { cards::visible_to(user.id).await? };
    if let Some(words) = q.q.as_deref().map(str::to_lowercase).filter(|w| !w.trim().is_empty()) {
        list.retain(|c| {
            let hay = format!("{} {}", c.title, c.notes.as_deref().unwrap_or("")).to_lowercase();
            words.split_whitespace().all(|w| hay.contains(w))
        });
    }
    if let Some(kind) = q.kind.as_deref() {
        let kind = Kind::parse(kind).ok_or_else(|| AppError::invalid("kind is routine, habit or task."))?;
        list.retain(|c| c.kind() == kind);
    }
    let day = match q.due.as_deref() {
        Some(raw) => {
            let day = day_from(raw, today)?;
            list.retain(|c| match c.kind() {
                Kind::Routine => c.is_due_on(day),
                Kind::Habit => true,
                Kind::Task => match c.due_on {
                    Some(d) if day == today => d.0 <= day,
                    Some(d) => d.0 == day,
                    None => day == today,
                },
            });
            day
        }
        None => today,
    };
    Ok(Json(to_json(&list, &user, day).await?).into_response())
}

pub async fn cards_show(state: AppState, Authenticated(user): Me, Path(id): Path<i64>) -> AppResult<Response> {
    one(&state, &user, id).await
}

/// A new card. `often` decides the kind, as on the card sheet: `once` (a task, the default),
/// `daily`, `days` (with `weekdays`), `every` (with `interval` and `unit`) or `count` (a habit).
#[derive(Deserialize, Default)]
pub struct NewCard {
    title: String,
    often: Option<String>,
    notes: Option<String>,
    difficulty: Option<i64>,
    shared: Option<bool>,
    /// Tasks: `YYYY-MM-DD`, today, tomorrow or +N.
    due_on: Option<String>,
    /// `HH:MM`: a set time for its reminder.
    at: Option<String>,
    /// `days`: mon, tue, … as the sheet sends them.
    #[serde(default)]
    weekdays: Vec<String>,
    /// `days`: 2 for every other week.
    days_every: Option<i64>,
    /// `every`: every N (days, weeks or months).
    interval: Option<i64>,
    unit: Option<String>,
    /// `every`: counted from the last time it was done.
    after: Option<bool>,
    start_on: Option<String>,
    per_day: Option<i64>,
    daily_cap: Option<i64>,
    #[serde(default)]
    parts: Vec<String>,
    emoji: Option<String>,
    /// Tasks: steps, in order.
    #[serde(default)]
    subtasks: Vec<String>,
}

pub async fn cards_create(state: AppState, Authenticated(user): Me, raw: Bytes) -> AppResult<Response> {
    let n: NewCard = body(&raw)?;
    let today = state.clock.today(user.tz());
    let often = n.often.clone().unwrap_or_else(|| "once".into());
    if !matches!(often.as_str(), "once" | "daily" | "days" | "every" | "count") {
        return AppError::invalid("often is once, daily, days, every or count.").fail();
    }
    let date = |raw: Option<&String>| raw.map(|d| day_from(d, today).map(|d| d.to_string())).transpose();
    let form = CardForm {
        kind: String::new(),
        title: n.title,
        difficulty: n.difficulty.map(|d| d.to_string()),
        notes: n.notes,
        shared: n.shared.filter(|s| *s).map(|_| "on".into()),
        repeat: None,
        interval: n.interval.map(|i| i.to_string()),
        unit: n.unit,
        weekdays: n.weekdays,
        start_on: date(n.start_on.as_ref())?,
        due_on: date(n.due_on.as_ref())?,
        daily_cap: n.daily_cap.map(|c| c.to_string()),
        per_day: n.per_day.map(|c| c.to_string()),
        parts: n.parts,
        often: Some(often),
        days_every: n.days_every.map(|d| d.to_string()),
        after: n.after.filter(|a| *a).map(|_| "on".into()),
        at_on: n.at.as_ref().map(|_| "on".into()),
        at_time: n.at.map(|a| minutes_from(&a).map(clock)).transpose()?,
        emoji: n.emoji,
        emoji_hue: None,
        sub_editor: (!n.subtasks.is_empty()).then(|| "on".into()),
        sub_id: Vec::new(),
        sub_title: n.subtasks,
    };
    let kind = form.kind_or(Kind::Task);
    let fields = form.fields(kind, today)?;
    let card = cards::create(user.id, kind, form.shared.is_some(), &fields, form.subtask_rows(), state.now()).await?;
    tracing::info!(user = user.id, card = card.id, kind = kind.as_str(), "card created over the API");
    let mut res = one(&state, &user, card.id).await?;
    *res.status_mut() = StatusCode::CREATED;
    Ok(res)
}

/// What a PATCH may change. Fields left out stay as they are; `null` clears one.
#[derive(Deserialize, Default)]
pub struct CardPatch {
    title: Option<String>,
    #[serde(default, deserialize_with = "present")]
    notes: Option<Option<String>>,
    difficulty: Option<i64>,
    /// Tasks only.
    #[serde(default, deserialize_with = "present")]
    due_on: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    at: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    emoji: Option<Option<String>>,
    /// The owner's call alone.
    shared: Option<bool>,
    archived: Option<bool>,
}

/// The card's stored fields, as [`cards::update`] takes them.
fn fields_of(c: &Card) -> Fields {
    Fields {
        title: c.title.clone(),
        notes: c.notes.clone(),
        difficulty: c.difficulty,
        recurrence: c.recurrence.clone(),
        start_on: c.start_on,
        due_on: c.due_on,
        daily_cap: c.daily_cap,
        per_day: c.per_day,
        parts: c.parts.clone(),
        at_time: c.at_time,
        emoji: c.emoji.clone(),
        emoji_hue: c.emoji_hue,
    }
}

pub async fn cards_update(state: AppState, Authenticated(user): Me, Path(id): Path<i64>, raw: Bytes) -> AppResult<Response> {
    let p: CardPatch = body(&raw)?;
    let card = cards::find_visible(id, user.id).await?;
    let today = state.clock.today(user.tz());
    let now = state.now();
    if p.shared.is_some() && card.user_id != user.id {
        return AppError::Forbidden("Only the owner decides who sees a card.").fail();
    }
    let mut f = fields_of(&card);
    if let Some(t) = &p.title {
        f.title = text::title(t, 120).ok_or_else(|| AppError::invalid("A card needs a title."))?;
    }
    if let Some(n) = &p.notes {
        f.notes = text::clip(n.as_deref(), 1000);
    }
    if let Some(d) = p.difficulty {
        f.difficulty = d.clamp(1, 5);
    }
    if let Some(e) = &p.emoji {
        f.emoji = text::emoji(e.as_deref());
        if f.emoji.is_none() {
            f.emoji_hue = None;
        }
    }
    if let Some(due) = &p.due_on {
        if card.kind() != Kind::Task {
            return AppError::invalid("Only one-offs have a date; routines follow their schedule.").fail();
        }
        f.due_on = due.as_deref().map(|d| day_from(d, today)).transpose()?.map(Day);
        if f.due_on.is_none() {
            // A set time belongs to a day.
            f.at_time = None;
        }
    }
    if let Some(at) = &p.at {
        f.at_time = at.as_deref().map(minutes_from).transpose()?;
        if f.at_time.is_some() {
            match card.kind() {
                Kind::Habit => return AppError::invalid("Habits are counted, not set for a time.").fail(),
                Kind::Task if f.due_on.is_none() => return AppError::invalid("A set time needs a date: give due_on too.").fail(),
                Kind::Routine if card.times_a_day() > 1 => {
                    return AppError::invalid("A set time is for something done once that day.").fail();
                }
                // A set time replaces the parts of the day.
                _ => f.parts = None,
            }
        }
    }
    if f != fields_of(&card) || p.shared.is_some() {
        let shared = (card.user_id == user.id).then_some(p.shared.unwrap_or(card.shared));
        cards::update(&card, card.kind(), shared, &f, None, now).await?;
    }
    if let Some(archived) = p.archived
        && archived != card.archived_at.is_some()
    {
        cards::set_archived(card.id, archived, now).await?;
    }
    one(&state, &user, card.id).await
}

#[derive(Deserialize, Default)]
pub struct CheckBody {
    /// Habits: taps to count at once.
    times: Option<i64>,
}

pub async fn cards_check(state: AppState, Authenticated(user): Me, Path(id): Path<i64>, raw: Bytes) -> AppResult<Response> {
    let b: CheckBody = body(&raw)?;
    let day = state.clock.today(user.tz());
    let checked = cards::check(id, user.id, day, b.times.unwrap_or(1).clamp(1, 50), state.now()).await?;
    let points = match checked {
        Checked::Earned(p) => {
            scheduler::card_done(&state, id, user.id).await;
            Some(p)
        }
        Checked::AlreadyDone => None,
    };
    let card = cards::find_visible(id, user.id).await?;
    let mut json = to_json(std::slice::from_ref(&card), &user, day).await?;
    Ok(Json(json!({ "points": points, "already_done": points.is_none(), "card": json.remove(0) })).into_response())
}

pub async fn cards_undo(state: AppState, Authenticated(user): Me, Path(id): Path<i64>) -> AppResult<Response> {
    let card = cards::find_visible(id, user.id).await?;
    let day = state.clock.today(user.tz());
    cards::undo(card.id, user.id, day, state.now()).await?;
    one(&state, &user, id).await
}

/// A task that's still open, or an error saying why not.
async fn open_task(id: i64, user: i64) -> AppResult<Card> {
    let card = cards::find_visible(id, user).await?;
    if card.kind() != Kind::Task {
        return AppError::invalid("Only one-offs have subtasks.").fail();
    }
    let mut conn = laravel::db::begin().await?;
    let done = !cards::completions_ever(&mut conn, &[card.id]).await?.is_empty();
    conn.commit().await?;
    if done {
        return AppError::invalid("That one is already done.").fail();
    }
    Ok(card)
}

#[derive(Deserialize, Default)]
pub struct NewStep {
    title: String,
}

pub async fn subtasks_create(state: AppState, Authenticated(user): Me, Path(id): Path<i64>, raw: Bytes) -> AppResult<Response> {
    let s: NewStep = body(&raw)?;
    let card = open_task(id, user.id).await?;
    cards::append_subtask(card.id, &s.title, state.now()).await?;
    let mut res = one(&state, &user, id).await?;
    *res.status_mut() = StatusCode::CREATED;
    Ok(res)
}

#[derive(Deserialize, Default)]
pub struct StepPatch {
    done: Option<bool>,
}

pub async fn subtasks_update(
    state: AppState,
    Authenticated(user): Me,
    Path((id, sid)): Path<(i64, i64)>,
    raw: Bytes,
) -> AppResult<Response> {
    let s: StepPatch = body(&raw)?;
    let done = s.done.ok_or_else(|| AppError::invalid("Send {\"done\": true} or false."))?;
    let card = open_task(id, user.id).await?;
    cards::set_subtask_done(card.id, sid, done, user.id, state.now()).await?;
    one(&state, &user, id).await
}

// ── Lists ────────────────────────────────────────────────────────────────

#[derive(Serialize)]
pub struct ListJson {
    id: i64,
    title: String,
    kind: String,
    emoji: String,
    shared: bool,
    mine: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    items: Option<Vec<lists::Item>>,
}

fn list_json(l: &lists::List, user: i64, items: Option<Vec<lists::Item>>) -> ListJson {
    ListJson {
        id: l.id,
        title: l.title.clone(),
        kind: l.kind.clone(),
        emoji: l.emoji().to_string(),
        shared: l.shared,
        mine: l.user_id == user,
        items,
    }
}

pub async fn lists_index(Authenticated(user): Me) -> AppResult<Response> {
    let all = lists::visible_to(user.id).await?;
    Ok(Json(all.iter().map(|l| list_json(l, user.id, None)).collect::<Vec<_>>()).into_response())
}

pub async fn lists_show(Authenticated(user): Me, Path(id): Path<i64>) -> AppResult<Response> {
    let list = lists::find_visible(id, user.id).await?;
    let items = lists::items(list.id).await?;
    Ok(Json(list_json(&list, user.id, Some(items))).into_response())
}

#[derive(Deserialize, Default)]
pub struct NewItem {
    title: String,
    quantity: Option<String>,
    note: Option<String>,
    link: Option<String>,
    emoji: Option<String>,
}

pub async fn items_create(state: AppState, Authenticated(user): Me, Path(id): Path<i64>, raw: Bytes) -> AppResult<Response> {
    let n: NewItem = body(&raw)?;
    let list = lists::find_visible(id, user.id).await?;
    let f = ItemForm { title: n.title, quantity: n.quantity, note: n.note, link: n.link, emoji: n.emoji };
    let item = lists::add_item(&list, user.id, &f, state.now()).await?;
    scheduler::list_item_added(&state, &list, user.id, &f.title).await;
    Ok((StatusCode::CREATED, Json(lists::item(list.id, item).await?)).into_response())
}

#[derive(Deserialize, Default)]
pub struct ItemPatch {
    /// open, got or missing.
    state: Option<String>,
    title: Option<String>,
    #[serde(default, deserialize_with = "present")]
    quantity: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    note: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    link: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    emoji: Option<Option<String>>,
}

pub async fn items_update(
    state: AppState,
    Authenticated(user): Me,
    Path((id, item)): Path<(i64, i64)>,
    raw: Bytes,
) -> AppResult<Response> {
    let p: ItemPatch = body(&raw)?;
    let list = lists::find_visible(id, user.id).await?;
    let item = lists::item(list.id, item).await?;
    let now = state.now();
    if p.title.is_some() || p.quantity.is_some() || p.note.is_some() || p.link.is_some() || p.emoji.is_some() {
        let keep = |patch: Option<Option<String>>, old: &Option<String>| patch.unwrap_or_else(|| old.clone());
        let f = ItemForm {
            title: p.title.unwrap_or_else(|| item.title.clone()),
            quantity: keep(p.quantity, &item.quantity),
            note: keep(p.note, &item.note),
            link: keep(p.link, &item.link),
            emoji: keep(p.emoji, &item.emoji),
        };
        lists::edit_item(&item, &f, now).await?;
    }
    if let Some(s) = p.state.as_deref() {
        lists::set_state(&item, s, user.id, now).await?;
    }
    Ok(Json(lists::item(list.id, item.id).await?).into_response())
}

pub async fn items_delete(state: AppState, Authenticated(user): Me, Path((id, item)): Path<(i64, i64)>) -> AppResult<Response> {
    let list = lists::find_visible(id, user.id).await?;
    let item = lists::item(list.id, item).await?;
    lists::remove_item(&item, state.now()).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
