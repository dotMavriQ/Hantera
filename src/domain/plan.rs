//! The one sentence that says what a card will do: how often it comes up and when it
//! reminds you. The card sheet shows it live under the form and the Cards page under each
//! card, so what you set up is always said back to you in words.

use chrono::NaiveDate;

use super::Kind;
use super::recurrence::Recurrence;
use super::smart::{Part, clock};

/// Everything the sentence depends on.
#[derive(Debug, Clone)]
pub struct Plan {
    pub kind: Kind,
    pub rule: Option<Recurrence>,
    pub start: NaiveDate,
    pub per_day: i64,
    pub parts: Vec<Part>,
    pub at: Option<i32>,
    pub due_on: Option<NaiveDate>,
    pub cap: Option<i64>,
    /// The person's reminder level isn't Off.
    pub reminders: bool,
}

fn times(n: i64) -> String {
    match n {
        1 => "Once a day".into(),
        2 => "Twice a day".into(),
        n => format!("{n} times a day"),
    }
}

fn parts_phrase(parts: &[Part]) -> Option<String> {
    if parts.is_empty() || parts.len() == 3 {
        return None;
    }
    let names: Vec<&str> = parts
        .iter()
        .map(|p| match p {
            Part::Morning => "morning",
            Part::Day => "afternoon",
            Part::Evening => "evening",
        })
        .collect();
    Some(match names.as_slice() {
        [one] => format!("in the {one}"),
        [a, b] => format!("in the {a} and {b}"),
        _ => names.join(", "),
    })
}

fn day_name(d: NaiveDate, today: NaiveDate) -> String {
    match (d - today).num_days() {
        0 => "today".into(),
        1 => "tomorrow".into(),
        2..=6 => d.format("%A").to_string(),
        _ => d.format("%a %-d %b").to_string(),
    }
}

impl Plan {
    /// How often it comes up: "Thursdays and Sundays", "Twice a day, in the morning and evening".
    #[must_use]
    pub fn how_often(&self, today: NaiveDate) -> String {
        match self.kind {
            Kind::Task => match self.due_on {
                None => "Once, whenever you get to it".into(),
                Some(d) if d < today => format!("Once, was due {}", d.format("%a %-d %b")),
                Some(d) => format!("Once, by {}", day_name(d, today)),
            },
            Kind::Habit => match self.cap {
                Some(n) => format!("Counted whenever it happens, up to {n} a day"),
                None => "Counted whenever it happens".into(),
            },
            Kind::Routine => {
                let rule = self.rule.clone().unwrap_or_default();
                let daily = rule == Recurrence::daily();
                let mut s = if daily {
                    if self.per_day > 1 { times(self.per_day) } else { "Every day".into() }
                } else {
                    weekday_plural(&rule.label(self.start))
                };
                if !daily && self.per_day > 1 {
                    s = format!("{s}, {}", times(self.per_day).to_lowercase());
                }
                if let Some(p) = self.at.is_none().then(|| parts_phrase(&self.parts)).flatten() {
                    s = format!("{s}, {p}");
                }
                if self.start > today {
                    s = format!("{s}, from {}", day_name(self.start, today));
                }
                s
            }
        }
    }

    /// When it reminds you.
    #[must_use]
    pub fn reminder(&self) -> String {
        if self.kind == Kind::Habit {
            return "never reminds you".into();
        }
        if self.kind == Kind::Task && self.due_on.is_none() {
            return "no reminders until it has a date".into();
        }
        if !self.reminders {
            return "reminders are off in Settings".into();
        }
        if let Some(at) = self.at {
            return format!("reminder at {}", clock(at));
        }
        if self.kind == Kind::Task {
            return "reminded on the day, then daily until it's done".into();
        }
        let rolling = self.rule.as_ref().is_some_and(Recurrence::is_rolling);
        if rolling {
            return "reminded when it's due, until you do it".into();
        }
        let n = self.per_day;
        let one_per_part = !self.parts.is_empty() && usize::try_from(n).is_ok_and(|n| n == self.parts.len());
        match n {
            1 if self.parts.is_empty() || self.parts.len() == 3 => "reminded if it's still open late in the day".into(),
            1 => "reminded if it's still open near the end of that time".into(),
            _ if one_per_part => "reminded if one's still open near the end of its time".into(),
            _ => "reminded when you fall behind".into(),
        }
    }

    /// The short form for lists: how often, plus a set time if there is one.
    #[must_use]
    pub fn short(&self, today: NaiveDate) -> String {
        if self.kind == Kind::Habit {
            return self.cap.map_or_else(|| "Tap when it happens".into(), |n| format!("Up to {n} a day"));
        }
        match self.at {
            Some(at) if self.kind != Kind::Habit => format!("{} · {}", self.how_often(today), clock(at)),
            _ => self.how_often(today),
        }
    }

    #[must_use]
    pub fn sentence(&self, today: NaiveDate) -> String {
        format!("{} · {}", self.how_often(today), self.reminder())
    }
}

/// "Every Thu, Sun" → "Thursdays and Sundays"; "Every Monday" → "Mondays". Other labels as they are.
fn weekday_plural(label: &str) -> String {
    const NAMES: [(&str, &str); 7] = [
        ("Mon", "Mondays"),
        ("Tue", "Tuesdays"),
        ("Wed", "Wednesdays"),
        ("Thu", "Thursdays"),
        ("Fri", "Fridays"),
        ("Sat", "Saturdays"),
        ("Sun", "Sundays"),
    ];
    let Some(rest) = label.strip_prefix("Every ") else { return label.to_string() };
    let names: Option<Vec<&str>> = rest
        .split(", ")
        .map(|d| NAMES.iter().find(|(short, _)| d == *short || d.starts_with(short) && d.ends_with("day")).map(|(_, p)| *p))
        .collect();
    match names.as_deref() {
        Some([one]) => (*one).to_string(),
        Some([init @ .., last]) if !init.is_empty() => format!("{} and {last}", init.join(", ")),
        _ => label.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::recurrence::Unit;
    use crate::domain::smart::parse_parts;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn routine(rule: Recurrence) -> Plan {
        Plan { kind: Kind::Routine, rule: Some(rule), start: d("2026-12-01"), per_day: 1, parts: vec![], at: None, due_on: None, cap: None, reminders: true }
    }

    const TODAY: &str = "2026-12-23";

    #[test]
    fn says_what_will_happen() {
        let today = d(TODAY);
        let mut teeth = routine(Recurrence::daily());
        teeth.per_day = 2;
        teeth.parts = parse_parts(Some("morning,evening"));
        assert_eq!(teeth.sentence(today), "Twice a day, in the morning and evening · reminded if one's still open near the end of its time");

        let mut water = routine(Recurrence::daily());
        water.per_day = 8;
        assert_eq!(water.sentence(today), "8 times a day · reminded when you fall behind");

        let mut meds = routine(Recurrence { every: 1, unit: Unit::Week, weekdays: vec![3, 6], after: false });
        meds.at = Some(17 * 60);
        assert_eq!(meds.sentence(today), "Thursdays and Sundays · reminder at 17:00");

        let mut shower = routine(Recurrence { every: 2, unit: Unit::Day, weekdays: vec![], after: true });
        shower.parts = parse_parts(Some("evening"));
        assert_eq!(shower.sentence(today), "Every 2 days after the last time, in the evening · reminded when it's due, until you do it");

        let mut bed = routine(Recurrence::daily());
        bed.parts = parse_parts(Some("morning"));
        assert_eq!(bed.sentence(today), "Every day, in the morning · reminded if it's still open near the end of that time");

        let love = Plan { kind: Kind::Habit, ..routine(Recurrence::daily()) };
        assert_eq!(love.sentence(today), "Counted whenever it happens · never reminds you");

        let mut rent = Plan { kind: Kind::Task, rule: None, ..routine(Recurrence::daily()) };
        assert_eq!(rent.sentence(today), "Once, whenever you get to it · no reminders until it has a date");
        rent.due_on = Some(d("2027-01-01"));
        assert_eq!(rent.sentence(today), "Once, by Fri 1 Jan · reminded on the day, then daily until it's done");
        rent.reminders = false;
        assert_eq!(rent.reminder(), "reminders are off in Settings");
    }

    #[test]
    fn weekday_names_read_naturally() {
        assert_eq!(weekday_plural("Every Monday"), "Mondays");
        assert_eq!(weekday_plural("Every Mon, Wed, Fri"), "Mondays, Wednesdays and Fridays");
        assert_eq!(weekday_plural("Weekdays"), "Weekdays");
        assert_eq!(weekday_plural("Every day"), "Every day");
    }
}
