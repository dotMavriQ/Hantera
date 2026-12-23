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
            Self::Day => "Daytime",
            Self::Evening => "Evening",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == s.trim())
    }

    /// Where this part sits in a waking day.
    fn window(self, day: Waking) -> (i32, i32) {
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
        Need::Times(_) if paced => format!("{} of {n} so far, about {expected} by now", item.done),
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

/// The least time between two reminders, in minutes.
pub const MIN_GAP: i64 = 90;

/// What to send now, if anything: the most pressing candidate, plus how many others are
/// waiting. Nothing when the day's budget is spent, the last reminder was too recent, or
/// nothing is pressing enough.
#[must_use]
pub fn pick(mut candidates: Vec<Candidate>, sent_today: usize, level: &str, minutes_since_last: Option<i64>) -> Option<(Candidate, usize)> {
    if sent_today >= budget(level) || minutes_since_last.is_some_and(|m| m < MIN_GAP) {
        return None;
    }
    candidates.retain(|c| c.score >= THRESHOLD);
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
        Item { card_id: 1, need, done, parts: parse_parts(Some(parts)) }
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
        assert!(c.reason.starts_with("3 of 8 so far, about 5"), "{}", c.reason);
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

    #[test]
    fn picks_one_within_the_budget() {
        let c = |id, score| Candidate { card_id: id, score, reason: String::new(), owed: 1 };
        let all = vec![c(1, 0.6), c(2, 0.9), c(3, 0.3)];
        let (top, more) = pick(all.clone(), 0, "gentle", None).unwrap();
        assert_eq!((top.card_id, more), (2, 1));
        assert!(pick(all.clone(), 2, "gentle", None).is_none(), "budget spent");
        assert!(pick(all.clone(), 0, "off", None).is_none());
        assert!(pick(all.clone(), 0, "firm", Some(30)).is_none(), "too soon after the last one");
        assert!(pick(vec![c(3, 0.3)], 0, "firm", None).is_none(), "nothing pressing");
    }
}
