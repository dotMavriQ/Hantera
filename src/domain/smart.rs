//! Smart days: what has to happen today, when each part of it is expected, and how pressing
//! each one is right now.
//!
//! Pure: no database, no clock. The scheduler and the pages hand it cards, taps and the time.
//! It never reads a card's title. Everything comes from a few generic facts:
//!
//! - **how many a day**: a routine's times a day, a habit's daily goal; a task counts once;
//! - **roughly when**: morning, day, evening, or any time (spread over the waking day);
//! - **deadlines**: a task due today or overdue;
//! - **the person's own taps**, but only the ones made in the moment (see [`learn`]).
//!
//! Times are minutes since local midnight of the household day. After midnight and before
//! the rollover hour it is still the same day, so those minutes go past 1440.

use std::collections::HashMap;

/// A part of the day a card can be tied to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Morning,
    Day,
    Evening,
}

impl Part {
    pub const ALL: [Self; 3] = [Self::Morning, Self::Day, Self::Evening];

    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Morning => "morning",
            Self::Day => "day",
            Self::Evening => "evening",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Morning => "Morning",
            Self::Day => "Afternoon",
            Self::Evening => "Evening",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == s.trim())
    }

    /// Where this part sits in a waking day.
    /// The part of the day `now` falls in (before the day: morning; after: evening).
    #[must_use]
    pub fn at(day: Waking, now: i32) -> Self {
        Self::ALL.into_iter().find(|p| now < p.window(day).1).unwrap_or(Self::Evening)
    }

    #[must_use]
    pub fn window(self, day: Waking) -> (i32, i32) {
        let noon = 12 * 60;
        let six = 18 * 60;
        let (a, b) = match self {
            Self::Morning => (day.start, noon.max(day.start + 60)),
            Self::Day => (noon, six),
            Self::Evening => (six, day.end.max(six + 60)),
        };
        (a.clamp(day.start, day.end), b.clamp(day.start, day.end))
    }
}

/// The stored form of a card's parts: `"morning,evening"`, or `None` for any time.
#[must_use]
pub fn parse_parts(s: Option<&str>) -> Vec<Part> {
    let mut parts: Vec<Part> = s
        .unwrap_or("")
        .split(',')
        .filter_map(Part::parse)
        .collect();
    parts.sort_by_key(|p| Part::ALL.iter().position(|q| q == p));
    parts.dedup();
    parts
}

/// The other way round. All three parts is the same as any time.
#[must_use]
pub fn store_parts(keys: &[String]) -> Option<String> {
    let parts = parse_parts(Some(&keys.join(",")));
    (!parts.is_empty() && parts.len() < Part::ALL.len())
        .then(|| parts.iter().map(|p| p.key()).collect::<Vec<_>>().join(","))
}

/// The hours someone is awake, taken from their quiet hours (no reminders outside them).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waking {
    pub start: i32,
    pub end: i32,
}

impl Waking {
    /// From quiet hours (`quiet_start` is when the night begins, `quiet_end` when it ends).
    #[must_use]
    pub fn from_quiet(quiet_start: i64, quiet_end: i64) -> Self {
        let start = i32::try_from(quiet_end.clamp(0, 23)).unwrap_or(7) * 60;
        let mut end = i32::try_from(quiet_start.clamp(0, 23)).unwrap_or(22) * 60;
        if end <= start {
            end += 24 * 60;
        }
        if end - start < 6 * 60 {
            // Quiet most of the day makes no sense as a waking day: use a sensible one.
            return Self { start: 7 * 60, end: 23 * 60 };
        }
        Self { start, end }
    }
}

/// What a card asks of today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// Done `n` times, spread over the card's parts of the day.
    Times(i64),
    /// A task due today.
    DueToday,
    /// A task that is late by this many days.
    Overdue(i64),
}

/// One card as far as smart days are concerned. The pages and the scheduler fill this in.
#[derive(Debug, Clone)]
pub struct Item {
    pub card_id: i64,
    pub need: Need,
    pub done: i64,
    pub parts: Vec<Part>,
    /// A set time (minutes after midnight): its one step opens then. The scheduler sends a
    /// reminder at that time itself, outside the budget; see [`at_time_due`].
    pub at: Option<i32>,
}

/// When one step (one of a card's times a day) is expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub open: i32,
    pub due: i32,
    /// From here on, a missing step is worth a reminder.
    pub nudge_at: i32,
    /// `nudge_at` came from the person's own habits, not from the clock.
    pub learned: bool,
}

/// A card's steps for today: by its parts when there's one part per step, otherwise spread
/// evenly over its parts (or the waking day). Learned times replace the clock where they exist.
#[must_use]
pub fn steps(item: &Item, day: Waking, profile: Option<&Profile>) -> Vec<Step> {
    let n = match item.need {
        Need::Times(n) => usize::try_from(n.clamp(1, 50)).unwrap_or(1),
        Need::DueToday => {
            let at = day.start + (day.end - day.start) * 2 / 5;
            return vec![Step { open: day.start, due: day.end, nudge_at: at, learned: false }];
        }
        Need::Overdue(_) => {
            let at = (day.start + 120).min(day.end);
            return vec![Step { open: day.start, due: day.end, nudge_at: at, learned: false }];
        }
    };
    if let Some(at) = item.at {
        return vec![Step { open: at, due: at + 180, nudge_at: at, learned: false }];
    }
    let windows: Vec<(i32, i32)> = if item.parts.len() == n {
        item.parts.iter().map(|p| p.window(day)).collect()
    } else {
        let (a, b) = if item.parts.is_empty() {
            (day.start, day.end)
        } else {
            let ws: Vec<(i32, i32)> = item.parts.iter().map(|p| p.window(day)).collect();
            (ws.iter().map(|w| w.0).min().unwrap_or(day.start), ws.iter().map(|w| w.1).max().unwrap_or(day.end))
        };
        let len = (b - a).max(1);
        let n32 = i32::try_from(n).unwrap_or(1);
        (0..n32).map(|i| (a + len * i / n32, a + len * (i + 1) / n32)).collect()
    };
    windows
        .into_iter()
        .enumerate()
        .map(|(i, (open, due))| {
            let clock = open + (due - open) * 3 / 4;
            match profile.and_then(|p| p.slot(i)) {
                // A learned time wins, but never pushes a reminder out of the waking day.
                Some(s) => Step { open, due, nudge_at: (s.late + 30).clamp(day.start, day.end), learned: true },
                None => Step { open, due, nudge_at: clock, learned: false },
            }
        })
        .collect()
}

/// Where an open item stands right now, for laying out Today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    /// A task past its date.
    Overdue,
    /// Its moment is now, or has passed and it's still open.
    Now,
    /// No particular moment today.
    AnyTime,
    /// Its moment comes later today.
    Later,
}

/// The lane an item belongs in, and the minute that orders it within (its next step's end,
/// or for later ones, its start).
#[must_use]
pub fn lane(item: &Item, day: Waking, profile: Option<&Profile>, now: i32) -> (Lane, i32) {
    if matches!(item.need, Need::Overdue(_)) {
        return (Lane::Overdue, 0);
    }
    if item.at.is_none() && item.parts.is_empty() {
        return (Lane::AnyTime, day.end);
    }
    let steps = steps(item, day, profile);
    let idx = usize::try_from(item.done.max(0)).unwrap_or(0).min(steps.len().saturating_sub(1));
    match steps.get(idx) {
        Some(s) if s.open > now => (Lane::Later, s.open),
        Some(s) => (Lane::Now, s.due),
        None => (Lane::AnyTime, day.end),
    }
}

/// A set-time reminder is a promise: sent at that time whatever the budget, and only once.
/// True from the set time for three hours (the scheduler may have been down at the minute),
/// while it's still open.
#[must_use]
pub fn at_time_due(item: &Item, now: i32) -> bool {
    let Some(at) = item.at else { return false };
    let open = match item.need {
        Need::Times(n) => item.done < n,
        Need::DueToday => item.done == 0,
        Need::Overdue(_) => false,
    };
    open && (at..at + 180).contains(&now)
}

// ── Learning from taps ───────────────────────────────────────────────────

/// One tap, as the learner needs it.
#[derive(Debug, Clone, Copy)]
pub struct TapAt {
    pub card_id: i64,
    /// The household day it counted for, as a number (any monotonic day number works).
    pub day: i64,
    /// Minutes since local midnight of that day (past 1440 after midnight).
    pub minute: i32,
    /// Seconds since the epoch, to find taps made together.
    pub at: i64,
}

/// What was learned for one step of a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    /// The median time.
    pub usual: i32,
    /// Three times out of four it's done by here.
    pub late: i32,
    pub samples: usize,
}

/// What was learned for one card: a slot per step that has enough clean data.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    pub slots: Vec<Option<Slot>>,
}

impl Profile {
    #[must_use]
    pub fn slot(&self, i: usize) -> Option<Slot> {
        self.slots.get(i).copied().flatten()
    }

    /// "~10:30" or "~08:10 · ~22:40", for showing what was learned. `None` if nothing was.
    #[must_use]
    pub fn usual_label(&self) -> Option<String> {
        let known: Vec<String> = self.slots.iter().flatten().map(|s| format!("~{}", clock(s.usual))).collect();
        (!known.is_empty()).then(|| known.join(" · "))
    }
}

/// How many clean taps a slot needs before it's trusted.
pub const MIN_SAMPLES: usize = 8;
/// How spread out a slot may be (middle half, in minutes) and still count as a habit.
pub const MAX_SPREAD: i32 = 150;
/// Taps on this many *other* cards within [`BURST_SECONDS`] mean catching up, not doing.
pub const BURST_CARDS: usize = 2;
pub const BURST_SECONDS: i64 = 240;

/// Learns when each card's steps usually happen.
///
/// Only taps made in the moment count. Catching up afterwards (several cards ticked within
/// a few minutes) says when someone logged, not when they did it, so those taps are left out,
/// as are quick repeat taps on the same card. A tap's step is its place among that card's taps
/// that day, counted over *all* taps, so a skipped one doesn't shift the others.
#[must_use]
pub fn learn(taps: &[TapAt]) -> HashMap<i64, Profile> {
    let mut sorted: Vec<TapAt> = taps.to_vec();
    sorted.sort_by_key(|t| t.at);
    let burst = |i: usize| {
        let t = sorted[i];
        let mut others: Vec<i64> = sorted
            .iter()
            .filter(|o| o.card_id != t.card_id && (o.at - t.at).abs() <= BURST_SECONDS)
            .map(|o| o.card_id)
            .collect();
        others.sort_unstable();
        others.dedup();
        others.len() >= BURST_CARDS
    };
    // card → step → minutes
    let mut samples: HashMap<i64, Vec<Vec<i32>>> = HashMap::new();
    let mut seen: HashMap<(i64, i64), (usize, Option<i64>)> = HashMap::new();
    for i in 0..sorted.len() {
        let t = sorted[i];
        let entry = seen.entry((t.card_id, t.day)).or_insert((0, None));
        let step = entry.0;
        let repeat = entry.1.is_some_and(|last| t.at - last < 120);
        *entry = (step + 1, Some(t.at));
        if repeat || burst(i) {
            continue;
        }
        let card = samples.entry(t.card_id).or_default();
        if card.len() <= step {
            card.resize(step + 1, Vec::new());
        }
        card[step].push(t.minute);
    }
    samples
        .into_iter()
        .map(|(card, steps)| {
            let slots = steps
                .into_iter()
                .map(|mut m| {
                    if m.len() < MIN_SAMPLES {
                        return None;
                    }
                    m.sort_unstable();
                    let q = |f: usize| m[(m.len() - 1) * f / 4];
                    (q(3) - q(1) <= MAX_SPREAD).then(|| Slot { usual: q(2), late: q(3), samples: m.len() })
                })
                .collect();
            (card, Profile { slots })
        })
        .collect()
}

// ── How pressing is each card right now ─────────────────────────────────

/// A card that could be worth a reminder, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub card_id: i64,
    /// 0 to 1. Only candidates at or above [`THRESHOLD`] are ever sent.
    pub score: f64,
    pub reason: String,
    /// How many steps are expected by now and not done.
    pub owed: i64,
}

/// The least score worth interrupting someone for.
pub const THRESHOLD: f64 = 0.5;

/// How pressing `item` is at `now`. `ignored`: reminders about this card in the last week
/// that weren't followed by a tap; each one halves its weight, so the app stops nagging about
/// things someone has decided to let go.
#[must_use]
pub fn assess(item: &Item, day: Waking, profile: Option<&Profile>, now: i32, ignored: usize) -> Option<Candidate> {
    let steps = steps(item, day, profile);
    let n = i64::try_from(steps.len()).unwrap_or(1);
    let expected = i64::try_from(steps.iter().filter(|s| s.nudge_at <= now).count()).unwrap_or(0);
    let owed = expected - item.done.min(n);
    if owed <= 0 {
        return None;
    }
    let paced = matches!(item.need, Need::Times(k) if k >= 3) && item.parts.len() != steps.len();
    // One behind on something done many times a day is normal; two is falling behind.
    if paced && owed < 2 {
        return None;
    }
    let latest = steps[usize::try_from(expected - 1).unwrap_or(0)];
    // Within its window, urgency grows as the window closes. Once a window has closed it
    // fades over the next hours: "morning" means morning, and a step missed long ago
    // shouldn't crowd out what's due now.
    let span = f64::from((latest.due - latest.nudge_at).max(30));
    let into = f64::from((now - latest.nudge_at).max(0));
    let missed = now > latest.due;
    let mut score = 0.55 + 0.35 * (into / span).min(1.0) + 0.05 * (owed - 1).min(2) as f64;
    if missed {
        score *= (1.0 - f64::from(now - latest.due) / 480.0).max(0.55);
    }
    let reason = match item.need {
        Need::DueToday => "Due today".to_string(),
        // Late tasks don't fade and don't back off: they stay worth a reminder until done.
        Need::Overdue(d) => {
            score = score.max(THRESHOLD + 0.05 * (d.min(14) as f64 / 14.0));
            if d == 1 { "Was due yesterday".to_string() } else { format!("{d} days overdue") }
        }
        Need::Times(_) if paced => format!("Behind: {} of {n}, about {expected} by now", item.done),
        Need::Times(_) => {
            let which = if n > 1 {
                item.parts
                    .get(usize::try_from(expected - 1).unwrap_or(0))
                    .filter(|_| item.parts.len() == steps.len())
                    .map(|p| format!("{} one", p.label()))
            } else {
                None
            };
            match (latest.learned, which) {
                (true, Some(w)) => format!("{w} still open · usually done by {}", clock(latest.nudge_at - 30)),
                (true, None) => format!("Usually done by {}", clock(latest.nudge_at - 30)),
                (false, Some(w)) if missed => format!("Missed the {}", w.to_lowercase()),
                (false, Some(w)) => format!("{w} still open"),
                (false, None) if n > 1 => format!("{} of {n} so far today", item.done),
                (false, None) => match item.parts.first() {
                    Some(p) if item.parts.len() == 1 && missed => format!("Missed: meant for the {}", p.label().to_lowercase()),
                    Some(p) if item.parts.len() == 1 => format!("{} is nearly over", p.label()),
                    _ => "Still open today".to_string(),
                },
            }
        }
    };
    if !matches!(item.need, Need::Overdue(_)) {
        score *= 0.5f64.powi(i32::try_from(ignored.min(3)).unwrap_or(3));
    }
    Some(Candidate { card_id: item.card_id, score: score.min(1.0), reason, owed })
}

/// Reminders a day for each setting.
#[must_use]
pub fn budget(level: &str) -> usize {
    match level {
        "off" => 0,
        "normal" => 4,
        "firm" => 6,
        _ => 2,
    }
}

/// The least time between two reminders, in minutes (Firm: [`FIRM_GAP`]).
pub const MIN_GAP: i64 = 90;
pub const FIRM_GAP: i64 = 60;

/// The least time between two reminders at this setting.
#[must_use]
pub fn min_gap(level: &str) -> i64 {
    if level == "firm" { FIRM_GAP } else { MIN_GAP }
}

/// How much each reminder a card already got today lowers its rank, so one card can't use
/// up the day: teeth at nine in the evening beats a third nudge about water.
pub const SHARE: f64 = 0.6;

/// A candidate's score after the reminders this card already got today. Late tasks keep
/// their place above the threshold: they nag until done.
#[must_use]
pub fn shared(mut c: Candidate, sent_about_it: usize, overdue: bool) -> Candidate {
    let n = i32::try_from(sent_about_it.min(4)).unwrap_or(4);
    c.score *= SHARE.powi(n);
    if overdue {
        c.score = c.score.max(THRESHOLD);
    }
    c
}

/// How many of today's reminders (card, minute sent) count against `item` now. For a card
/// tied to parts of the day, only those about its current step: teeth's morning reminder
/// doesn't count against the evening one. For everything else, all of today's.
#[must_use]
pub fn reminders_about(item: &Item, day: Waking, profile: Option<&Profile>, now: i32, sent: &[(i64, i32)]) -> usize {
    let steps = steps(item, day, profile);
    let since = if item.parts.len() == steps.len() && steps.len() > 1 {
        steps.iter().filter(|s| s.nudge_at <= now).map(|s| s.open).max().unwrap_or(i32::MIN)
    } else {
        i32::MIN
    };
    sent.iter().filter(|(card, at)| *card == item.card_id && *at >= since).count()
}

/// The day's budget is spread over the waking day: it's cut into as many equal parts as
/// there are reminders, and each part allows one more. The part we're in, and how far
/// through it we are (0 to 1).
fn part_of_budget(level: &str, day: Waking, now: i32) -> Option<(usize, f64)> {
    let n = budget(level);
    if n == 0 {
        return None;
    }
    let len = f64::from((day.end - day.start).max(60)) / n as f64;
    let into = f64::from((now - day.start).max(0)) / len;
    let part = (into.floor() as usize).min(n - 1);
    Some((part, (into - part as f64).clamp(0.0, 1.0)))
}

/// What to send now, if anything: the most pressing candidate, plus how many others are
/// waiting.
///
/// Nothing when this part of the day's budget is used, the last reminder was too recent,
/// or nothing is pressing enough *yet*: early in a part only something urgent gets
/// through, and the bar lowers as the part runs out. So each reminder goes to the moment
/// that matters most in its part of the day, not to the first thing that qualifies.
#[must_use]
pub fn pick(mut candidates: Vec<Candidate>, sent_today: usize, level: &str, minutes_since_last: Option<i64>, now: i32, day: Waking) -> Option<(Candidate, usize)> {
    let (part, through) = part_of_budget(level, day, now)?;
    if sent_today > part || minutes_since_last.is_some_and(|m| m < min_gap(level)) {
        return None;
    }
    // Something really pressing never waits for the end of a part.
    let bar = (THRESHOLD + 0.5 * (1.0 - through)).min(0.85);
    candidates.retain(|c| c.score >= bar);
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.card_id.cmp(&b.card_id)));
    let mut it = candidates.into_iter();
    let top = it.next()?;
    Some((top, it.count()))
}

/// Ranks every candidate for showing in the app ("Next up"), most pressing first, without
/// the budget or the threshold: the page can always show what's next.
#[must_use]
pub fn rank(mut candidates: Vec<Candidate>) -> Vec<Candidate> {
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.card_id.cmp(&b.card_id)));
    candidates
}

/// `630` → `"10:30"`; past midnight wraps (`1470` → `"00:30"`).
#[must_use]
pub fn clock(minute: i32) -> String {
    let m = minute.rem_euclid(24 * 60);
    format!("{:02}:{:02}", m / 60, m % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Waking = Waking { start: 7 * 60, end: 22 * 60 };

    fn item(need: Need, done: i64, parts: &str) -> Item {
        Item { card_id: 1, need, done, parts: parse_parts(Some(parts)), at: None }
    }

    fn at(h: i32, m: i32) -> i32 {
        h * 60 + m
    }

    #[test]
    fn parts_round_trip_and_all_three_means_any_time() {
        assert_eq!(store_parts(&["evening".into(), "morning".into()]).as_deref(), Some("morning,evening"));
        assert_eq!(store_parts(&["morning".into(), "day".into(), "evening".into()]), None);
        assert_eq!(store_parts(&["nonsense".into()]), None);
        assert_eq!(parse_parts(Some("evening,morning,evening")), vec![Part::Morning, Part::Evening]);
    }

    #[test]
    fn waking_day_comes_from_quiet_hours() {
        assert_eq!(Waking::from_quiet(22, 7), Waking { start: 420, end: 1320 });
        assert_eq!(Waking::from_quiet(1, 9), Waking { start: 540, end: 1500 });
        assert_eq!(Waking::from_quiet(8, 7), Waking { start: 420, end: 1380 });
    }

    #[test]
    fn two_a_day_in_the_morning_and_evening() {
        let teeth = item(Need::Times(2), 0, "morning,evening");
        let s = steps(&teeth, DAY, None);
        assert_eq!((s[0].open, s[0].due), (at(7, 0), at(12, 0)));
        assert_eq!((s[1].open, s[1].due), (at(18, 0), at(22, 0)));
        assert!(assess(&teeth, DAY, None, at(9, 0), 0).is_none(), "too early to nag");
        let c = assess(&teeth, DAY, None, at(11, 30), 0).unwrap();
        assert_eq!(c.reason, "Morning one still open");
        assert!(c.score >= THRESHOLD);
        let after = item(Need::Times(2), 1, "morning,evening");
        assert!(assess(&after, DAY, None, at(15, 0), 0).is_none(), "morning done, evening not yet");
        assert_eq!(assess(&after, DAY, None, at(21, 30), 0).unwrap().reason, "Evening one still open");
    }

    #[test]
    fn many_a_day_is_paced_and_one_behind_is_fine() {
        let water = item(Need::Times(8), 3, "");
        // 15 waking hours, a glass every ~112 minutes; nudged three quarters into each.
        assert!(assess(&water, DAY, None, at(12, 0), 0).is_none());
        assert!(assess(&water, DAY, None, at(15, 30), 0).is_none(), "one behind");
        let c = assess(&water, DAY, None, at(17, 0), 0).unwrap();
        assert!(c.reason.starts_with("Behind: 3 of 8, about 5"), "{}", c.reason);
        assert_eq!(c.owed, 2);
    }

    #[test]
    fn once_a_day_any_time_waits_for_late_in_the_day() {
        let meds = item(Need::Times(1), 0, "");
        assert!(assess(&meds, DAY, None, at(16, 0), 0).is_none());
        assert_eq!(assess(&meds, DAY, None, at(19, 0), 0).unwrap().reason, "Still open today");
        assert!(assess(&item(Need::Times(1), 1, ""), DAY, None, at(21, 0), 0).is_none());
    }

    #[test]
    fn a_window_long_gone_fades_and_what_is_due_now_comes_first() {
        let meds = item(Need::Times(1), 0, "morning");
        let soon = assess(&meds, DAY, None, at(11, 0), 0).unwrap();
        let later = assess(&meds, DAY, None, at(11, 55), 0).unwrap();
        assert!(later.score > soon.score, "more pressing as the morning ends");
        let evening = assess(&meds, DAY, None, at(21, 30), 0).unwrap();
        assert_eq!(evening.reason, "Missed: meant for the morning");
        assert!(evening.score < THRESHOLD, "{}", evening.score);
        let bass = item(Need::Times(1), 0, "");
        let water = item(Need::Times(8), 0, "");
        let (b, w) = (assess(&bass, DAY, None, at(21, 30), 0).unwrap(), assess(&water, DAY, None, at(21, 30), 0).unwrap());
        assert!(b.score < 1.0 && w.score < 1.0 && (b.score - w.score).abs() > 0.01, "{} {}", b.score, w.score);
    }

    #[test]
    fn deadlines() {
        let due = item(Need::DueToday, 0, "");
        assert!(assess(&due, DAY, None, at(10, 0), 0).is_none());
        assert_eq!(assess(&due, DAY, None, at(14, 0), 0).unwrap().reason, "Due today");
        let late = assess(&item(Need::Overdue(3), 0, ""), DAY, None, at(10, 0), 0).unwrap();
        assert_eq!(late.reason, "3 days overdue");
        assert!(late.score < assess(&due, DAY, None, at(14, 0), 0).unwrap().score + 0.5);
    }

    #[test]
    fn overdue_tasks_nag_until_done() {
        let late = item(Need::Overdue(52), 0, "");
        for now in [at(9, 0), at(13, 0), at(21, 45)] {
            let c = assess(&late, DAY, None, now, 3).unwrap();
            assert!(c.score >= THRESHOLD, "{now}: {}", c.score);
        }
        assert!(assess(&late, DAY, None, at(8, 0), 0).is_none(), "not before the day has started");
    }

    #[test]
    fn ignored_reminders_back_off() {
        let meds = item(Need::Times(1), 0, "");
        let fresh = assess(&meds, DAY, None, at(21, 0), 0).unwrap().score;
        let ignored = assess(&meds, DAY, None, at(21, 0), 2).unwrap().score;
        assert!(ignored < THRESHOLD && fresh >= THRESHOLD, "{fresh} {ignored}");
    }

    fn taps(card: i64, minutes: &[i32]) -> Vec<TapAt> {
        minutes
            .iter()
            .enumerate()
            .map(|(d, m)| TapAt { card_id: card, day: d as i64, minute: *m, at: d as i64 * 86_400 + i64::from(*m) * 60 })
            .collect()
    }

    #[test]
    fn learns_a_steady_time_and_ignores_catching_up() {
        let mut all = taps(1, &[620, 630, 625, 640, 610, 635, 628, 632, 615, 626]);
        // Catching up at 01:00 on three cards at once: not when anything was done.
        for d in 0..10 {
            for card in [1, 2, 3] {
                all.push(TapAt { card_id: card, day: d, minute: 1500, at: d * 86_400 + 1500 * 60 + card });
            }
        }
        let p = learn(&all);
        let meds = p[&1].slot(0).unwrap();
        assert!((620..=632).contains(&meds.usual), "{meds:?}");
        assert_eq!(p[&1].usual_label().as_deref(), Some(format!("~{}", clock(meds.usual)).as_str()));
        assert!(p.get(&2).is_none_or(|q| q.slot(0).is_none()), "bursts teach nothing");
        // With it learned, the reminder comes after the usual time, not at the clock's.
        let card = item(Need::Times(1), 0, "");
        let c = assess(&card, DAY, Some(&p[&1]), at(11, 30), 0).unwrap();
        assert!(c.reason.starts_with("Usually done by 10:"), "{}", c.reason);
    }

    #[test]
    fn scattered_times_are_not_learned() {
        let p = learn(&taps(1, &[480, 700, 900, 1200, 600, 1300, 500, 1000, 800, 1100]));
        assert!(p[&1].slot(0).is_none());
    }

    /// Plays a whole day minute by minute, as the scheduler would, with nothing ever tapped.
    fn play_day(items: &[Item], level: &str) -> Vec<(i32, i64, String)> {
        let mut sent: Vec<(i32, i64, String)> = Vec::new();
        for now in DAY.start..DAY.end {
            let candidates = items
                .iter()
                .filter_map(|i| {
                    let c = assess(i, DAY, None, now, 0)?;
                    let log: Vec<(i64, i32)> = sent.iter().map(|s| (s.1, s.0)).collect();
                    let about = reminders_about(i, DAY, None, now, &log);
                    Some(shared(c, about, matches!(i.need, Need::Overdue(_))))
                })
                .collect();
            let since = sent.last().map(|s| i64::from(now - s.0));
            if let Some((top, _)) = pick(candidates, sent.len(), level, since, now, DAY) {
                sent.push((now, top.card_id, top.reason));
            }
        }
        sent
    }

    #[test]
    fn a_gentle_day_keeps_a_reminder_for_the_evening() {
        let teeth = Item { card_id: 1, need: Need::Times(2), done: 0, parts: parse_parts(Some("morning,evening")), at: None };
        let water = Item { card_id: 2, need: Need::Times(8), done: 0, parts: vec![], at: None };
        let day = play_day(&[teeth.clone(), water.clone()], "gentle");
        assert_eq!(day.len(), 2, "{day:?}");
        assert!(day[0].0 < at(14, 30), "{day:?}");
        assert_eq!(day[1].1, 1, "the evening one is teeth: {day:?}");
        assert!(day[1].0 >= at(21, 0) && day[1].2 == "Evening one still open", "{day:?}");
        // Normal: four, spread out, and water doesn't take them all.
        let normal = play_day(&[teeth, water], "normal");
        assert!(normal.len() >= 3, "{normal:?}");
        assert!(normal.windows(2).all(|w| w[1].0 - w[0].0 >= 90), "{normal:?}");
        assert!(normal.iter().any(|s| s.1 == 1) && normal.iter().any(|s| s.1 == 2), "{normal:?}");
        assert_eq!(normal.last().unwrap().1, 1, "{normal:?}");
        assert_eq!(normal.iter().filter(|s| s.1 == 1).count(), 2, "teeth, morning and evening: {normal:?}");
    }

    #[test]
    fn today_is_laid_out_by_when() {
        let teeth = Item { card_id: 1, need: Need::Times(2), done: 0, parts: parse_parts(Some("morning,evening")), at: None };
        // 10:00: the morning one is now; done once, the evening one comes later.
        assert_eq!(lane(&teeth, DAY, None, at(10, 0)).0, Lane::Now);
        assert_eq!(lane(&Item { done: 1, ..teeth.clone() }, DAY, None, at(10, 0)), (Lane::Later, at(18, 0)));
        // 15:00, morning missed: still now, not hidden away.
        assert_eq!(lane(&teeth, DAY, None, at(15, 0)).0, Lane::Now);
        let meds = Item { card_id: 2, need: Need::Times(1), done: 0, parts: vec![], at: Some(at(17, 0)) };
        assert_eq!(lane(&meds, DAY, None, at(10, 0)), (Lane::Later, at(17, 0)));
        assert_eq!(lane(&meds, DAY, None, at(17, 5)).0, Lane::Now);
        let water = Item { card_id: 3, need: Need::Times(8), done: 2, parts: vec![], at: None };
        assert_eq!(lane(&water, DAY, None, at(10, 0)).0, Lane::AnyTime);
        let rent = Item { card_id: 4, need: Need::Overdue(3), done: 0, parts: vec![], at: None };
        assert_eq!(lane(&rent, DAY, None, at(10, 0)).0, Lane::Overdue);
        assert_eq!(Part::at(DAY, at(10, 0)), Part::Morning);
        assert_eq!(Part::at(DAY, at(13, 0)), Part::Day);
        assert_eq!(Part::at(DAY, at(23, 0)), Part::Evening);
    }

    #[test]
    fn picks_one_within_the_budget() {
        let c = |id, score| Candidate { card_id: id, score, reason: String::new(), owed: 1 };
        let all = vec![c(1, 0.6), c(2, 0.9), c(3, 0.3)];
        let late = at(21, 50);
        let (top, more) = pick(all.clone(), 1, "gentle", None, late, DAY).unwrap();
        assert_eq!((top.card_id, more), (2, 1));
        assert!(pick(all.clone(), 2, "gentle", None, late, DAY).is_none(), "budget spent");
        assert!(pick(all.clone(), 1, "gentle", None, at(10, 0), DAY).is_none(), "second half not reached");
        assert!(pick(all.clone(), 0, "off", None, late, DAY).is_none());
        assert!(pick(all.clone(), 0, "firm", Some(30), late, DAY).is_none(), "too soon after the last one");
        assert!(pick(vec![c(3, 0.3)], 0, "firm", None, late, DAY).is_none(), "nothing pressing");
        assert!(pick(vec![c(1, 0.6)], 0, "gentle", None, at(7, 30), DAY).is_none(), "early in a part, wait for something urgent");
    }
}

#[cfg(test)]
mod show {
    //! `cargo test --lib smart::show -- --ignored --nocapture` prints a simulated day.
    use super::*;

    #[test]
    #[ignore = "prints, asserts nothing"]
    fn print_days() {
        let day = Waking { start: 7 * 60, end: 22 * 60 };
        let teeth = Item { card_id: 1, need: Need::Times(2), done: 0, parts: parse_parts(Some("morning,evening")), at: None };
        let water = Item { card_id: 2, need: Need::Times(8), done: 0, parts: vec![], at: None };
        let names = |id: i64| if id == 1 { "Brush teeth" } else { "Hydration" };
        for level in ["gentle", "normal", "firm"] {
            let mut sent: Vec<(i32, i64, String)> = Vec::new();
            for now in day.start..day.end {
                let log: Vec<(i64, i32)> = sent.iter().map(|s| (s.1, s.0)).collect();
                let cs = [&teeth, &water]
                    .iter()
                    .filter_map(|i| Some(shared(assess(i, day, None, now, 0)?, reminders_about(i, day, None, now, &log), false)))
                    .collect();
                if let Some((top, _)) = pick(cs, sent.len(), level, sent.last().map(|s| i64::from(now - s.0)), now, day) {
                    sent.push((now, top.card_id, top.reason));
                }
            }
            println!("{level}:");
            for (at, id, why) in sent {
                println!("  {}  {:12} {why}", clock(at), names(id));
            }
        }
    }
}
