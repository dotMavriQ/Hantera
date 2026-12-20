//! Which day it is, for a person: their own timezone, and the rollover hour (before it,
//! it's still yesterday). Every "today" in Hantera comes from here.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, Timelike, Utc};
use chrono_tz::Tz;

#[derive(Clone, Copy, Debug)]
pub struct Clock {
    pub rollover_hour: u32,
    /// Tests and the e2e suite pin "now"; production leaves it `None`.
    pub fixed_now: Option<DateTime<Utc>>,
}

impl Clock {
    #[must_use]
    pub fn now(&self) -> DateTime<Utc> {
        use chrono::SubsecRound;
        self.fixed_now
            .unwrap_or_else(|| {
                let now = laravel::now().timestamp();
                DateTime::from_timestamp(now.as_second(), 0).unwrap_or_default()
            })
            .trunc_subsecs(0)
    }

    /// The person's local wall-clock time.
    #[must_use]
    pub fn local(&self, tz: Tz) -> NaiveDateTime {
        self.now().with_timezone(&tz).naive_local()
    }

    /// The day as Hantera sees it for someone in `tz`.
    #[must_use]
    pub fn today(&self, tz: Tz) -> NaiveDate {
        (self.local(tz) - Duration::hours(i64::from(self.rollover_hour))).date()
    }

    /// The local hour (0–23) for someone in `tz`.
    #[must_use]
    pub fn hour(&self, tz: Tz) -> u32 {
        self.local(tz).hour()
    }

    #[must_use]
    pub fn rollover_label(&self) -> String {
        format!("{:02}:00", self.rollover_hour)
    }
}

/// A timezone name, or Lisbon if it can't be read.
#[must_use]
pub fn tz(name: &str) -> Tz {
    name.parse().unwrap_or(chrono_tz::Europe::Lisbon)
}

/// "HH:MM" in the person's timezone.
#[must_use]
pub fn clock_time(at: impl Into<DateTime<Utc>>, tz: Tz) -> String {
    let at: DateTime<Utc> = at.into();
    at.with_timezone(&tz).format("%H:%M").to_string()
}

/// "Today", "Tomorrow", "Thursday" (within a week), else "Thu 6 Nov".
#[must_use]
pub fn relative_day(day: impl Into<NaiveDate>, today: NaiveDate) -> String {
    let day: NaiveDate = day.into();
    match (day - today).num_days() {
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        2..=6 => day.format("%A").to_string(),
        _ => day.format("%a %-d %b").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn rollover_keeps_yesterday_until_six() {
        let at = |h| Clock {
            rollover_hour: 6,
            fixed_now: Some(
                chrono_tz::Europe::Lisbon
                    .with_ymd_and_hms(2026, 12, 11, h, 30, 0)
                    .unwrap()
                    .with_timezone(&Utc),
            ),
        };
        let lisbon = chrono_tz::Europe::Lisbon;
        assert_eq!(at(5).today(lisbon).to_string(), "2026-12-10");
        assert_eq!(at(6).today(lisbon).to_string(), "2026-12-11");
        // Stockholm is an hour ahead: at 05:30 in Lisbon it's 06:30 there.
        assert_eq!(
            at(5).today(chrono_tz::Europe::Stockholm).to_string(),
            "2026-12-11"
        );
    }
}
