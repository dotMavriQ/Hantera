//! Today: the cards due, done and coming, for one person, plus the card sheet's form.

use std::collections::HashMap;

use chrono::{Datelike, Duration, NaiveDate};

use super::Member;
use crate::{
    models::User,
    domain::{day, recurrence::WEEKDAY_KEYS, sort_label, Kind},
    support::AppResult,
    repo::{
        cards::{self, Card, Completion},
        users,
    },
};

#[derive(Debug, Clone, serde::Serialize)]
pub struct SubtaskView {
    pub id: i64,
    pub title: String,
    pub done: bool,
    pub by: Option<Member>,
}

/// One card on Today. `state`: `due`/`open` (tappable), `done`, `later` (not today), `capped`.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(remote = "Self")]
pub struct CardView {
    pub id: i64,
    pub kind: &'static str,
    pub title: String,
    pub emoji: String,
    pub hue: i64,
    pub difficulty: i64,
    pub shared: bool,
    pub state: &'static str,
    pub schedule: String,
    pub next: String,
    pub next_short: String,
    pub done_by: Option<Member>,
    pub done_at: String,
    pub can_undo: bool,
    pub count: i64,
    pub cap: Option<i64>,
    /// A routine's times a day (1 for most).
    pub times: i64,
    /// When it usually happens, once that's been learned: "~10:30".
    pub usual: Option<String>,
    pub due_label: Option<String>,
    pub due_tone: &'static str,
    /// Why it matters right now ("Missed the morning one"), when it does.
    pub nudge: Option<String>,
    /// When it's meant for, for cards later today ("Evening", "17:00").
    pub when: Option<String>,
    /// Can be done before it's due: "every few days, after the last time".
    pub early: bool,
    /// Set on the card that was just checked, so it can pop and show the points it earned.
    pub just: bool,
    pub gained: Option<i64>,
    pub subtasks: Vec<SubtaskView>,
    pub sub_done: usize,
    pub sub_percent: usize,
    sort: (i64, i64),
    position: i64,
    due_days: i64,
}

impl CardView {
    #[must_use]
    pub fn sub_left(&self) -> usize {
        self.subtasks.len() - self.sub_done
    }

    #[must_use]
    pub fn blocked(&self) -> bool {
        !self.subtasks.is_empty() && self.sub_done < self.subtasks.len()
    }

    #[must_use]
    pub fn muted(&self) -> bool {
        self.state == "done" || self.state == "later"
    }

    /// For a routine done several times a day: which of them are done.
    #[must_use]
    pub fn times_pips(&self) -> Vec<bool> {
        let n = if self.times > 1 { self.times } else { 0 };
        (0..n).map(|i| i < self.count).collect()
    }

    fn base(card: &Card) -> Self {
        Self {
            id: card.id,
            kind: card.kind().as_str(),
            title: card.title.clone(),
            emoji: card.emoji().to_string(),
            hue: card.hue(),
            difficulty: card.difficulty.clamp(1, 5),
            shared: card.shared,
            state: "open",
            schedule: String::new(),
            next: String::new(),
            next_short: String::new(),
            done_by: None,
            done_at: String::new(),
            can_undo: false,
            count: 0,
            cap: None,
            times: 1,
            usual: None,
            due_label: None,
            due_tone: "none",
            nudge: None,
            when: None,
            early: false,
            just: false,
            gained: None,
            subtasks: Vec::new(),
            sub_done: 0,
            sub_percent: 0,
            sort: (0, card.position),
            position: card.position,
            due_days: i64::MAX,
        }
    }

    fn mark_done(
        &mut self,
        c: &Completion,
        members: &HashMap<i64, Member>,
        me: i64,
        tz: chrono_tz::Tz,
    ) {
        self.state = "done";
        self.done_by = members.get(&c.user_id).cloned();
        self.done_at = day::clock_time(c.created_at, tz);
        // Only whoever did it can take it back, and only until the day rolls over.
        self.can_undo = c.user_id == me;
    }
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Routines {
    pub due: Vec<CardView>,
    pub done: Vec<CardView>,
    pub later: Vec<CardView>,
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Tasks {
    pub open: Vec<CardView>,
    pub done: Vec<CardView>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SortView {
    pub kind: &'static str,
    pub title: &'static str,
    pub mode: &'static str,
    pub label: &'static str,
    pub flip: Option<&'static str>,
    pub options: Vec<SortOption>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SortOption {
    pub mode: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub current: bool,
}

impl SortView {
    fn new(kind: &'static str, title: &'static str, mode: &'static str) -> Self {
        let flip = match mode {
            "done_desc" => Some("done_asc"),
            "done_asc" => Some("done_desc"),
            "alpha_asc" => Some("alpha_desc"),
            "alpha_desc" => Some("alpha_asc"),
            "due_asc" => Some("due_desc"),
            "due_desc" => Some("due_asc"),
            _ => None,
        };
        let families: &[&'static str] = if kind == "task" {
            &["due_asc", "custom", "alpha_asc"]
        } else {
            &["custom", "done_desc", "alpha_asc"]
        };
        let family = |m: &str| m.split('_').next().unwrap_or(m).to_string();
        let options = families
            .iter()
            .map(|default| {
                if family(default) == family(mode) {
                    mode
                } else {
                    *default
                }
            })
            .map(|m| SortOption {
                mode: m,
                label: sort_label(m).0,
                hint: sort_label(m).1,
                current: m == mode,
            })
            .collect();
        Self {
            kind,
            title,
            mode,
            label: sort_label(mode).0,
            flip,
            options,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Summary {
    pub done: usize,
    pub total: usize,
    pub percent: usize,
    pub points_today: i64,
    pub week_points: i64,
    pub week_rank: usize,
    pub rollover: String,
}

/// One of the few things worth doing now, and why. See [`super::smart`].
#[derive(Debug, Clone, serde::Serialize)]
pub struct NextUp {
    pub card_id: i64,
    pub title: String,
    pub emoji: String,
    pub hue: i64,
    pub reason: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Today {
    /// Today, in the order it happens: overdue, now, any time, later.
    pub lanes: Vec<Lane>,
    /// Tasks without a date.
    pub someday: Vec<CardView>,
    /// Not due today: routines on other days and tasks with a later date, soonest first.
    pub coming: Vec<CardView>,
    /// Done today, routines and tasks.
    pub done: Vec<CardView>,
    /// The most pressing essentials right now (at most three; often none).
    pub next: Vec<NextUp>,
    /// Essentials not finished yet today, for the quick check.
    pub open_ids: Vec<i64>,
    pub weekday: String,
    pub date: String,
    pub routines: Routines,
    pub habits: Vec<CardView>,
    pub tasks: Tasks,
    pub summary: Summary,
    pub sort_routine: SortView,
    pub sort_habit: SortView,
    pub sort_task: SortView,
    pub expand_later: bool,
}

impl Today {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.routines.due.is_empty()
            && self.routines.done.is_empty()
            && self.habits.is_empty()
            && self.tasks.open.is_empty()
            && self.tasks.done.is_empty()
    }

    /// The card with this id, wherever it sits.
    #[must_use]
    pub fn card(&self, id: i64) -> Option<&CardView> {
        self.routines
            .due
            .iter()
            .chain(&self.routines.done)
            .chain(&self.routines.later)
            .chain(&self.habits)
            .chain(&self.tasks.open)
            .chain(&self.tasks.done)
            .find(|c| c.id == id)
    }

    /// Open tasks that are due today or overdue.
    pub fn tasks_due(&self) -> impl Iterator<Item = &CardView> {
        self.tasks
            .open
            .iter()
            .filter(|t| matches!(t.due_tone, "overdue" | "today"))
    }
}

/// One stretch of Today.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Lane {
    pub key: &'static str,
    pub title: String,
    pub cards: Vec<CardView>,
}

/// What just happened, so the matching card can celebrate.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct Just {
    pub card_id: i64,
    pub gained: Option<i64>,
}

/// # Errors
/// On a database error.
pub async fn load(
    me: &User,
    today: NaiveDate,
    rollover: &str,
    just: Option<Just>,
) -> AppResult<Today> {
    let tz = me.tz();
    let team = users::team().await?;
    let members: HashMap<i64, Member> = team.iter().map(|u| (u.id, Member::from(u))).collect();
    let all = cards::visible_to(me.id).await?;
    let ids: Vec<i64> = all.iter().map(|c| c.id).collect();
    let task_ids: Vec<i64> = all
        .iter()
        .filter(|c| c.kind() == Kind::Task)
        .map(|c| c.id)
        .collect();
    let mut conn = laravel::db::begin().await?;
    let on_today = cards::completions_on(&mut conn, &ids, today).await?;
    let tasks_ever = cards::completions_ever(&mut conn, &task_ids).await?;
    let all_subtasks = cards::subtasks_of(&mut conn, &task_ids).await?;
    // Commit, not drop: Laravel discards a connection whose transaction is dropped open.
    conn.commit().await?;
    let state = crate::http::handlers::state().await?;
    let ctx = super::smart::context(me, &state.clock).await?;
    let items = super::smart::items(&all, &on_today, &tasks_ever, me.id, today);

    let mut routines = Routines::default();
    let mut habits = Vec::new();
    let mut tasks = Tasks::default();

    for card in &all {
        let counts = |c: &&Completion| c.card_id == Some(card.id) && card.counts(c.user_id, me.id);
        let mut view = CardView::base(card);
        view.usual = ctx.profiles.get(&card.id).and_then(crate::domain::smart::Profile::usual_label);
        if let Some(j) = just.filter(|j| j.card_id == card.id) {
            view.just = true;
            view.gained = j.gained;
        }
        match card.kind() {
            Kind::Routine => {
                view.schedule = card.schedule_label();
                view.times = card.times_a_day();
                view.count = on_today.iter().filter(counts).map(|c| c.count).sum();
                if view.count >= view.times {
                    if let Some(c) = on_today.iter().filter(counts).max_by_key(|c| c.created_at.0) {
                        view.mark_done(c, &members, me.id, tz);
                    }
                    routines.done.push(view);
                } else if card.is_due_on(today) {
                    view.state = "due";
                    view.can_undo = on_today
                        .iter()
                        .any(|c| c.card_id == Some(card.id) && c.user_id == me.id);
                    routines.due.push(view);
                } else {
                    view.state = "later";
                    view.early = card.rule().is_rolling();
                    if let Some(next) = card.next_due_after(today) {
                        view.next = day::relative_day(next, today);
                        view.next_short = next.format("%a").to_string();
                        view.sort = ((next - today).num_days(), card.position);
                    }
                    routines.later.push(view);
                }
            }
            Kind::Habit => {
                view.count = on_today.iter().filter(counts).map(|c| c.count).sum();
                view.cap = card.daily_cap;
                view.can_undo = on_today
                    .iter()
                    .any(|c| c.card_id == Some(card.id) && c.user_id == me.id);
                view.state = if card.daily_cap.is_some_and(|cap| view.count >= cap) {
                    "capped"
                } else {
                    "open"
                };
                habits.push(view);
            }
            Kind::Task => {
                view.subtasks = all_subtasks
                    .iter()
                    .filter(|s| s.card_id == card.id)
                    .map(|s| SubtaskView {
                        id: s.id,
                        title: s.title.clone(),
                        done: s.done,
                        by: s.done_by.and_then(|u| members.get(&u).cloned()),
                    })
                    .collect();
                view.sub_done = view.subtasks.iter().filter(|s| s.done).count();
                view.sub_percent = (view.sub_done * 100)
                    .checked_div(view.subtasks.len())
                    .unwrap_or(0);
                match tasks_ever.iter().find(counts) {
                    // Done on an earlier day: gone from Today (the scheduler files it away).
                    Some(c) if c.day < today => {}
                    Some(c) => {
                        view.mark_done(c, &members, me.id, tz);
                        tasks.done.push(view);
                    }
                    None => {
                        view.state = "open";
                        if let Some(due) = card.due_on {
                            let days = (due - today).num_days();
                            view.due_label = Some(match days {
                                d if d < -1 => format!("{} days overdue", -d),
                                -1 => "Yesterday".to_string(),
                                _ => day::relative_day(due, today),
                            });
                            view.due_tone = match days {
                                d if d < 0 => "overdue",
                                0 => "today",
                                1..=3 => "soon",
                                _ => "later",
                            };
                            view.due_days = days;
                        }
                        tasks.open.push(view);
                    }
                }
            }
        }
    }

    let prefs = me.prefs();
    let done = done_counts(me, &all, today).await?;
    for list in [&mut routines.due, &mut routines.done] {
        arrange(
            list,
            prefs.sort_for("routine"),
            prefs.order_for("routine"),
            &done,
        );
    }
    arrange(
        &mut habits,
        prefs.sort_for("habit"),
        prefs.order_for("habit"),
        &done,
    );
    habits.sort_by_key(|c| c.state != "open");
    for list in [&mut tasks.open, &mut tasks.done] {
        arrange(list, prefs.sort_for("task"), prefs.order_for("task"), &done);
    }
    routines.later.sort_by_key(|c| c.sort);

    // Today's essentials: every step of what's due today (a routine's times a day, a task
    // due today or late), plus tasks finished today.
    let need = |i: &crate::domain::smart::Item| match i.need {
        crate::domain::smart::Need::Times(n) => n,
        _ => 1,
    };
    let done_n = usize::try_from(
        items.iter().map(|i| i.done.min(need(i))).sum::<i64>(),
    )
    .unwrap_or(0)
        + tasks.done.len();
    let total = usize::try_from(items.iter().map(need).sum::<i64>()).unwrap_or(0) + tasks.done.len();
    let next = super::smart::candidates(&ctx, &items, false)
        .into_iter()
        .filter(|c| c.score >= crate::domain::smart::THRESHOLD)
        .take(3)
        .filter_map(|c| {
            let card = all.iter().find(|x| x.id == c.card_id)?;
            Some(NextUp {
                card_id: card.id,
                title: card.title.clone(),
                emoji: card.emoji().to_string(),
                hue: card.hue(),
                reason: c.reason,
            })
        })
        .collect();

    let week = super::week::load(me, today, 0).await?;
    let points_today = week
        .days
        .iter()
        .find(|d| d.is_today)
        .map_or(0, |d| d.points);

    let open_ids = items.iter().filter(|i| i.done < need(i)).map(|i| i.card_id).collect();

    // Today in the order it happens. Each open card goes where its next step stands now;
    // what's pressing says why, right on the card.
    let reasons: HashMap<i64, String> = super::smart::candidates(&ctx, &items, false)
        .into_iter()
        .filter(|c| c.score >= crate::domain::smart::THRESHOLD)
        .map(|c| (c.card_id, c.reason))
        .collect();
    let now_part = crate::domain::smart::Part::at(ctx.waking, ctx.now);
    let mut by_lane: [Vec<(i32, CardView)>; 4] = Default::default();
    let mut someday = Vec::new();
    let mut coming: Vec<CardView> = routines.later.clone();
    for view in routines.due.iter().chain(&tasks.open).cloned() {
        let mut view = view;
        let Some(item) = items.iter().find(|i| i.card_id == view.id) else {
            if view.kind == "task" && view.due_label.is_none() {
                someday.push(view);
            } else {
                coming.push(view);
            }
            continue;
        };
        let (lane, at) = crate::domain::smart::lane(item, ctx.waking, ctx.profiles.get(&view.id), ctx.now);
        view.nudge = reasons.get(&view.id).cloned();
        if lane == crate::domain::smart::Lane::Later {
            view.when = Some(match item.at {
                Some(m) => crate::domain::smart::clock(m),
                None => crate::domain::smart::Part::at(ctx.waking, at).label().to_string(),
            });
        } else if let Some(m) = item.at {
            view.when = Some(crate::domain::smart::clock(m));
        } else if lane == crate::domain::smart::Lane::Now && at < ctx.now {
            // Its moment has passed and it's still open: say which.
            let part = crate::domain::smart::Part::at(ctx.waking, at - 1).label().to_lowercase();
            view.when = Some(format!("Meant for the {part}"));
        }
        let i = match lane {
            crate::domain::smart::Lane::Overdue => 0,
            crate::domain::smart::Lane::Now => 1,
            crate::domain::smart::Lane::AnyTime => 2,
            crate::domain::smart::Lane::Later => 3,
        };
        // Pressing ones first, then by their moment; ties keep the person's order.
        let key = if view.nudge.is_some() && i == 2 { -1 } else { at };
        by_lane[i].push((key, view));
    }
    coming.sort_by_key(|c| if c.kind == "task" { (c.due_days, c.position) } else { c.sort });
    let titles = [
        "Overdue".to_string(),
        format!("Now · {}", now_part.label()),
        "Any time today".to_string(),
        "Later today".to_string(),
    ];
    let keys = ["overdue", "now", "anytime", "later"];
    let lanes = by_lane
        .into_iter()
        .enumerate()
        .filter(|(_, v)| !v.is_empty())
        .map(|(i, mut v)| {
            v.sort_by_key(|(k, _)| *k);
            Lane { key: keys[i], title: titles[i].clone(), cards: v.into_iter().map(|(_, c)| c).collect() }
        })
        .collect();
    let done_list: Vec<CardView> = routines.done.iter().chain(&tasks.done).cloned().collect();

    Ok(Today {
        lanes,
        someday,
        coming,
        done: done_list,
        next,
        open_ids,
        weekday: today.format("%A").to_string(),
        date: today.format("%-d %B").to_string(),
        sort_routine: SortView::new("routine", "Routines", prefs.sort_for("routine")),
        sort_habit: SortView::new("habit", "Counted", prefs.sort_for("habit")),
        sort_task: SortView::new("task", "Tasks", prefs.sort_for("task")),
        expand_later: routines.due.is_empty() && habits.is_empty() && tasks.open.is_empty(),
        routines,
        habits,
        tasks,
        summary: Summary {
            done: done_n,
            total,
            percent: (done_n * 100).checked_div(total).unwrap_or(0),
            points_today,
            week_points: week.board.iter().find(|r| r.is_me).map_or(0, |r| r.points),
            week_rank: week.board.iter().position(|r| r.is_me).map_or(1, |i| i + 1),
            rollover: rollover.to_string(),
        },
    })
}

/// How often each card was done in the last 30 days, counted the way Today counts it.
async fn done_counts(
    me: &User,
    all: &[Card],
    today: NaiveDate,
) -> AppResult<HashMap<i64, i64>> {
    let shared: HashMap<i64, bool> = all.iter().map(|c| (c.id, c.shared)).collect();
    let mut done = HashMap::new();
    for row in cards::completions_between(today - Duration::days(29), today).await? {
        let Some(card_id) = row.card_id else { continue };
        if shared
            .get(&card_id)
            .is_some_and(|s| *s || row.user_id == me.id)
        {
            *done.entry(card_id).or_insert(0) += row.count;
        }
    }
    Ok(done)
}

/// Puts one section in order. Ties (and Custom) fall back to the person's own order,
/// then to the order the cards were made in.
fn arrange(list: &mut [CardView], mode: &str, order: &[i64], done: &HashMap<i64, i64>) {
    let custom = |c: &CardView| {
        order
            .iter()
            .position(|id| *id == c.id)
            .map_or((1, c.position), |i| (0, i64::try_from(i).unwrap_or(0)))
    };
    let times = |c: &CardView| done.get(&c.id).copied().unwrap_or(0);
    let name = |c: &CardView| c.title.to_lowercase();
    list.sort_by(|a, b| {
        let by = match mode {
            "done_desc" => times(b).cmp(&times(a)),
            "done_asc" => times(a).cmp(&times(b)),
            "alpha_asc" => name(a).cmp(&name(b)),
            "alpha_desc" => name(b).cmp(&name(a)),
            "due_asc" => a.due_days.cmp(&b.due_days),
            "due_desc" => {
                (a.due_days == i64::MAX, -a.due_days).cmp(&(b.due_days == i64::MAX, -b.due_days))
            }
            _ => std::cmp::Ordering::Equal,
        };
        by.then_with(|| custom(a).cmp(&custom(b)))
    });
}

// ── The card sheet ───────────────────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize)]
pub struct StepRow {
    pub id: String,
    pub title: String,
    pub done: bool,
}

/// The card sheet's fields: blank for a new card, or filled in from one.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(remote = "Self")]
pub struct CardFormView {
    pub mode: &'static str,
    pub id: i64,
    pub kind: &'static str,
    pub title: String,
    pub emoji: String,
    pub hue: i64,
    pub difficulty: i64,
    pub notes: String,
    pub shared: bool,
    pub can_share: bool,
    pub owner: String,
    pub repeat: &'static str,
    pub interval: u32,
    pub unit: &'static str,
    pub weekdays: Vec<&'static str>,
    pub start_on: String,
    pub due_on: String,
    pub daily_cap: String,
    /// Routines: times a day.
    pub per_day: String,
    pub parts: Vec<&'static str>,
    pub steps: Vec<StepRow>,
    /// The answer to "How often?": once, daily, days, every, count.
    pub often: &'static str,
    /// "Certain days": every week ("1") or every other week ("2").
    pub days_every: &'static str,
    /// "Every so often": counted from the last time.
    pub after: bool,
    /// A set time, "17:00", or empty.
    pub at_time: String,
    /// The sentence for the card as it is.
    pub sentence: String,
}

impl CardFormView {
    #[must_use]
    pub fn blank(today: NaiveDate) -> Self {
        Self {
            mode: "new",
            id: 0,
            kind: "routine",
            title: String::new(),
            emoji: String::new(),
            hue: 0,
            difficulty: 2,
            notes: String::new(),
            shared: false,
            can_share: true,
            owner: String::new(),
            repeat: "daily",
            // "Every few days" starts at every 2 days.
            interval: 2,
            unit: "day",
            weekdays: vec![WEEKDAY_KEYS[today.weekday().num_days_from_monday() as usize]],
            start_on: today.format("%Y-%m-%d").to_string(),
            due_on: String::new(),
            daily_cap: String::new(),
            per_day: String::new(),
            parts: Vec::new(),
            steps: Vec::new(),
            often: "daily",
            days_every: "1",
            after: true,
            at_time: String::new(),
            sentence: "Every day · reminded if it's still open late in the day".into(),
        }
    }

    #[must_use]
    pub fn for_card(
        card: &Card,
        me: &User,
        owner: &str,
        today: NaiveDate,
        steps: &[cards::Subtask],
        reminders: bool,
    ) -> Self {
        let mut f = Self::blank(today);
        f.often = card.often();
        if card.kind() == Kind::Routine {
            let rule = card.rule();
            let form = rule.form(card.anchor());
            f.days_every = if rule.every == 2 && rule.unit == crate::domain::recurrence::Unit::Week { "2" } else { "1" };
            f.after = form.after;
            f.repeat = form.repeat;
            f.interval = form.interval;
            f.unit = form.unit;
            f.weekdays = form.weekdays;
            f.start_on = card.anchor().format("%Y-%m-%d").to_string();
        }
        f.at_time = card.at_time.map(|m| format!("{:02}:{:02}", m / 60, m % 60)).unwrap_or_default();
        f.sentence = card.plan(reminders).sentence(today);
        Self {
            mode: "edit",
            id: card.id,
            kind: card.kind().as_str(),
            title: card.title.clone(),
            emoji: card.emoji.clone().unwrap_or_default(),
            hue: card.hue(),
            difficulty: card.difficulty.clamp(1, 5),
            notes: card.notes.clone().unwrap_or_default(),
            shared: card.shared,
            can_share: card.user_id == me.id,
            owner: owner.to_string(),
            due_on: card
                .due_on
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_default(),
            daily_cap: card.daily_cap.map(|c| c.to_string()).unwrap_or_default(),
            per_day: card.per_day.map(|c| c.to_string()).unwrap_or_default(),
            parts: crate::domain::smart::parse_parts(card.parts.as_deref())
                .iter()
                .map(|p| p.key())
                .collect(),
            steps: steps
                .iter()
                .map(|s| StepRow {
                    id: s.id.to_string(),
                    title: s.title.clone(),
                    done: s.done,
                })
                .collect(),
            ..f
        }
    }

    #[must_use]
    pub fn share_note(&self) -> String {
        format!("Only {} can change who sees this card.", self.owner)
    }

    #[must_use]
    pub fn has_weekday(&self, key: &str) -> bool {
        self.weekdays.contains(&key)
    }

    /// The emoji slot's defaults, as JSON for the picker.
    #[must_use]
    pub fn emoji_defaults(&self) -> &'static str {
        r#"{"routine":"🔁","habit":"✨","task":"📌"}"#
    }
}

crate::computed!(CardView { sub_left, blocked, muted, times_pips });

crate::computed!(CardFormView { share_note, emoji_defaults });
