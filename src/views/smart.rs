//! Smart days for one person, right now: the glue between the database and
//! [`crate::domain::smart`]. Today's "Next up", the scheduler's reminders and the local
//! preview page all ask this module, so they always agree.

use std::collections::{HashMap, HashSet};

use chrono::{Duration, NaiveDate, NaiveDateTime};

use crate::{
    domain::{
        day::Clock,
        smart::{self, Candidate, Item, Need, Profile, TapAt, Waking},
        Kind,
    },
    models::User,
    repo::{
        cards::{self, Card, Completion},
        push as store,
    },
    support::AppResult,
};

/// How far back usual times are learned from: long enough to see a habit, short enough to
/// follow someone whose days change.
pub const LEARN_DAYS: i64 = 28;

/// Everything needed to judge one person's day.
#[derive(Debug, Clone)]
pub struct Context {
    pub day: NaiveDate,
    pub waking: Waking,
    /// Minutes since local midnight of the household day.
    pub now: i32,
    pub profiles: HashMap<i64, Profile>,
    pub held: HashSet<i64>,
    /// Reminders per card in the last week that weren't followed by a tap within two hours.
    pub ignored: HashMap<i64, usize>,
    pub level: String,
    /// Smart reminders already sent today, and minutes since the last one.
    pub sent_today: usize,
    pub since_last: Option<i64>,
    /// Today's smart reminders: (card, minute of the day sent).
    pub sent_log: Vec<(i64, i32)>,
    /// Minutes since this person last tapped anything.
    pub last_tap: Option<i64>,
}

fn minute_of(day: NaiveDate, local: NaiveDateTime) -> i32 {
    let midnight = day.and_hms_opt(0, 0, 0).unwrap_or_default();
    i32::try_from((local - midnight).num_minutes()).unwrap_or(0)
}

/// # Errors
/// On a database error.
pub async fn context(user: &User, clock: &Clock) -> AppResult<Context> {
    let tz = user.tz();
    let day = clock.today(tz);
    let now_at = clock.now();
    let prefs = store::prefs(user.id).await?;
    let taps = cards::taps_of(user.id, day - Duration::days(LEARN_DAYS)).await?;
    let learned: Vec<TapAt> = taps
        .iter()
        .filter_map(|t| {
            let local = t.at.with_timezone(&tz).naive_local();
            Some(TapAt {
                card_id: t.card_id?,
                day: i64::from(chrono::Datelike::num_days_from_ce(&t.day.0)),
                minute: minute_of(t.day.0, local),
                at: t.at.timestamp(),
            })
        })
        .collect();
    let profiles = smart::learn(&learned);

    let week_ago = now_at - Duration::days(7);
    let sent = store::smart_since(user.id, week_ago.into()).await?;
    let mut ignored: HashMap<i64, usize> = HashMap::new();
    for (card, at) in &sent {
        let Some(card) = card else { continue };
        let at = at.timestamp();
        let acted = learned.iter().any(|t| t.card_id == *card && t.at >= at && t.at <= at + 2 * 3600);
        // A reminder from the last two hours can still be acted on: don't count it yet.
        if !acted && now_at.timestamp() - at > 2 * 3600 {
            *ignored.entry(*card).or_default() += 1;
        }
    }
    let start_of_day = clock.local(tz) - Duration::minutes(i64::from(minute_of(day, clock.local(tz))));
    let is_today = |at: i64| {
        chrono::DateTime::from_timestamp(at, 0).is_some_and(|t| t.with_timezone(&tz).naive_local() >= start_of_day)
    };
    let today_sent: Vec<i64> = sent.iter().map(|(_, at)| at.timestamp()).filter(|at| is_today(*at)).collect();
    let sent_log: Vec<(i64, i32)> = sent
        .iter()
        .filter(|(_, at)| is_today(at.timestamp()))
        .filter_map(|(card, at)| Some((card.as_ref().copied()?, minute_of(day, at.with_timezone(&tz).naive_local()))))
        .collect();
    Ok(Context {
        day,
        waking: Waking::from_quiet(prefs.quiet_start, prefs.quiet_end),
        now: minute_of(day, clock.local(tz)),
        profiles,
        held: store::held(user.id, day.into(), now_at.into()).await?.into_iter().collect(),
        ignored,
        level: prefs.nudges,
        sent_today: today_sent.len(),
        sent_log,
        since_last: today_sent.last().map(|at| (now_at.timestamp() - at) / 60),
        last_tap: taps.iter().map(|t| t.at.timestamp()).max().map(|at| (now_at.timestamp() - at) / 60),
    })
}

/// What each of today's cards asks of today. Cards with nothing to ask (habits, tasks
/// without a date due, routines not due) aren't here.
#[must_use]
pub fn items(all: &[Card], on_today: &[Completion], tasks_ever: &[Completion], me: i64, day: NaiveDate) -> Vec<Item> {
    all.iter()
        .filter(|c| c.archived_at.is_none())
        .filter_map(|card| {
            let counts = |c: &&Completion| c.card_id == Some(card.id) && card.counts(c.user_id, me);
            let done: i64 = on_today.iter().filter(counts).map(|c| c.count).sum();
            let parts = smart::parse_parts(card.parts.as_deref());
            let need = match card.kind() {
                Kind::Routine if card.is_due_on(day) => Need::Times(card.times_a_day()),
                Kind::Habit => return None,
                Kind::Task => {
                    if tasks_ever.iter().any(|c| c.card_id == Some(card.id) && card.counts(c.user_id, me)) {
                        return None;
                    }
                    let late = (day - card.due_on?.0).num_days();
                    match late {
                        0 => Need::DueToday,
                        d if d > 0 => Need::Overdue(d),
                        _ => return None,
                    }
                }
                Kind::Routine => return None,
            };
            let at = card.at_time.and_then(|m| i32::try_from(m).ok());
            Some(Item { card_id: card.id, need, done, parts, at })
        })
        .collect()
}

/// Every card that could be worth a reminder now, most pressing first. `backoff`: weigh in
/// ignored reminders (the scheduler does; "Next up" in the app doesn't).
#[must_use]
pub fn candidates(ctx: &Context, items: &[Item], backoff: bool) -> Vec<Candidate> {
    smart::rank(
        items
            .iter()
            .filter(|i| !ctx.held.contains(&i.card_id))
            // A set time is its own reminder; the budget never spends on it. It still shows
            // in Next up once its time has come.
            .filter(|i| !(backoff && i.at.is_some() && !matches!(i.need, Need::Overdue(_))))
            .filter_map(|i| {
                let ignored = if backoff { ctx.ignored.get(&i.card_id).copied().unwrap_or(0) } else { 0 };
                let c = smart::assess(i, ctx.waking, ctx.profiles.get(&i.card_id), ctx.now, ignored)?;
                // In the app, Next up shows what's pressing as it is; reminders share the day out.
                Some(if backoff {
                    let about = smart::reminders_about(i, ctx.waking, ctx.profiles.get(&i.card_id), ctx.now, &ctx.sent_log);
                    smart::shared(c, about, matches!(i.need, Need::Overdue(_)))
                } else {
                    c
                })
            })
            .collect(),
    )
}

/// Loads a person's cards and today's checks, and judges them.
///
/// # Errors
/// On a database error.
pub async fn load(user: &User, clock: &Clock) -> AppResult<(Context, Vec<Card>, Vec<Item>)> {
    let ctx = context(user, clock).await?;
    let all = cards::visible_to(user.id).await?;
    let ids: Vec<i64> = all.iter().map(|c| c.id).collect();
    let task_ids: Vec<i64> = all.iter().filter(|c| c.kind() == Kind::Task).map(|c| c.id).collect();
    let mut conn = laravel::db::begin().await?;
    let on_today = cards::completions_on(&mut conn, &ids, ctx.day).await?;
    let tasks_ever = cards::completions_ever(&mut conn, &task_ids).await?;
    // Commit, not drop: Laravel discards a connection whose transaction is dropped open.
    conn.commit().await?;
    let items = items(&all, &on_today, &tasks_ever, user.id, ctx.day);
    Ok((ctx, all, items))
}
