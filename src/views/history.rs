//! History: how it's going. A year at a glance, momentum, rhythms (weekday and time of day),
//! how reliably each routine gets done, what tasks take, who carries the shared load, the
//! weekly race, and shopping. Everything is computed from completions, taps and trips.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{Datelike, Duration, NaiveDate};

use super::Member;
use crate::{
    models::User,
    domain::{
        recurrence::{monday_of, WEEKDAY_NAMES},
        stats, Kind,
    },
    support::AppResult,
    repo::{
        cards::{self, Card, Completion},
        lists,
        users,
    },
};

const YEAR_WEEKS: i64 = 53;
const CARD_WEEKS: i64 = 12;
const TREND_WEEKS: i64 = 12;

#[derive(Debug, Clone, serde::Serialize)]
pub struct HeatCell {
    pub tip: String,
    pub level: u8,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct HeatColumn {
    pub month: String,
    pub days: Vec<Option<HeatCell>>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(remote = "Self")]
pub struct Headline {
    pub points: i64,
    pub done: i64,
    pub active_days: usize,
    pub streak: i64,
    pub best_streak: i64,
    pub best_week: i64,
    pub best_week_label: String,
    pub best_day: i64,
    pub best_day_label: String,
    /// Last 4 weeks against the 4 before, in percent.
    pub momentum: Option<i64>,
    pub last4: i64,
}

impl Headline {
    #[must_use]
    pub fn momentum_label(&self) -> String {
        match self.momentum {
            None => "Not enough weeks yet".into(),
            Some(0) => "Same as the 4 weeks before".into(),
            Some(m) if m > 0 => format!("Up {m}% on the 4 weeks before"),
            Some(m) => format!("Down {}% on the 4 weeks before", -m),
        }
    }

    #[must_use]
    pub fn momentum_tone(&self) -> &'static str {
        match self.momentum {
            Some(m) if m >= 5 => "up",
            Some(m) if m <= -5 => "down",
            _ => "flat",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CardDay {
    pub state: &'static str,
    pub level: u8,
    pub tip: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CardHistory {
    pub id: i64,
    pub kind: &'static str,
    pub title: String,
    pub emoji: String,
    pub hue: i64,
    pub archived: bool,
    pub columns: Vec<Vec<CardDay>>,
    pub streak: i64,
    pub best_streak: i64,
    pub summary: String,
    /// Routines: share of due days done in the last 30 days (`None` when nothing was due).
    pub rate30: Option<i64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Bar {
    pub label: String,
    pub value: String,
    pub percent: i64,
    pub tip: String,
    pub strong: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Rhythm {
    pub weekdays: Vec<Bar>,
    pub hours: Vec<Bar>,
    pub best_weekday: Option<String>,
    pub peak: Option<String>,
    pub taps: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct KindShare {
    pub kind: &'static str,
    pub label: &'static str,
    pub points: i64,
    pub percent: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TaskStats {
    pub done: i64,
    pub median_days: Option<i64>,
    pub with_due: i64,
    pub on_time: i64,
    pub on_time_percent: i64,
    pub open: i64,
    pub overdue: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ShareRow {
    pub member: Member,
    pub points: i64,
    pub percent: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ShopStats {
    pub trips: i64,
    pub got: i64,
    pub missing: i64,
    pub found_percent: i64,
    pub mine: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TrendPoint {
    pub x: f64,
    pub y: f64,
    pub tip: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TrendSeries {
    pub name: String,
    pub is_me: bool,
    pub path: String,
    pub points: Vec<TrendPoint>,
    pub label_y: f64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Tick {
    pub at: f64,
    pub label: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Trend {
    pub width: f64,
    pub height: f64,
    pub right: f64,
    pub series: Vec<TrendSeries>,
    /// My 4-week rolling average, dashed.
    pub average: String,
    pub y_ticks: Vec<Tick>,
    pub x_ticks: Vec<Tick>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct WeekRow {
    pub week: String,
    pub cells: Vec<i64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DoneStep {
    pub title: String,
    pub done: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DoneTaskView {
    pub title: String,
    pub emoji: String,
    pub hue: i64,
    pub difficulty: i64,
    pub day: String,
    pub points: i64,
    pub by: String,
    pub notes: Option<String>,
    pub due: Option<String>,
    pub shared: bool,
    pub took: Option<String>,
    pub steps: Vec<DoneStep>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(remote = "Self")]
pub struct History {
    pub headline: Headline,
    pub year: Vec<HeatColumn>,
    pub year_summary: String,
    pub rhythm: Rhythm,
    pub kinds: Vec<KindShare>,
    pub adherence: Option<i64>,
    pub slipping: Vec<CardHistory>,
    pub cards: Vec<CardHistory>,
    pub tasks: TaskStats,
    pub share: Vec<ShareRow>,
    pub shop: ShopStats,
    pub trend: Trend,
    pub table_head: Vec<String>,
    pub table: Vec<WeekRow>,
    pub done_tasks: Vec<DoneTaskView>,
}

/// # Errors
/// On a database error.
#[allow(clippy::too_many_lines)]
pub async fn load(me: &User, today: NaiveDate) -> AppResult<History> {
    let tz = me.tz();
    let team = users::team().await?;
    let all_cards = cards::history_for(me.id).await?;
    let ids: Vec<i64> = all_cards.iter().map(|c| c.id).collect();
    let finished = cards::done_tasks_seen_by(me.id).await?;
    let finished_ids: Vec<i64> = finished.iter().map(|d| d.id).collect();
    let mut conn = laravel::db::begin().await?;
    let mut rows = cards::completions_ever(&mut conn, &ids).await?;
    // Commit, not drop: Laravel discards a connection whose transaction is dropped open.
    conn.commit().await?;
    rows.extend(cards::completions_of_done_tasks(&finished_ids).await?);
    let card_of: HashMap<i64, &Card> = all_cards.iter().map(|c| (c.id, c)).collect();

    // ── My days ──────────────────────────────────────────────────────────
    let mut mine: BTreeMap<NaiveDate, (i64, i64)> = BTreeMap::new();
    for r in rows.iter().filter(|r| r.user_id == me.id) {
        let e = mine.entry(r.day.0).or_default();
        e.0 += r.points;
        e.1 += r.count;
    }
    let points: BTreeMap<NaiveDate, i64> = mine.iter().map(|(d, v)| (*d, v.0)).collect();
    let active: BTreeSet<NaiveDate> = mine
        .iter()
        .filter(|(_, v)| v.0 > 0)
        .map(|(d, _)| *d)
        .collect();

    let year_start = monday_of(today) - Duration::weeks(YEAR_WEEKS - 1);
    let in_year: Vec<i64> = points.range(year_start..=today).map(|(_, v)| *v).collect();
    let level = stats::levels(&in_year);
    let mut year = Vec::new();
    let mut last_month = 0;
    for w in 0..YEAR_WEEKS {
        let monday = year_start + Duration::weeks(w);
        let month = if monday.month() == last_month {
            String::new()
        } else {
            monday.format("%b").to_string()
        };
        last_month = monday.month();
        let days = (0..7)
            .map(|d| {
                let day = monday + Duration::days(d);
                (day <= today).then(|| {
                    let (p, n) = mine.get(&day).copied().unwrap_or_default();
                    HeatCell {
                        tip: format!(
                            "{} · {}",
                            day.format("%a %-d %b %Y"),
                            if p > 0 {
                                format!("{p} pts, {n} done")
                            } else {
                                "nothing".into()
                            }
                        ),
                        level: level(p),
                    }
                })
            })
            .collect();
        year.push(HeatColumn { month, days });
    }
    let year_points: i64 = in_year.iter().sum();
    let year_days = in_year.iter().filter(|v| **v > 0).count();

    let weekly = stats::weekly(&points);
    let (best_week_start, best_week) = weekly
        .iter()
        .max_by_key(|(_, p)| **p)
        .map_or((today, 0), |(d, p)| (*d, *p));
    let (best_day, best_day_points) = points
        .iter()
        .max_by_key(|(_, p)| **p)
        .map_or((today, 0), |(d, p)| (*d, *p));
    let last_8: Vec<i64> = (0..8)
        .rev()
        .map(|w| {
            weekly
                .get(&(monday_of(today) - Duration::weeks(w)))
                .copied()
                .unwrap_or(0)
        })
        .collect();
    // The current week isn't over: compare the 4 complete weeks before it with the 4 before those.
    let complete: Vec<i64> = (1..=8)
        .rev()
        .map(|w| {
            weekly
                .get(&(monday_of(today) - Duration::weeks(w)))
                .copied()
                .unwrap_or(0)
        })
        .collect();
    let headline = Headline {
        points: mine.values().map(|v| v.0).sum(),
        done: mine.values().map(|v| v.1).sum(),
        active_days: active.len(),
        streak: stats::current_streak(&active, today),
        best_streak: stats::best_streak(&active),
        best_week,
        best_week_label: format!("Week of {}", best_week_start.format("%-d %b %Y")),
        best_day: best_day_points,
        best_day_label: best_day.format("%a %-d %b %Y").to_string(),
        momentum: stats::momentum(&complete, 4),
        last4: last_8[4..].iter().sum(),
    };

    // ── Rhythm: weekdays and hours ───────────────────────────────────────
    let rhythm_from = monday_of(today) - Duration::weeks(TREND_WEEKS - 1);
    let profile = stats::weekday_profile(&points, rhythm_from, today);
    let top_wd = profile.iter().copied().fold(0.0_f64, f64::max).max(0.1);
    let best_wd = profile
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .filter(|(_, v)| **v > 0.0)
        .map(|(i, _)| WEEKDAY_NAMES[i].to_string());
    #[allow(clippy::cast_possible_truncation)]
    let weekdays = profile
        .iter()
        .enumerate()
        .map(|(i, v)| Bar {
            label: WEEKDAY_NAMES[i][..2].to_string(),
            value: format!("{v:.0}"),
            percent: (v / top_wd * 100.0).round() as i64,
            tip: format!("{}s · {v:.1} pts on average", WEEKDAY_NAMES[i]),
            strong: best_wd.as_deref() == Some(WEEKDAY_NAMES[i]),
        })
        .collect();
    let taps = cards::taps_of(me.id, today - Duration::days(89)).await?;
    let hours = stats::hour_profile(taps.iter().map(|t| {
        use chrono::Timelike;
        t.at.with_timezone(&tz).hour()
    }));
    let top_h = hours.iter().copied().max().unwrap_or(0).max(1);
    let peak = stats::peak_label(&hours);
    let hour_bars = hours
        .iter()
        .enumerate()
        .map(|(h, n)| Bar {
            label: if h % 6 == 0 {
                format!("{h:02}")
            } else {
                String::new()
            },
            value: n.to_string(),
            percent: n * 100 / top_h,
            tip: format!(
                "{h:02}:00–{:02}:00 · {n} {}",
                (h + 1) % 24,
                if *n == 1 { "tap" } else { "taps" }
            ),
            strong: false,
        })
        .collect();
    let rhythm = Rhythm {
        weekdays,
        hours: hour_bars,
        best_weekday: best_wd,
        peak,
        taps: i64::try_from(taps.len()).unwrap_or(0),
    };

    // ── What the points came from (last 30 days) ─────────────────────────
    let month_from = today - Duration::days(29);
    let mut by_kind: HashMap<&'static str, i64> = HashMap::new();
    for r in rows
        .iter()
        .filter(|r| r.user_id == me.id && r.day >= month_from)
    {
        let kind = match (r.card_id.and_then(|id| card_of.get(&id)), r.done_task_id) {
            (Some(c), _) => c.kind().as_str(),
            (None, Some(_)) => "task",
            _ => continue,
        };
        *by_kind.entry(kind).or_default() += r.points;
    }
    let kind_total: i64 = by_kind.values().sum();
    let kinds = [Kind::Routine, Kind::Habit, Kind::Task]
        .iter()
        .map(|k| {
            let p = by_kind.get(k.as_str()).copied().unwrap_or(0);
            KindShare {
                kind: k.as_str(),
                label: match k {
                    Kind::Routine => "Repeating",
                    Kind::Habit => "Counted",
                    Kind::Task => "One-offs",
                },
                points: p,
                percent: stats::percent(p, kind_total),
            }
        })
        .collect();

    // ── Each routine and habit ───────────────────────────────────────────
    let card_start = monday_of(today) - Duration::weeks(CARD_WEEKS - 1);
    let mut per_card: HashMap<i64, BTreeMap<NaiveDate, i64>> = HashMap::new();
    for r in &rows {
        let Some(card_id) = r.card_id else { continue };
        if card_of
            .get(&card_id)
            .is_some_and(|c| c.counts(r.user_id, me.id))
        {
            *per_card
                .entry(card_id)
                .or_default()
                .entry(r.day.0)
                .or_default() += r.count;
        }
    }
    let card_views: Vec<CardHistory> = all_cards
        .iter()
        .filter(|c| c.kind() != Kind::Task)
        .map(|c| card_history(c, per_card.get(&c.id), card_start, today))
        .collect();
    let routine_rates: Vec<(i64, i64)> = all_cards
        .iter()
        .filter(|c| c.kind() == Kind::Routine && c.archived_at.is_none())
        .map(|c| due_and_done(c, per_card.get(&c.id), today - Duration::days(29), today))
        .collect();
    let (hit, due): (i64, i64) = routine_rates
        .iter()
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let adherence = (due > 0).then(|| stats::percent(hit, due));
    let mut slipping: Vec<CardHistory> = card_views
        .iter()
        .filter(|c| c.kind == "routine" && !c.archived && c.rate30.is_some_and(|r| r < 70))
        .cloned()
        .collect();
    slipping.sort_by_key(|c| c.rate30);
    slipping.truncate(3);

    // ── Tasks ────────────────────────────────────────────────────────────
    let mut took: Vec<i64> = Vec::new();
    let (mut with_due, mut on_time) = (0, 0);
    for d in &finished {
        if let Some(created) = d.card_created_at {
            took.push(
                (d.done_on - created.with_timezone(&tz).date_naive())
                    .num_days()
                    .max(0),
            );
        }
        if let Some(due_on) = d.due_on {
            with_due += 1;
            if d.done_on <= due_on {
                on_time += 1;
            }
        }
    }
    let open_tasks: Vec<&Card> = all_cards
        .iter()
        .filter(|c| c.kind() == Kind::Task && c.archived_at.is_none())
        .collect();
    let task_stats = TaskStats {
        done: i64::try_from(finished.len()).unwrap_or(0),
        median_days: stats::median(&mut took),
        with_due,
        on_time,
        on_time_percent: stats::percent(on_time, with_due),
        open: i64::try_from(open_tasks.len()).unwrap_or(0),
        overdue: i64::try_from(
            open_tasks
                .iter()
                .filter(|c| c.due_on.is_some_and(|d| d < today))
                .count(),
        )
        .unwrap_or(0),
    };

    // ── Who carries the shared load (last 30 days) ───────────────────────
    let mut shared_points: HashMap<i64, i64> = HashMap::new();
    for r in rows.iter().filter(|r| r.day >= month_from) {
        let shared = match (r.card_id.and_then(|id| card_of.get(&id)), r.done_task_id) {
            (Some(c), _) => c.shared,
            (None, Some(id)) => finished.iter().any(|d| d.id == id && d.shared),
            _ => false,
        };
        if shared {
            *shared_points.entry(r.user_id).or_default() += r.points;
        }
    }
    let shared_total: i64 = shared_points.values().sum();
    let share = team
        .iter()
        .filter(|u| !u.is_pending())
        .map(|u| {
            let p = shared_points.get(&u.id).copied().unwrap_or(0);
            ShareRow {
                member: Member::from(u),
                points: p,
                percent: stats::percent(p, shared_total),
            }
        })
        .collect();

    // ── Shopping ─────────────────────────────────────────────────────────
    let trips = lists::trips(me.id).await?;
    let (got, missing): (i64, i64) = trips
        .iter()
        .fold((0, 0), |a, t| (a.0 + t.got, a.1 + t.missing));
    let shop = ShopStats {
        trips: i64::try_from(trips.len()).unwrap_or(0),
        got,
        missing,
        found_percent: stats::percent(got, got + missing),
        mine: i64::try_from(trips.iter().filter(|t| t.user_id == me.id).count()).unwrap_or(0),
    };

    // ── The weekly race ──────────────────────────────────────────────────
    let trend_start = monday_of(today) - Duration::weeks(TREND_WEEKS - 1);
    let week_of = |w: i64| trend_start + Duration::weeks(w);
    let totals: Vec<(Member, bool, Vec<i64>)> = team
        .iter()
        .filter(|u| !u.is_pending())
        .map(|u| {
            let per_week = (0..TREND_WEEKS)
                .map(|w| {
                    let (from, to) = (week_of(w), week_of(w) + Duration::days(6));
                    rows.iter()
                        .filter(|r| r.user_id == u.id && r.day >= from && r.day <= to)
                        .map(|r| r.points)
                        .sum()
                })
                .collect();
            (Member::from(u), u.id == me.id, per_week)
        })
        .collect();
    let trend = trend_chart(&totals, &week_of);
    let table_head = totals.iter().map(|(m, _, _)| m.name.clone()).collect();
    let table = (0..TREND_WEEKS)
        .rev()
        .map(|w| WeekRow {
            week: week_of(w).format("%-d %b").to_string(),
            cells: totals
                .iter()
                .map(|(_, _, v)| v[usize::try_from(w).unwrap_or(0)])
                .collect(),
        })
        .collect();

    // ── Finished tasks ───────────────────────────────────────────────────
    let done_tasks = finished
        .iter()
        .map(|d| {
            let theirs: Vec<&Completion> = rows
                .iter()
                .filter(|r| r.done_task_id == Some(d.id))
                .collect();
            let by: Vec<String> = theirs
                .iter()
                .filter_map(|r| team.iter().find(|u| u.id == r.user_id))
                .map(|u| u.name.clone())
                .collect();
            let took = d.card_created_at.map(|c| {
                let n = (d.done_on - c.with_timezone(&tz).date_naive())
                    .num_days()
                    .max(0);
                match n {
                    0 => "Same day".to_string(),
                    1 => "Took a day".to_string(),
                    n => format!("Took {n} days"),
                }
            });
            DoneTaskView {
                title: d.title.clone(),
                emoji: d.emoji.clone().unwrap_or_else(|| "📌".into()),
                hue: d.emoji_hue.unwrap_or(0).rem_euclid(360),
                difficulty: d.difficulty.clamp(1, 5),
                day: d.done_on.format("%a %-d %b %Y").to_string(),
                points: theirs.iter().map(|r| r.points).sum(),
                by: if by.is_empty() {
                    "someone".into()
                } else {
                    by.join(" & ")
                },
                notes: d.notes.clone(),
                due: d.due_on.map(|t| t.format("%-d %b %Y").to_string()),
                shared: d.shared,
                took,
                steps: d
                    .steps()
                    .into_iter()
                    .map(|s| DoneStep {
                        title: s.title,
                        done: s.done,
                    })
                    .collect(),
            }
        })
        .collect();

    Ok(History {
        headline,
        year,
        year_summary: format!(
            "{year_points} points over {year_days} active days in the last 12 months"
        ),
        rhythm,
        kinds,
        adherence,
        slipping,
        cards: card_views,
        tasks: task_stats,
        share,
        shop,
        trend,
        table_head,
        table,
        done_tasks,
    })
}

/// (done, due) for a routine between `from` and `to`. Today counts only once it's done.
fn due_and_done(
    card: &Card,
    done: Option<&BTreeMap<NaiveDate, i64>>,
    from: NaiveDate,
    to: NaiveDate,
) -> (i64, i64) {
    let from = from.max(card.created_at.date_naive()).max(card.anchor());
    let mut due = 0;
    let mut hit = 0;
    let done_days: Vec<NaiveDate> = done.map(|m| m.keys().copied().collect()).unwrap_or_default();
    for d in card.due_days_given(&done_days, from, to) {
        let is_done = done.is_some_and(|m| m.contains_key(&d));
        if d < to || is_done {
            due += 1;
            if is_done {
                hit += 1;
            }
        }
    }
    (hit, due)
}

fn card_history(
    card: &Card,
    done: Option<&BTreeMap<NaiveDate, i64>>,
    start: NaiveDate,
    today: NaiveDate,
) -> CardHistory {
    let empty = BTreeMap::new();
    let done = done.unwrap_or(&empty);
    let counts: Vec<i64> = done.range(start..=today).map(|(_, v)| *v).collect();
    let level = stats::levels(&counts);
    let routine = card.kind() == Kind::Routine;
    let created = card.created_at.date_naive().min(card.anchor());
    // Due days up to today, from the history itself (a rolling routine depends on it).
    let done_days: Vec<NaiveDate> = done.keys().copied().collect();
    let due_set: std::collections::HashSet<NaiveDate> = if routine {
        card.due_days_given(&done_days, created.min(start), today).into_iter().collect()
    } else {
        std::collections::HashSet::new()
    };
    let is_due = |day: NaiveDate| if day > today { card.is_due_on(day) } else { due_set.contains(&day) };
    let columns = (0..CARD_WEEKS)
        .map(|w| {
            (0..7)
                .map(|d| {
                    let day = start + Duration::weeks(w) + Duration::days(d);
                    let n = done.get(&day).copied().unwrap_or(0);
                    let label = day.format("%a %-d %b").to_string();
                    let state = if day > today || day < created {
                        "none"
                    } else if n > 0 {
                        "done"
                    } else if routine && is_due(day) && day < today {
                        "missed"
                    } else if routine && !is_due(day) {
                        "off"
                    } else if !routine && day < today {
                        "zero"
                    } else {
                        "none"
                    };
                    let level = if state == "done" {
                        if routine {
                            4
                        } else {
                            level(n)
                        }
                    } else {
                        0
                    };
                    let tip = match state {
                        "done" if routine => format!("{label} · done"),
                        "done" => format!("{label} · {n}×"),
                        "missed" => format!("{label} · missed"),
                        "off" => format!("{label} · not due"),
                        "zero" => format!("{label} · none"),
                        _ => label,
                    };
                    CardDay { state, level, tip }
                })
                .collect()
        })
        .collect();

    // Streaks: due days done in a row for routines (today doesn't break it yet), days with a tap for habits.
    let streak_at = |from: NaiveDate| {
        let mut streak = 0;
        let mut day = from;
        while day >= created {
            if routine && !is_due(day) {
                day -= Duration::days(1);
                continue;
            }
            if done.get(&day).copied().unwrap_or(0) == 0 {
                break;
            }
            streak += 1;
            day -= Duration::days(1);
        }
        streak
    };
    let streak = streak_at(if done.contains_key(&today) {
        today
    } else {
        today - Duration::days(1)
    });
    let best_streak = if routine {
        let mut best = 0;
        let mut run = 0;
        for d in card.due_days_given(&done_days, created, today) {
            if done.contains_key(&d) {
                run += 1;
                best = best.max(run);
            } else if d < today {
                run = 0;
            }
        }
        best
    } else {
        stats::best_streak(&done.keys().copied().collect())
    };

    let (rate30, summary) = if routine {
        let (hit, due) = due_and_done(card, Some(done), start.max(created), today);
        let (h30, d30) = due_and_done(card, Some(done), today - Duration::days(29), today);
        (
            (d30 > 0).then(|| stats::percent(h30, d30)),
            if due == 0 {
                "Just started".to_string()
            } else {
                format!("{hit} of {due} due days · {}%", stats::percent(hit, due))
            },
        )
    } else {
        let taps: i64 = counts.iter().sum();
        let days = (today - start.max(created)).num_days().max(0) + 1;
        #[allow(clippy::cast_precision_loss)]
        let per_day = taps as f64 / days as f64;
        (None, format!("{taps} taps · {per_day:.1} a day"))
    };

    CardHistory {
        id: card.id,
        kind: card.kind().as_str(),
        title: card.title.clone(),
        emoji: card.emoji().to_string(),
        hue: card.hue(),
        archived: card.archived_at.is_some(),
        columns,
        streak,
        best_streak,
        summary,
        rate30,
    }
}

/// Weekly points per person as SVG lines in a fixed viewBox, plus my rolling average.
fn trend_chart(totals: &[(Member, bool, Vec<i64>)], week_of: &dyn Fn(i64) -> NaiveDate) -> Trend {
    let (width, height) = (320.0, 150.0);
    let (left, right, top, bottom) = (30.0, 74.0, 10.0, 22.0);
    let max = totals
        .iter()
        .flat_map(|(_, _, v)| v.iter().copied())
        .max()
        .unwrap_or(0)
        .max(1);
    let step = [1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000]
        .into_iter()
        .find(|s| max / s <= 4)
        .unwrap_or(1000);
    let top_value = ((max + step - 1) / step) * step;
    #[allow(clippy::cast_precision_loss)]
    let y = |v: f64| top + (height - top - bottom) * (1.0 - v / top_value as f64);
    #[allow(clippy::cast_precision_loss)]
    let x = |w: i64| left + (width - left - right) * w as f64 / (TREND_WEEKS - 1) as f64;
    let path = |pts: &[(f64, f64)]| {
        pts.iter()
            .enumerate()
            .map(|(i, (px, py))| format!("{}{px:.1},{py:.1}", if i == 0 { "M" } else { "L" }))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut average = String::new();
    let mut series: Vec<TrendSeries> = totals
        .iter()
        .map(|(m, is_me, values)| {
            #[allow(clippy::cast_precision_loss)]
            let points: Vec<TrendPoint> = values
                .iter()
                .enumerate()
                .map(|(w, v)| {
                    let w = i64::try_from(w).unwrap_or(0);
                    TrendPoint {
                        x: x(w),
                        y: y(*v as f64),
                        tip: format!(
                            "{} · Week of {} · {v} pts",
                            m.name,
                            week_of(w).format("%-d %b")
                        ),
                    }
                })
                .collect();
            if *is_me {
                let avg = stats::rolling(values, 4);
                let pts: Vec<(f64, f64)> = avg
                    .iter()
                    .enumerate()
                    .map(|(w, v)| (x(i64::try_from(w).unwrap_or(0)), y(*v)))
                    .collect();
                average = path(&pts);
            }
            let xy: Vec<(f64, f64)> = points.iter().map(|p| (p.x, p.y)).collect();
            TrendSeries {
                name: m.name.clone(),
                is_me: *is_me,
                path: path(&xy),
                label_y: points.last().map_or(0.0, |p| p.y),
                points,
            }
        })
        .collect();
    let mut order: Vec<usize> = (0..series.len()).collect();
    order.sort_by(|a, b| series[*a].label_y.total_cmp(&series[*b].label_y));
    for pair in order.windows(2) {
        let (above, below) = (pair[0], pair[1]);
        if series[below].label_y - series[above].label_y < 12.0 {
            series[below].label_y = series[above].label_y + 12.0;
        }
    }
    #[allow(clippy::cast_precision_loss)]
    let y_ticks = (0..=top_value / step)
        .map(|i| Tick {
            at: y((i * step) as f64),
            label: (i * step).to_string(),
        })
        .collect();
    let x_ticks = [0, (TREND_WEEKS - 1) / 2, TREND_WEEKS - 1]
        .into_iter()
        .map(|w| Tick {
            at: x(w),
            label: week_of(w).format("%-d %b").to_string(),
        })
        .collect();
    Trend {
        width,
        height,
        right: width - right,
        series,
        average,
        y_ticks,
        x_ticks,
    }
}

impl History {
    /// The year grid by weekday row, for the template (a row per weekday, a cell per week).
    #[must_use]
    pub fn year_rows(&self) -> Vec<(&'static str, Vec<Option<HeatCell>>)> {
        ["M", "", "W", "", "F", "", ""]
            .iter()
            .enumerate()
            .map(|(r, label)| {
                (
                    *label,
                    self.year
                        .iter()
                        .map(|c| c.days.get(r).cloned().flatten())
                        .collect(),
                )
            })
            .collect()
    }
}

crate::computed!(Headline { momentum_label, momentum_tone });

crate::computed!(History { year_rows });
