//! How often a routine comes due, anchored at its start date.
//!
//! Stored as JSON in `cards.recurrence`, byte-compatible with Hantera 1:
//! "every other Thursday" is `{"every":2,"unit":"week","weekdays":[3]}`.

use chrono::{Datelike, Duration, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recurrence {
    pub every: u32,
    pub unit: Unit,
    /// Days of the week (0 = Monday) for weekly rules. Empty means the start date's weekday.
    #[serde(default)]
    pub weekdays: Vec<u8>,
    /// Day rules only: counted from the last time it was done, not from the start date.
    /// "Shower every 2 days" moves along when it's done a day late.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub after: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Day,
    Week,
    Month,
}

pub const WEEKDAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
pub const WEEKDAY_KEYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

impl Default for Recurrence {
    fn default() -> Self {
        Self::daily()
    }
}

impl Recurrence {
    #[must_use]
    pub const fn daily() -> Self {
        Self {
            every: 1,
            unit: Unit::Day,
            weekdays: Vec::new(),
            after: false,
        }
    }

    /// Counted from the last time it was done ("every 2 days after the last time").
    #[must_use]
    pub fn is_rolling(&self) -> bool {
        self.after && self.unit == Unit::Day && self.every > 1
    }

    /// For a rolling rule: is it due on `day`, given the last day it was done *before* `day`?
    /// Never done yet: due from the start. Otherwise due once `every` days have passed, and
    /// still due every day after that until it's done.
    #[must_use]
    pub fn rolling_due(&self, start: NaiveDate, day: NaiveDate, last_before: Option<NaiveDate>) -> bool {
        day >= start && last_before.is_none_or(|l| (day - l).num_days() >= i64::from(self.every.max(1)))
    }

    /// For a rolling rule: the days it first came due between `from` and `to`, plus the days
    /// it was done, given every day it was done. The days after the first, while it waits,
    /// aren't counted again, so one late shower is one miss, not three.
    #[must_use]
    pub fn rolling_due_days(&self, start: NaiveDate, done: &[NaiveDate], from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
        let mut out = Vec::new();
        let mut day = from.max(start);
        while day <= to {
            let last = done.iter().copied().filter(|d| *d < day).max();
            let first_due = match last {
                None => day == start.max(from),
                Some(l) => (day - l).num_days() == i64::from(self.every.max(1)),
            };
            if done.contains(&day) || first_due {
                out.push(day);
            }
            day = match day.succ_opt() {
                Some(d) => d,
                None => break,
            };
        }
        out
    }

    /// Reads a stored rule; an unreadable one means "every day", as before.
    #[must_use]
    pub fn parse(raw: Option<&str>) -> Self {
        raw.and_then(|r| serde_json::from_str(r).ok())
            .unwrap_or_else(Self::daily)
    }

    #[must_use]
    pub fn to_json(&self) -> String {
        serde_json::to_string(self)
            .unwrap_or_else(|_| r#"{"every":1,"unit":"day","weekdays":[]}"#.into())
    }

    #[must_use]
    pub fn is_due(&self, start: NaiveDate, day: NaiveDate) -> bool {
        if day < start {
            return false;
        }
        let every = i64::from(self.every.max(1));
        match self.unit {
            Unit::Day => (day - start).num_days() % every == 0,
            Unit::Week => {
                let weeks = (monday_of(day) - monday_of(start)).num_days() / 7;
                weeks % every == 0 && self.on_weekdays(start).contains(&weekday_index(day))
            }
            Unit::Month => {
                let months = i64::from(day.year() - start.year()) * 12 + i64::from(day.month())
                    - i64::from(start.month());
                months % every == 0 && day.day() == start.day().min(days_in_month(day))
            }
        }
    }

    /// The first due day strictly after `after`, looking at most two years ahead.
    #[must_use]
    pub fn next_due(&self, start: NaiveDate, after: NaiveDate) -> Option<NaiveDate> {
        let mut day = after.max(start - Duration::days(1));
        for _ in 0..(366 * 2) {
            day = day.succ_opt()?;
            if self.is_due(start, day) {
                return Some(day);
            }
        }
        None
    }

    /// Due days in `from..=to`.
    pub fn due_days(
        &self,
        start: NaiveDate,
        from: NaiveDate,
        to: NaiveDate,
    ) -> impl Iterator<Item = NaiveDate> + '_ {
        let first = from.max(start);
        std::iter::successors(Some(first), |d| d.succ_opt())
            .take_while(move |d| *d <= to)
            .filter(move |d| self.is_due(start, *d))
    }

    /// Plain-language schedule: "Every day", "Weekdays", "Every other Thursday".
    #[must_use]
    pub fn label(&self, start: NaiveDate) -> String {
        let n = self.every.max(1);
        match self.unit {
            Unit::Day if n == 1 => "Every day".to_string(),
            Unit::Day if self.after => format!("Every {n} days after the last time"),
            Unit::Day if n == 2 => "Every other day".to_string(),
            Unit::Day => format!("Every {n} days"),
            Unit::Week => {
                let days = self.on_weekdays(start);
                if n == 1 && days.len() == 7 {
                    return "Every day".to_string();
                }
                if n == 1 && days == [0, 1, 2, 3, 4] {
                    return "Weekdays".to_string();
                }
                if n == 1 && days == [5, 6] {
                    return "Weekends".to_string();
                }
                let names = if days.len() == 1 {
                    WEEKDAY_NAMES[usize::from(days[0])].to_string()
                } else {
                    days.iter()
                        .map(|d| &WEEKDAY_NAMES[usize::from(*d)][..3])
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                match n {
                    1 => format!("Every {names}"),
                    2 => format!("Every other {names}"),
                    _ => format!("Every {n} weeks on {names}"),
                }
            }
            Unit::Month => {
                let on = ordinal(start.day());
                if n == 1 {
                    format!("Monthly on the {on}")
                } else {
                    format!("Every {n} months on the {on}")
                }
            }
        }
    }

    #[must_use]
    pub fn on_weekdays(&self, start: NaiveDate) -> Vec<u8> {
        if self.weekdays.is_empty() {
            vec![weekday_index(start)]
        } else {
            let mut days: Vec<u8> = self.weekdays.iter().copied().filter(|d| *d < 7).collect();
            days.sort_unstable();
            days.dedup();
            if days.is_empty() {
                vec![weekday_index(start)]
            } else {
                days
            }
        }
    }

    /// The sheet controls that would produce this rule again.
    #[must_use]
    pub fn form(&self, start: NaiveDate) -> RepeatForm {
        let days = self.on_weekdays(start);
        let names = days.iter().map(|d| WEEKDAY_KEYS[usize::from(*d)]).collect();
        let (repeat, unit) = match (self.unit, self.every) {
            (Unit::Day, 1) => ("daily", "day"),
            (Unit::Week, 1) if days == [0, 1, 2, 3, 4] => ("weekdays", "week"),
            (Unit::Week, 1) if days.len() == 7 => ("daily", "day"),
            (Unit::Week, 1) => ("weekly", "week"),
            (Unit::Week, 2) => ("biweekly", "week"),
            (Unit::Month, 1) => ("monthly", "month"),
            (Unit::Day, _) => ("custom", "day"),
            (Unit::Week, _) => ("custom", "week"),
            (Unit::Month, _) => ("custom", "month"),
        };
        RepeatForm {
            repeat,
            interval: self.every.max(1),
            unit,
            weekdays: names,
            after: self.after,
        }
    }

    /// Reads the sheet's "Repeats" controls. `start` supplies the weekday when none is ticked.
    #[must_use]
    pub fn from_form(
        repeat: &str,
        interval: Option<&str>,
        unit: Option<&str>,
        weekdays: &[String],
        start: NaiveDate,
        after: bool,
    ) -> Self {
        let weekdays: Vec<u8> = weekdays
            .iter()
            .filter_map(|d| WEEKDAY_KEYS.iter().position(|n| n == d))
            .filter_map(|i| u8::try_from(i).ok())
            .collect();
        let weekly = |every| Self {
            every,
            unit: Unit::Week,
            weekdays: weekdays.clone(),
            after: false,
        };
        let rule = match repeat {
            "weekdays" => Self {
                every: 1,
                unit: Unit::Week,
                weekdays: vec![0, 1, 2, 3, 4],
                after: false,
            },
            "weekly" => weekly(1),
            "biweekly" => weekly(2),
            "monthly" => Self {
                every: 1,
                unit: Unit::Month,
                weekdays: vec![],
                after: false,
            },
            "custom" => {
                let every = interval
                    .and_then(|n| n.trim().parse().ok())
                    .unwrap_or(1u32)
                    .clamp(1, 99);
                match unit {
                    Some("week") => weekly(every),
                    Some("month") => Self {
                        every,
                        unit: Unit::Month,
                        weekdays: vec![],
                        after: false,
                    },
                    _ => Self {
                        every,
                        unit: Unit::Day,
                        weekdays: vec![],
                        after: false,
                    },
                }
            }
            _ => Self::daily(),
        };
        let mut rule = rule.anchored(start);
        rule.after = after && rule.unit == Unit::Day && rule.every > 1;
        rule
    }

    fn anchored(mut self, start: NaiveDate) -> Self {
        if self.unit == Unit::Week && self.weekdays.is_empty() {
            self.weekdays = vec![weekday_index(start)];
        }
        self
    }
}

/// A rule as the card sheet shows it: which preset chip, plus the custom controls.
#[derive(Debug, Clone)]
pub struct RepeatForm {
    pub repeat: &'static str,
    pub interval: u32,
    pub unit: &'static str,
    pub weekdays: Vec<&'static str>,
    pub after: bool,
}

#[must_use]
pub fn weekday_index(day: NaiveDate) -> u8 {
    u8::try_from(day.weekday().num_days_from_monday()).unwrap_or(0)
}

#[must_use]
pub fn monday_of(day: NaiveDate) -> NaiveDate {
    day - Duration::days(i64::from(day.weekday().num_days_from_monday()))
}

fn days_in_month(day: NaiveDate) -> u32 {
    let (y, m) = if day.month() == 12 {
        (day.year() + 1, 1)
    } else {
        (day.year(), day.month() + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1)
        .and_then(|first| first.pred_opt())
        .map_or(28, |last| last.day())
}

#[must_use]
pub fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn every_other_thursday() {
        let r = Recurrence {
            every: 2,
            unit: Unit::Week,
            weekdays: vec![3],
            after: false,
        };
        let start = d("2026-10-20");
        assert!(r.is_due(start, d("2026-10-22")));
        assert!(!r.is_due(start, d("2026-10-29")));
        assert!(r.is_due(start, d("2026-11-05")));
        assert!(!r.is_due(start, d("2026-11-04")));
        assert_eq!(r.next_due(start, d("2026-10-22")), Some(d("2026-11-05")));
        assert_eq!(r.label(start), "Every other Thursday");
    }

    #[test]
    fn every_three_days_and_monthly() {
        let r = Recurrence {
            every: 3,
            unit: Unit::Day,
            weekdays: vec![],
            after: false,
        };
        let start = d("2026-10-01");
        assert!(r.is_due(start, d("2026-10-04")));
        assert!(!r.is_due(start, d("2026-10-05")));
        assert!(!r.is_due(start, d("2026-09-28")));
        let m = Recurrence {
            every: 1,
            unit: Unit::Month,
            weekdays: vec![],
            after: false,
        };
        let start = d("2026-01-31");
        assert!(m.is_due(start, d("2026-02-28")));
        assert_eq!(m.label(start), "Monthly on the 31st");
    }

    #[test]
    fn reads_hantera_1_rules() {
        let r = Recurrence::parse(Some(r#"{"every":2,"unit":"week","weekdays":[1]}"#));
        assert_eq!(
            r,
            Recurrence {
                every: 2,
                unit: Unit::Week,
                weekdays: vec![1],
                after: false,
            }
        );
        assert_eq!(Recurrence::parse(Some("garbage")), Recurrence::daily());
        assert_eq!(Recurrence::parse(None), Recurrence::daily());
    }

    #[test]
    fn weekday_labels() {
        let start = d("2026-10-19");
        let r = Recurrence {
            every: 1,
            unit: Unit::Week,
            weekdays: vec![0, 1, 2, 3, 4],
            after: false,
        };
        assert_eq!(r.label(start), "Weekdays");
        let r = Recurrence {
            every: 1,
            unit: Unit::Week,
            weekdays: vec![0, 3],
            after: false,
        };
        assert_eq!(r.label(start), "Every Mon, Thu");
    }

    fn rule() -> impl Strategy<Value = Recurrence> {
        (1u32..10, 0u8..3, proptest::collection::vec(0u8..7, 0..7)).prop_map(
            |(every, u, weekdays)| Recurrence {
                every,
                unit: [Unit::Day, Unit::Week, Unit::Month][usize::from(u)],
                weekdays,
                after: false,
            },
        )
    }

    #[test]
    fn every_two_days_after_the_last_time() {
        let r = Recurrence { every: 2, unit: Unit::Day, weekdays: vec![], after: true };
        assert!(r.is_rolling());
        let start = d("2026-12-01");
        // Never done: due from the start.
        assert!(r.rolling_due(start, d("2026-12-01"), None));
        // Done the 10th: not the 11th, due the 12th, and still due the 13th if it waits.
        let last = Some(d("2026-12-10"));
        assert!(!r.rolling_due(start, d("2026-12-11"), last));
        assert!(r.rolling_due(start, d("2026-12-12"), last));
        assert!(r.rolling_due(start, d("2026-12-13"), last));
        // History: done 1st, 3rd, then late on the 6th (due since the 5th). Due days are when
        // it first came due plus the days it was done; the 5th counts once as missed.
        let done = [d("2026-12-01"), d("2026-12-03"), d("2026-12-06")];
        let due = r.rolling_due_days(start, &done, d("2026-12-01"), d("2026-12-09"));
        assert_eq!(due, vec![d("2026-12-01"), d("2026-12-03"), d("2026-12-05"), d("2026-12-06"), d("2026-12-08")]);
        assert_eq!(r.label(start), "Every 2 days after the last time");
        // It survives saving.
        assert_eq!(Recurrence::parse(Some(&r.to_json())), r);
        // Older rules have no "after": they read as calendar rules.
        assert!(!Recurrence::parse(Some(r#"{"every":2,"unit":"day","weekdays":[]}"#)).after);
    }

    proptest! {
        /// next_due always lands on a due day, and there is no due day in between.
        #[test]
        fn next_due_is_the_next_due_day(r in rule(), s in 0i64..800, a in 0i64..800) {
            let start = d("2025-01-01") + Duration::days(s);
            let after = d("2025-01-01") + Duration::days(a);
            if let Some(next) = r.next_due(start, after) {
                prop_assert!(next > after);
                prop_assert!(r.is_due(start, next));
                let mut day = after.succ_opt().unwrap();
                while day < next {
                    prop_assert!(!r.is_due(start, day));
                    day = day.succ_opt().unwrap();
                }
            }
        }

        /// Nothing is ever due before it starts, and the start itself is due for daily rules.
        #[test]
        fn never_due_before_start(r in rule(), s in 0i64..800, back in 1i64..400) {
            let start = d("2025-01-01") + Duration::days(s);
            prop_assert!(!r.is_due(start, start - Duration::days(back)));
            if r.unit == Unit::Day { prop_assert!(r.is_due(start, start)); }
        }

        /// What the sheet shows for a rule, posted back, is the same rule.
        #[test]
        fn form_round_trips(r in rule(), s in 0i64..800) {
            let start = d("2025-01-01") + Duration::days(s);
            let r = r.anchored(start);
            // Normalise weekdays the way the rule reads them.
            let r = Recurrence { weekdays: if r.unit == Unit::Week { r.on_weekdays(start) } else { r.weekdays.clone() }, ..r };
            let f = r.form(start);
            let wd: Vec<String> = f.weekdays.iter().map(|s| (*s).to_string()).collect();
            let back = Recurrence::from_form(f.repeat, Some(&f.interval.to_string()), Some(f.unit), &wd, start, false);
            // A weekly rule over all seven days reads as "daily": the same days are due.
            for i in 0..120 {
                let day = start + Duration::days(i);
                prop_assert_eq!(r.is_due(start, day), back.is_due(start, day), "day {}", day);
            }
        }

        #[test]
        fn json_round_trips(r in rule()) {
            prop_assert_eq!(Recurrence::parse(Some(&r.to_json())), r);
        }
    }
}
