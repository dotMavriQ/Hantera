//! Smart days in the browser: the buttons on a reminder, the evening quick check, and a
//! local preview of what the reminders would do and why.

use axum::{
    extract::{Path, Query},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;

use super::{auth::Me, render, AppState};
use crate::{
    domain::smart::{self, Need},
    repo::{cards, push as store},
    support::{AppError, AppResult, At},
    views::{smart as plan, today, Shell},
};

/// A button on a reminder: `done`, `later` (an hour) or `skip` (for the rest of the day).
/// Sent by the service worker, so it answers with no page.
pub async fn nudge_action(
    state: AppState,
    me: Me,
    Path((id, action)): Path<(i64, String)>,
) -> AppResult<Response> {
    let card = store::smart_card(me.user.id, id).await?.ok_or(AppError::NotFound)?;
    let day = state.clock.today(me.user.tz());
    let now = state.now();
    match action.as_str() {
        "done" => {
            // Already done, or not doable any more (a routine no longer due): nothing to do.
            if let Ok(cards::Checked::Earned(_)) = cards::check(card, me.user.id, day, 1, now).await {
                crate::push::scheduler::card_done(&state, card, me.user.id).await;
            }
        }
        "later" => store::hold(me.user.id, card, day.into(), Some(At(now.0 + chrono::Duration::hours(1)))).await?,
        "skip" => store::hold(me.user.id, card, day.into(), None).await?,
        _ => return Err(AppError::NotFound.into()),
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

impl super::View for CheckPage {
    const VIEW: &'static str = "check.index";
}

#[derive(serde::Serialize)]
pub struct CheckPage {
    pub shell: Shell,
    pub t: today::Today,
}

/// The evening quick check: today's open essentials on one page, to tick off at once.
pub async fn check(state: AppState, me: Me) -> AppResult<Response> {
    let day = state.clock.today(me.user.tz());
    let t = today::load(&me.user, day, &state.clock.rollover_label(), None).await?;
    render(&CheckPage {
        shell: Shell::new(&me.user, "Quick check", &me.session.csrf_token, state.version, day),
        t,
    })
}

#[derive(Debug, Deserialize)]
pub struct PreviewQuery {
    /// Pretend it's this time today ("HH:MM").
    at: Option<String>,
    /// What "Send this now" did.
    sent: Option<String>,
}

/// "Send this now" on the preview page: pushes the reminder for the most pressing card to
/// this person's devices straight away, buttons and all, whatever the budget says. Logged as
/// a test, so it doesn't use up the day's reminders.
pub async fn send_now(state: AppState, me: Me) -> AppResult<Response> {
    if !state.config.smart_preview {
        return Err(AppError::NotFound.into());
    }
    let (ctx, all, items) = plan::load(&me.user, &state.clock).await?;
    let ranked = plan::candidates(&ctx, &items, false);
    let pick = ranked.first().cloned().or_else(|| {
        items.first().map(|i| smart::Candidate { card_id: i.card_id, score: 0.0, reason: "Test reminder".into(), owed: 0 })
    });
    let Some(top) = pick else {
        return Ok(axum::response::Redirect::to("/smart?sent=nothing").into_response());
    };
    let card = all.iter().find(|c| c.id == top.card_id).ok_or(AppError::NotFound)?;
    let title = format!("{} {}", card.emoji(), card.title);
    let key = format!("{}", state.now().0.timestamp_micros());
    let id = store::claim(me.user.id, "smart-test", &key, &title, &top.reason, "/", state.now())
        .await?
        .ok_or(AppError::NotFound)?;
    store::set_card(id, card.id).await?;
    let msg = crate::push::Message {
        title,
        body: top.reason,
        url: format!("/#card-{}", card.id),
        tag: "smart".into(),
        id: Some(id),
        actions: vec![
            crate::push::Action { action: "done", title: "Done" },
            crate::push::Action { action: "later", title: "Later" },
            crate::push::Action { action: "skip", title: "Skip today" },
        ],
        urgency: crate::push::Urgency::High,
        ttl: 600,
    };
    let out = state.pusher.send_to_user(me.user.id, &msg).await?;
    store::finish(id, out.status(), i64::try_from(out.delivered).unwrap_or(0)).await?;
    Ok(axum::response::Redirect::to(&format!("/smart?sent={}", out.status())).into_response())
}

#[derive(serde::Serialize)]
pub struct Row {
    title: String,
    emoji: String,
    need: String,
    done: i64,
    when: String,
    usual: String,
    steps: Vec<String>,
    score: Option<String>,
    reason: String,
    ignored: usize,
    held: bool,
    pressing: bool,
}

#[derive(serde::Serialize)]
pub struct PreviewPage {
    shell: Shell,
    at: String,
    waking: String,
    level: String,
    budget: usize,
    sent_today: usize,
    since_last: Option<i64>,
    verdict: String,
    sent: Option<String>,
    rows: Vec<Row>,
    learned: Vec<(String, String)>,
}

impl super::View for PreviewPage {
    const VIEW: &'static str = "check.preview";
}

/// What the reminders would do now (or at `?at=HH:MM`), card by card, and why.
pub async fn preview(state: AppState, me: Me, Query(q): Query<PreviewQuery>) -> AppResult<Response> {
    if !state.config.smart_preview {
        return Err(AppError::NotFound.into());
    }
    let (mut ctx, all, items) = plan::load(&me.user, &state.clock).await?;
    if let Some((h, m)) = q.at.as_deref().and_then(|s| s.split_once(':')) {
        if let (Ok(h), Ok(m)) = (h.parse::<i32>(), m.parse::<i32>()) {
            // Before the rollover hour it still counts as the evening before.
            let h = if h < i32::try_from(state.clock.rollover_hour).unwrap_or(6) { h + 24 } else { h };
            ctx.now = h * 60 + m;
            ctx.since_last = None;
        }
    }
    let candidates = plan::candidates(&ctx, &items, true);
    let verdict = match smart::pick(candidates.clone(), ctx.sent_today, &ctx.level, ctx.since_last, ctx.now, ctx.waking) {
        Some((top, more)) => {
            let title = all.iter().find(|c| c.id == top.card_id).map_or_else(String::new, |c| format!("{} {}", c.emoji(), c.title));
            format!("Would send: “{title}: {}”{}", top.reason, if more > 0 { format!(" (+{more} more waiting)") } else { String::new() })
        }
        None if ctx.sent_today >= smart::budget(&ctx.level) => "Would send nothing: today's reminders are used up.".into(),
        None if ctx.since_last.is_some_and(|m| m < smart::min_gap(&ctx.level)) => "Would send nothing: the last reminder was too recent.".into(),
        None => "Would send nothing: nothing is pressing enough right now.".into(),
    };
    let mut rows: Vec<Row> = items
        .iter()
        .filter_map(|i| {
            let card = all.iter().find(|c| c.id == i.card_id)?;
            let profile = ctx.profiles.get(&i.card_id);
            let c = candidates.iter().find(|c| c.card_id == i.card_id);
            Some(Row {
                title: card.title.clone(),
                emoji: card.emoji().to_string(),
                need: match i.need {
                    Need::Times(n) => format!("{n}× today"),
                    Need::DueToday => "Due today".into(),
                    Need::Overdue(d) => format!("{d} day{} overdue", if d == 1 { "" } else { "s" }),
                },
                done: i.done,
                when: if i.parts.is_empty() { "Any time".into() } else { i.parts.iter().map(|p| p.label()).collect::<Vec<_>>().join(", ") },
                usual: profile.and_then(smart::Profile::usual_label).unwrap_or_else(|| "not learned".into()),
                steps: smart::steps(i, ctx.waking, profile)
                    .iter()
                    .map(|s| format!("{}–{}, remind from {}{}", smart::clock(s.open), smart::clock(s.due), smart::clock(s.nudge_at), if s.learned { " (learned)" } else { "" }))
                    .collect(),
                score: c.map(|c| format!("{:.2}", c.score)),
                reason: c.map_or_else(|| "Nothing owed yet".into(), |c| c.reason.clone()),
                ignored: ctx.ignored.get(&i.card_id).copied().unwrap_or(0),
                held: ctx.held.contains(&i.card_id),
                pressing: c.is_some_and(|c| c.score >= smart::THRESHOLD),
            })
        })
        .collect();
    rows.sort_by(|a, b| b.score.cmp(&a.score));
    let mut learned: Vec<(String, String)> = all
        .iter()
        .filter_map(|c| Some((format!("{} {}", c.emoji(), c.title), ctx.profiles.get(&c.id)?.usual_label()?)))
        .collect();
    learned.sort();
    let day = state.clock.today(me.user.tz());
    render(&PreviewPage {
        shell: Shell::new(&me.user, "Reminders preview", &me.session.csrf_token, state.version, day),
        at: smart::clock(ctx.now),
        waking: format!("{}–{}", smart::clock(ctx.waking.start), smart::clock(ctx.waking.end)),
        budget: smart::budget(&ctx.level),
        level: ctx.level,
        sent_today: ctx.sent_today,
        since_last: ctx.since_last,
        verdict,
        sent: q.sent.map(|s| match s.as_str() {
            "sent" => "Sent to your devices.".to_string(),
            "no_devices" => "No devices: turn notifications on in Settings first.".to_string(),
            "nothing" => "Nothing to send: no essentials today.".to_string(),
            other => format!("Push result: {other}"),
        }),
        rows,
        learned,
    })
}
