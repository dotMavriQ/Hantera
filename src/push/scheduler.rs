//! The notification scheduler, and the pushes that follow what people do.
//!
//! Every minute `tick` looks at each person's local time and sends what's due: the morning
//! plan, the evening nudge, the Sunday recap. Each one is first *claimed* in the
//! `notifications` table under a key like `morning:2026-12-11`, so a restart, a slow tick or
//! two servers can never send the same one twice. Claims only happen inside a short window
//! after the chosen hour, so a server that was down at 08:00 doesn't wake anyone at noon.
//!
//! The same minute also does the housekeeping that the old app did on page loads: finished
//! tasks move to history, expired sessions and links are cleared.

use chrono::{Datelike, Weekday};

use super::{Message, Urgency};
use crate::{
    models::User,
    repo::{
        auth, cards,
        lists::List,
        push as store,
        users,
    },
    views::{today, week},
    http::handlers::Hantera,
};

/// Hours after the chosen time in which a scheduled message may still go out.
const WINDOW_HOURS: u32 = 2;

/// One pass. Safe to call any time, as often as you like.
///
/// # Errors
/// On a database error.
pub async fn tick(state: &Hantera) -> laravel::Result<()> {
    let now = state.now();
    let team = users::team().await?;
    let clock = state.clock;
    let tz_of = |id: i64| {
        team.iter()
            .find(|u| u.id == id)
            .map_or(chrono_tz::Europe::Lisbon, User::tz)
    };
    let moved = cards::retire_finished(|owner| clock.today(tz_of(owner)), now).await?;
    if moved > 0 {
        tracing::info!(moved, "finished tasks moved to history");
    }
    auth::prune(now).await?;

    for user in team.iter().filter(|u| !u.is_pending()) {
        if store::of_user(user.id).await?.is_empty() {
            continue;
        }
        let prefs = store::prefs(user.id).await?;
        let hour = clock.hour(user.tz());
        // Set times are promises the person made themselves: kept even in quiet hours.
        let loaded = if prefs.nudges == "off" { None } else { Some(crate::views::smart::load(user, &state.clock).await?) };
        let kept = match &loaded {
            Some(l) => at_times(state, user, l).await?,
            None => false,
        };
        if prefs.is_quiet(hour) {
            continue;
        }
        let in_window = |at: i64| {
            let at = u32::try_from(at).unwrap_or(0);
            hour >= at && hour < at + WINDOW_HOURS
        };
        let day = clock.today(user.tz());

        if prefs.morning && in_window(prefs.morning_hour) {
            let t = today::load(user, day, &clock.rollover_label(), None).await?;
            let routines: Vec<&str> = t.routines.due.iter().map(|c| c.title.as_str()).collect();
            // Dated one-offs always belong in the plan; overdue ones are nagged about by the
            // reminders until done.
            let tasks: Vec<&str> = t.tasks_due().map(|c| c.title.as_str()).collect();
            if !routines.is_empty() || !tasks.is_empty() {
                let n = routines.len() + tasks.len();
                let title = format!("{n} thing{} today", plural(n));
                let body = names(routines.iter().chain(&tasks).copied());
                send(
                    &state,
                    user,
                    "morning",
                    &format!("{day}"),
                    title,
                    body,
                    "/",
                    Urgency::Normal,
                    4 * 3600,
                )
                .await?;
            }
        }

        if prefs.evening && in_window(prefs.evening_hour) {
            let t = today::load(user, day, &clock.rollover_label(), None).await?;
            // Every essential still open, not just routines: the quick check lists them all.
            let open: Vec<&str> = t
                .open_ids
                .iter()
                .filter_map(|id| t.card(*id))
                .map(|c| c.title.as_str())
                .collect();
            if !open.is_empty() {
                let title = format!("Quick check: {} still open", open.len());
                send(
                    &state,
                    user,
                    "evening",
                    &format!("{day}"),
                    title,
                    names(open.into_iter()),
                    "/check",
                    Urgency::Normal,
                    2 * 3600,
                )
                .await?;
            }
        }

        if let Some(l) = loaded.as_ref().filter(|_| !kept) {
            nudge(state, user, l).await?;
        }

        if prefs.weekly_recap && day.weekday() == Weekday::Sun && in_window(19) {
            let w = week::load(user, day, 0).await?;
            if let Some(pos) = w.board.iter().position(|r| r.is_me) {
                let mine = &w.board[pos];
                let title = format!("Your week: {} pts", mine.points);
                let body = if w.board.len() > 1 {
                    let lead = &w.board[0];
                    if pos == 0 {
                        format!(
                            "You're first, with {} cleared. The week closes tonight.",
                            mine.cleared
                        )
                    } else {
                        format!(
                            "#{} of {}. {} leads with {} pts. Still time tonight.",
                            pos + 1,
                            w.board.len(),
                            lead.member.name,
                            lead.points
                        )
                    }
                } else {
                    format!("{} cleared this week.", mine.cleared)
                };
                let key = format!("{}-W{:02}", day.iso_week().year(), day.iso_week().week());
                send(
                    &state,
                    user,
                    "weekly",
                    &key,
                    title,
                    body,
                    "/week",
                    Urgency::Low,
                    6 * 3600,
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// The smart reminder, if one is due: the single most pressing essential, within the day's
/// budget and never too soon after the last one. See [`crate::domain::smart`].
type Loaded = (crate::views::smart::Context, Vec<crate::repo::cards::Card>, Vec<crate::domain::smart::Item>);

fn actions() -> Vec<super::Action> {
    vec![
        super::Action { action: "done", title: "Done" },
        super::Action { action: "later", title: "Later" },
        super::Action { action: "skip", title: "Skip today" },
    ]
}

/// Reminders at a set time: each card once a day, at its time, whatever the budget. True if
/// one went out (then the smart reminder waits for the next minute).
async fn at_times(state: &Hantera, user: &User, (ctx, all, items): &Loaded) -> laravel::Result<bool> {
    let mut sent = false;
    for item in items.iter().filter(|i| crate::domain::smart::at_time_due(i, ctx.now) && !ctx.held.contains(&i.card_id)) {
        let Some(card) = all.iter().find(|c| c.id == item.card_id) else { continue };
        let title = format!("{} {}", card.emoji(), card.title);
        let body = format!("Set for {}", crate::domain::smart::clock(item.at.unwrap_or(0)));
        let key = format!("{}#{}", ctx.day, card.id);
        let Some(id) = store::claim(user.id, "at", &key, &title, &body, "/", state.now()).await? else {
            continue;
        };
        store::set_card(id, card.id).await?;
        let msg = Message {
            title,
            body,
            url: format!("/#card-{}", card.id),
            tag: format!("at-{}", card.id),
            id: Some(id),
            actions: actions(),
            urgency: Urgency::High,
            ttl: 3 * 3600,
        };
        let out = state.pusher.send_to_user(user.id, &msg).await?;
        store::finish(id, out.status(), i64::try_from(out.delivered).unwrap_or(0)).await?;
        tracing::info!(user = user.id, card = card.id, status = out.status(), "set-time reminder");
        sent = true;
    }
    Ok(sent)
}

async fn nudge(state: &Hantera, user: &User, (ctx, all, items): &Loaded) -> laravel::Result<()> {
    // Someone who's using Hantera right now doesn't need their phone to buzz.
    if ctx.last_tap.is_some_and(|m| m < 15) {
        return Ok(());
    }
    let candidates = crate::views::smart::candidates(ctx, items, true);
    let Some((top, more)) = crate::domain::smart::pick(candidates, ctx.sent_today, &ctx.level, ctx.since_last, ctx.now, ctx.waking) else {
        return Ok(());
    };
    let Some(card) = all.iter().find(|c| c.id == top.card_id) else {
        return Ok(());
    };
    let title = format!("{} {}", card.emoji(), card.title);
    let body = if more > 0 { format!("{} · {more} more waiting", top.reason) } else { top.reason };
    // The nth reminder of the day: two runs at once can't both send the same one.
    let key = format!("{}#{}", ctx.day, ctx.sent_today + 1);
    let Some(id) = store::claim(user.id, "smart", &key, &title, &body, "/", state.now()).await? else {
        return Ok(());
    };
    store::set_card(id, card.id).await?;
    let msg = Message {
        title,
        body,
        url: format!("/#card-{}", card.id),
        tag: "smart".into(),
        id: Some(id),
        actions: actions(),
        urgency: Urgency::Normal,
        ttl: 3600,
    };
    let out = state.pusher.send_to_user(user.id, &msg).await?;
    store::finish(id, out.status(), i64::try_from(out.delivered).unwrap_or(0)).await?;
    tracing::info!(user = user.id, card = card.id, key, status = out.status(), "smart reminder");
    Ok(())
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// "Walk, Dishes and 3 more".
fn names<'a>(titles: impl Iterator<Item = &'a str>) -> String {
    let all: Vec<&str> = titles.collect();
    match all.len() {
        0 => String::new(),
        1..=3 => all.join(", "),
        n => format!("{} and {} more", all[..3].join(", "), n - 3),
    }
}

/// Claims, then sends. Nothing happens if it was claimed before.
#[allow(clippy::too_many_arguments)]
async fn send(
    state: &Hantera,
    user: &User,
    kind: &str,
    key: &str,
    title: String,
    body: String,
    url: &str,
    urgency: Urgency,
    ttl: u64,
) -> laravel::Result<()> {
    let Some(id) = store::claim(user.id,
        kind,
        key,
        &title,
        &body,
        url,
        state.now(),
    )
    .await?
    else {
        return Ok(());
    };
    let msg = Message {
        title,
        body,
        url: url.into(),
        tag: kind.into(),
        id: Some(id),
        actions: vec![],
        urgency,
        ttl,
    };
    let out = state.pusher.send_to_user(user.id, &msg).await?;
    store::finish(id,
        out.status(),
        i64::try_from(out.delivered).unwrap_or(0),
    )
    .await?;
    tracing::info!(
        user = user.id,
        kind,
        key,
        status = out.status(),
        "notification"
    );
    Ok(())
}

/// Tells the others with notifications on, in the background, so the request isn't held up.
/// What an activity push says, and under which dedupe key.
struct Activity {
    kind: &'static str,
    key: String,
    title: String,
    body: String,
    url: String,
}

/// Tells the rest of the team, in the background so the person who acted isn't kept waiting.
/// When pushes are only captured (tests), it runs before returning instead: background work
/// must not outlive the request that started it, or it writes into the next test's database.
async fn spread(state: &Hantera, doer: i64, want: fn(&store::Prefs) -> bool, a: Activity) {
    let Activity {
        kind,
        key,
        title,
        body,
        url,
    } = a;
    let work = async move {
        let result: laravel::Result<()> = async {
            let state = crate::http::handlers::state().await?;
            for user in users::team()
                .await?
                .iter()
                .filter(|u| u.id != doer && !u.is_pending())
            {
                let prefs = store::prefs(user.id).await?;
                if !want(&prefs) || prefs.is_quiet(state.clock.hour(user.tz())) {
                    continue;
                }
                send(
                    &state,
                    user,
                    kind,
                    &key,
                    title.clone(),
                    body.clone(),
                    &url,
                    Urgency::Low,
                    3600,
                )
                .await?;
            }
            Ok(())
        }
        .await;
        if let Err(e) = result {
            tracing::warn!(error = %e, kind, "activity push failed");
        }
    };
    if matches!(state.pusher.transport, super::Transport::Capture(_)) {
        work.await;
    } else {
        laravel::task::spawn(work);
    }
}

/// Someone finished a shared card: tell the rest of the team (if they want to know).
pub async fn card_done(state: &Hantera, card_id: i64, doer: i64) {
    let Ok(mut conn) = laravel::db::begin().await else {
        return;
    };
    let found = cards::find(&mut conn, card_id).await;
    // Commit, not drop: Laravel discards a connection whose transaction is dropped open.
    let _ = conn.commit().await;
    let Ok(Some(card)) = found else {
        return;
    };
    if !card.shared || card.kind() == crate::domain::Kind::Habit {
        return;
    }
    let Ok(Some(who)) = users::by_id(doer).await else {
        return;
    };
    let day = state.clock.today(who.tz());
    spread(
        state,
        doer,
        |p| p.team_activity,
        Activity {
            kind: "team",
            key: format!("card:{card_id}:{day}"),
            title: format!("{} {}", card.emoji(), card.title),
            body: format!("Done by {}", who.name),
            url: "/".into(),
        },
    )
    .await;
}

/// Someone added to a shared list. At most one push per list and person every 10 minutes,
/// so filling a shopping list doesn't buzz everyone's phone twenty times.
pub async fn list_item_added(state: &Hantera, list: &List, doer: i64, item: &str) {
    if !list.shared {
        return;
    }
    let Ok(Some(who)) = users::by_id(doer).await else {
        return;
    };
    let bucket = state.now().timestamp() / 600;
    let item = crate::domain::text::split_quantity(item).0;
    spread(
        state,
        doer,
        |p| p.list_activity,
        Activity {
            kind: "list",
            key: format!("list:{}:{doer}:{bucket}", list.id),
            title: format!("{} {}", list.emoji(), list.title),
            body: format!("{} is adding things, starting with {item}", who.name),
            url: format!("/lists/{}", list.id),
        },
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::names;

    #[test]
    fn lists_names() {
        assert_eq!(names(["A"].into_iter()), "A");
        assert_eq!(names(["A", "B", "C"].into_iter()), "A, B, C");
        assert_eq!(
            names(["A", "B", "C", "D", "E"].into_iter()),
            "A, B, C and 2 more"
        );
    }
}
