//! Cards: the Cards page, the card sheet, and everything Today's buttons do.
//!
//! Every button on a card answers with that card alone (plus out-of-band updates to the
//! summary and section counts), so nothing else on the page moves under your thumb.

use std::collections::HashMap;

use axum::{
    extract::{Path, Query},
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::Form;
use serde::Deserialize;

use super::{auth::Me, back_to, is_htmx, pages::TodayList, render, AppState};
use crate::{
    domain::{sort_modes, text::safe_next, Kind},
    support::{AppError, AppResult},
    push::scheduler,
    repo::{
        cards::{self, Card, CardForm, Checked},
        users,
    },
    views::{
        owner_name,
        today::{self, CardFormView, CardView, Just},
        Shell,
    },
};

#[derive(Deserialize, Default)]
#[derive(serde::Serialize)]
pub struct Back {
    back: Option<String>,
}

impl Back {
    fn path(&self) -> &str {
        safe_next(self.back.as_deref())
    }
}

// ── The Cards page ───────────────────────────────────────────────────────

#[derive(serde::Serialize)]
pub struct CardRow {
    pub id: i64,
    pub title: String,
    pub emoji: String,
    pub hue: i64,
    pub difficulty: i64,
    pub shared: bool,
    pub owner: String,
    pub detail: String,
    pub mine: bool,
}

#[derive(serde::Serialize)]
pub struct Group {
    pub title: &'static str,
    pub cards: Vec<CardRow>,
}

impl super::View for CardsPage {
    const VIEW: &'static str = "cards.index";
}

#[derive(serde::Serialize)]
struct CardsPage {
    shell: Shell,
    groups: Vec<Group>,
    archived: Vec<CardRow>,
}

fn row(c: &Card, team: &[crate::models::User], me: i64, today: chrono::NaiveDate, reminders: bool) -> CardRow {
    let detail = c.plan(reminders).short(today);
    CardRow {
        id: c.id,
        title: c.title.clone(),
        emoji: c.emoji().to_string(),
        hue: c.hue(),
        difficulty: c.difficulty.clamp(1, 5),
        shared: c.shared,
        owner: owner_name(team, c.user_id, me),
        detail,
        mine: c.user_id == me,
    }
}

pub async fn index(state: AppState, me: Me) -> AppResult<Response> {
    let day = state.clock.today(me.user.tz());
    let team = users::team().await?;
    let live = cards::visible_to(me.user.id).await?;
    let reminders = crate::repo::push::prefs(me.user.id).await?.nudges != "off";
    // Grouped by the answer to "How often?", in the words the card sheet uses.
    let groups = [
        ("daily", "Every day"),
        ("days", "Certain days"),
        ("every", "Every few days"),
        ("once", "Once"),
        ("count", "Counted"),
    ]
    .into_iter()
    .map(|(k, title)| Group {
        title,
        cards: live
            .iter()
            .filter(|c| c.often() == k)
            .map(|c| row(c, &team, me.user.id, day, reminders))
            .collect(),
    })
    .filter(|g| !g.cards.is_empty())
    .collect();
    let archived = cards::archived_for(me.user.id)
        .await?
        .iter()
        .map(|c| row(c, &team, me.user.id, day, reminders))
        .collect();
    render(&CardsPage {
        shell: Shell::new(
            &me.user,
            "Cards",
            &me.session.csrf_token,
            state.version,
            day,
        ),
        groups,
        archived,
    })
}

// ── The sheet ────────────────────────────────────────────────────────────

impl super::View for EditSheet {
    const VIEW: &'static str = "cards._edit_sheet";
}

#[derive(serde::Serialize)]
struct EditSheet {
    f: CardFormView,
    back: String,
    csrf: String,
}

pub async fn edit(
    state: AppState,
    me: Me,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(back): Query<Back>,
) -> AppResult<Response> {
    if !is_htmx(&headers) {
        return Ok(Redirect::to("/cards").into_response());
    }
    let card = cards::find_visible(id, me.user.id).await?;
    let team = users::team().await?;
    let owner = team
        .iter()
        .find(|u| u.id == card.user_id)
        .map(|u| u.name.clone())
        .unwrap_or_default();
    let mut conn = laravel::db::begin().await?;
    let steps = cards::subtasks_of(&mut conn, &[card.id]).await?;
    // Commit, not drop: Laravel discards a connection whose transaction is dropped open.
    conn.commit().await?;
    let day = state.clock.today(me.user.tz());
    let reminders = crate::repo::push::prefs(me.user.id).await?.nudges != "off";
    render(&EditSheet {
        f: CardFormView::for_card(&card, &me.user, &owner, day, &steps, reminders),
        back: back.path().to_string(),
        csrf: me.session.csrf_token.clone(),
    })
}

pub async fn create(
    state: AppState,
    me: Me,
    Form(f): Form<CardForm>,
) -> AppResult<Response> {
    let kind = f.kind_or(Kind::parse(&f.kind).ok_or_else(|| AppError::invalid("Pick how often."))?);
    let day = state.clock.today(me.user.tz());
    let fields = f.fields(kind, day)?;
    let shared = f.shared.is_some();
    let card = cards::create(me.user.id,
        kind,
        shared,
        &fields,
        f.subtask_rows(),
        state.now(),
    )
    .await?;
    tracing::info!(
        user = me.user.id,
        card = card.id,
        kind = kind.as_str(),
        "card created"
    );
    Ok(Redirect::to(&format!("/#card-{}", card.id)).into_response())
}

pub async fn update(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
    Query(back): Query<Back>,
    Form(f): Form<CardForm>,
) -> AppResult<Response> {
    let card = cards::find_visible(id, me.user.id).await?;
    let day = state.clock.today(me.user.tz());
    // A routine can become a habit and back ("just count it" ↔ "every day"); a task stays a task.
    let kind = match (card.kind(), f.kind_or(card.kind())) {
        (Kind::Task, _) | (_, Kind::Task) => card.kind(),
        (_, k) => k,
    };
    let fields = f.fields(kind, day)?;
    // Only the owner decides who sees a card.
    let shared = (card.user_id == me.user.id).then_some(f.shared.is_some());
    cards::update(&card,
        kind,
        shared,
        &fields,
        f.subtask_rows(),
        state.now(),
    )
    .await?;
    Ok(back_to(Some(back.path())))
}

/// The sheet's sentence, as the form stands: what the card would do if saved now.
pub async fn describe(state: AppState, me: Me, Form(f): Form<CardForm>) -> AppResult<Response> {
    let day = state.clock.today(me.user.tz());
    let kind = f.kind_or(Kind::parse(&f.kind).unwrap_or(Kind::Routine));
    let mut f = f;
    if f.title.trim().is_empty() {
        // The sentence is about the schedule; an empty title shouldn't stop it.
        f.title = "-".into();
    }
    let reminders = crate::repo::push::prefs(me.user.id).await?.nudges != "off";
    let text = f.fields(kind, day)?.plan(kind, day, reminders).sentence(day);
    Ok(axum_html(&text))
}

fn axum_html(text: &str) -> Response {
    let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    ([(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")], escaped).into_response()
}

pub async fn archive(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
    Query(back): Query<Back>,
) -> AppResult<Response> {
    let card = cards::find_visible(id, me.user.id).await?;
    cards::set_archived(card.id, true, state.now()).await?;
    Ok(back_to(Some(if back.back.is_some() {
        back.path()
    } else {
        "/cards"
    })))
}

/// The archived card, if this person may see it (archived cards aren't "visible" on Today).
async fn archived_card(_state: &AppState, id: i64, me: i64) -> AppResult<Card> {
    cards::archived_for(me)
        .await?
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| AppError::NotFound.into())
}

pub async fn restore(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    let card = archived_card(&state, id, me.user.id).await?;
    cards::set_archived(card.id, false, state.now()).await?;
    Ok(back_to(Some("/cards")))
}

/// Deleting for good is the owner's call alone.
pub async fn delete(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    let card = archived_card(&state, id, me.user.id).await?;
    if card.user_id != me.user.id {
        return Err(AppError::Forbidden("Only the owner can do that.").into());
    }
    cards::delete_for_good(card.id, state.now()).await?;
    Ok(back_to(Some("/cards#archived")))
}

// ── Today's buttons ──────────────────────────────────────────────────────

/// One card, with the summary and section counts out of band.
impl super::View for CardPartial {
    const VIEW: &'static str = "today._card";
}

#[derive(serde::Serialize)]
struct CardPartial {
    c: CardView,
    t: today::Today,
}

/// Answers with the card that changed. If it left Today (archived elsewhere, say), the
/// whole list is sent instead, so the page never shows something stale.
async fn answer(
    state: &AppState,
    me: &Me,
    card_id: i64,
    just: Option<Just>,
) -> AppResult<Response> {
    let day = state.clock.today(me.user.tz());
    let t = today::load(&me.user,
        day,
        &state.clock.rollover_label(),
        just,
    )
    .await?;
    if let Some(c) = t.card(card_id).cloned() {
        return render(&CardPartial { c, t });
    }
    let shell = Shell::new(
        &me.user,
        "Today",
        &me.session.csrf_token,
        state.version,
        day,
    );
    let mut r = render(&TodayList { shell, t })?;
    r.headers_mut().insert(
        "hx-retarget",
        axum::http::HeaderValue::from_static("#today"),
    );
    r.headers_mut().insert(
        "hx-reswap",
        axum::http::HeaderValue::from_static("outerHTML"),
    );
    Ok(r)
}

/// Habit taps made on the device and sent together (`times`), from any form body or none:
/// htmx, a page-hide beacon or a plain button all reach this.
fn times(body: &[u8]) -> i64 {
    form_urlencoded::parse(body)
        .find(|(k, _)| k == "times")
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(1)
}

pub async fn check(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
    body: axum::body::Bytes,
) -> AppResult<Response> {
    let day = state.clock.today(me.user.tz());
    let checked = cards::check(id, me.user.id, day, times(&body), state.now()).await?;
    let gained = match checked {
        Checked::Earned(p) => {
            scheduler::card_done(&state, id, me.user.id).await;
            Some(p)
        }
        Checked::AlreadyDone => None,
    };
    answer(
        &state,
        &me,
        id,
        Some(Just {
            card_id: id,
            gained,
        }),
    )
    .await
}

pub async fn undo(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    let card = cards::find_visible(id, me.user.id).await?;
    let day = state.clock.today(me.user.tz());
    cards::undo(card.id, me.user.id, day, state.now()).await?;
    answer(&state, &me, id, None).await
}

/// A task that's still open, or an error saying why not.
async fn open_task(_state: &AppState, id: i64, me: i64) -> AppResult<Card> {
    let card = cards::find_visible(id, me).await?;
    if card.kind() != Kind::Task {
        return Err(AppError::invalid("Only one-offs have subtasks.").into());
    }
    let mut conn = laravel::db::begin().await?;
    let done = !cards::completions_ever(&mut conn, &[card.id]).await?.is_empty();
    conn.commit().await?;
    if done {
        return Err(AppError::invalid("That one is already done.").into());
    }
    Ok(card)
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct SubtaskForm {
    done: String,
}

pub async fn subtask(
    state: AppState,
    me: Me,
    Path((id, sid)): Path<(i64, i64)>,
    Form(f): Form<SubtaskForm>,
) -> AppResult<Response> {
    let card = open_task(&state, id, me.user.id).await?;
    cards::set_subtask_done(card.id,
        sid,
        f.done == "true",
        me.user.id,
        state.now(),
    )
    .await?;
    answer(&state, &me, id, None).await
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct NewStep {
    title: String,
}

pub async fn add_subtask(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
    Form(f): Form<NewStep>,
) -> AppResult<Response> {
    let card = open_task(&state, id, me.user.id).await?;
    cards::append_subtask(card.id, &f.title, state.now()).await?;
    answer(&state, &me, id, None).await
}

// ── Arranging Today ──────────────────────────────────────────────────────

async fn whole_list(state: &AppState, user_id: i64, csrf: &str) -> AppResult<Response> {
    let user = users::by_id(user_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let day = state.clock.today(user.tz());
    let t = today::load(&user, day, &state.clock.rollover_label(), None).await?;
    render(&TodayList {
        shell: Shell::new(&user, "Today", csrf, state.version, day),
        t,
    })
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct SortForm {
    kind: String,
    mode: String,
}

pub async fn sort(
    state: AppState,
    me: Me,
    Form(f): Form<SortForm>,
) -> AppResult<Response> {
    if Kind::parse(&f.kind).is_none() || !sort_modes(&f.kind).contains(&f.mode.as_str()) {
        return Err(AppError::invalid("Unknown way to sort.").into());
    }
    let mut prefs = me.user.prefs();
    prefs.sort.insert(f.kind, f.mode);
    users::set_card_prefs(me.user.id, &prefs, state.now()).await?;
    whole_list(&state, me.user.id, &me.session.csrf_token).await
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct OrderForm {
    kind: String,
    #[serde(default)]
    ids: Vec<i64>,
}

/// A section in a hand-made order (after a drag). Ids this person can't see, or of
/// another kind, are dropped.
pub async fn order(
    state: AppState,
    me: Me,
    Form(f): Form<OrderForm>,
) -> AppResult<Response> {
    let Some(kind) = Kind::parse(&f.kind) else {
        return Err(AppError::invalid("Unknown section.").into());
    };
    let visible: HashMap<i64, Kind> = cards::visible_to(me.user.id)
        .await?
        .iter()
        .map(|c| (c.id, c.kind()))
        .collect();
    let ids: Vec<i64> = f
        .ids
        .into_iter()
        .filter(|id| visible.get(id) == Some(&kind))
        .take(500)
        .collect();
    let mut prefs = me.user.prefs();
    prefs.order.insert(kind.as_str().to_string(), ids);
    prefs
        .sort
        .insert(kind.as_str().to_string(), "custom".to_string());
    users::set_card_prefs(me.user.id, &prefs, state.now()).await?;
    whole_list(&state, me.user.id, &me.session.csrf_token).await
}
