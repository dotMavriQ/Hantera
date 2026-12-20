//! The arithmetic behind History: streaks, heat levels, adherence, rhythms and trends.
//! Inputs are plain maps and lists so every function is easy to test on its own.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, Duration, NaiveDate};

use super::recurrence::monday_of;

/// Levels 1–4 measure a value against a typical big one (the 90th percentile of non-zero
/// values), so one great day reads as strong and a single outlier doesn't wash out the rest.
pub fn levels(values: &[i64]) -> impl Fn(i64) -> u8 {
    let mut nonzero: Vec<i64> = values.iter().copied().filter(|v| *v > 0).collect();
    nonzero.sort_unstable();
    let idx = (nonzero.len().saturating_sub(1) * 9 + 5) / 10;
    let reference = nonzero.get(idx).copied().unwrap_or(1).max(1);
    move |v| {
        if v <= 0 {
            return 0;
        }
        let level = (4 * v + reference - 1) / reference;
        u8::try_from(level.clamp(1, 4)).unwrap_or(4)
    }
}

/// Days in a row with something done, ending today (or yesterday: today isn't over yet).
#[must_use]
pub fn current_streak(active: &BTreeSet<NaiveDate>, today: NaiveDate) -> i64 {
    let mut day = if active.contains(&today) {
        today
    } else {
        today - Duration::days(1)
    };
    let mut n = 0;
    while active.contains(&day) {
        n += 1;
        day -= Duration::days(1);
    }
    n
}

#[must_use]
pub fn best_streak(active: &BTreeSet<NaiveDate>) -> i64 {
    let (mut best, mut run, mut prev) = (0, 0, None::<NaiveDate>);
    for d in active {
        run = if prev.is_some_and(|p| *d - p == Duration::days(1)) {
            run + 1
        } else {
            1
        };
        best = best.max(run);
        prev = Some(*d);
    }
    best
}

/// Points per week (keyed by Monday).
#[must_use]
pub fn weekly(points: &BTreeMap<NaiveDate, i64>) -> BTreeMap<NaiveDate, i64> {
    let mut out = BTreeMap::new();
    for (d, p) in points {
        *out.entry(monday_of(*d)).or_default() += p;
    }
    out
}

/// The average points on each weekday (Monday first), over the weeks between `from` and `to`.
#[must_use]
pub fn weekday_profile(
    points: &BTreeMap<NaiveDate, i64>,
    from: NaiveDate,
    to: NaiveDate,
) -> [f64; 7] {
    let mut sum = [0i64; 7];
    let mut n = [0i64; 7];
    let mut day = from;
    while day <= to {
        let i = day.weekday().num_days_from_monday() as usize;
        sum[i] += points.get(&day).copied().unwrap_or(0);
        n[i] += 1;
        day += Duration::days(1);
    }
    let mut out = [0.0; 7];
    for i in 0..7 {
        #[allow(clippy::cast_precision_loss)]
        if n[i] > 0 {
            out[i] = sum[i] as f64 / n[i] as f64;
        }
    }
    out
}

/// How many taps landed in each hour of the day.
#[must_use]
pub fn hour_profile(hours: impl IntoIterator<Item = u32>) -> [i64; 24] {
    let mut out = [0; 24];
    for h in hours {
        if let Some(slot) = out.get_mut(h as usize) {
            *slot += 1;
        }
    }
    out
}

/// The busiest stretch of the day, as a label: "Mornings (8–11)".
#[must_use]
pub fn peak_label(hours: &[i64; 24]) -> Option<String> {
    if hours.iter().all(|h| *h == 0) {
        return None;
    }
    // The 3-hour window with the most taps.
    let best = (0..24)
        .max_by_key(|h| (0..3).map(|o| hours[(h + o) % 24]).sum::<i64>())
        .unwrap_or(0);
    let part = match best {
        5..=10 => "Mornings",
        11..=13 => "Midday",
        14..=16 => "Afternoons",
        17..=20 => "Evenings",
        _ => "Late",
    };
    Some(format!("{part} ({}–{})", best, (best + 3) % 24))
}

/// A trailing average over `window` values (shorter at the start).
#[must_use]
pub fn rolling(values: &[i64], window: usize) -> Vec<f64> {
    let window = window.max(1);
    (0..values.len())
        .map(|i| {
            let from = (i + 1).saturating_sub(window);
            let slice = &values[from..=i];
            #[allow(clippy::cast_precision_loss)]
            let avg = slice.iter().sum::<i64>() as f64 / slice.len() as f64;
            avg
        })
        .collect()
}

/// The last `n` weeks against the `n` before them, as a percentage change.
/// `None` when there's nothing to compare against.
#[must_use]
pub fn momentum(weekly: &[i64], n: usize) -> Option<i64> {
    if weekly.len() < n * 2 || n == 0 {
        return None;
    }
    let recent: i64 = weekly[weekly.len() - n..].iter().sum();
    let before: i64 = weekly[weekly.len() - 2 * n..weekly.len() - n].iter().sum();
    if before == 0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    Some((((recent - before) as f64 / before as f64) * 100.0).round() as i64)
}

/// Percentage, rounded, 0 when there's nothing to divide by.
#[must_use]
pub fn percent(part: i64, whole: i64) -> i64 {
    if whole <= 0 {
        0
    } else {
        (part * 100 + whole / 2) / whole
    }
}

/// The median of some values.
#[must_use]
pub fn median(values: &mut [i64]) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    Some(if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) / 2
    } else {
        values[mid]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn levels_scale_to_a_typical_big_day() {
        let one = levels(&[2]);
        assert_eq!((one(0), one(2)), (0, 4));
        let many = levels(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 100]);
        assert_eq!(many(100), 4);
        assert_eq!(many(10), 4);
        assert_eq!(many(5), 2);
        assert_eq!(many(1), 1);
    }

    #[test]
    fn streaks() {
        let active: BTreeSet<_> = [
            "2026-12-01",
            "2026-12-02",
            "2026-12-03",
            "2026-12-05",
            "2026-12-06",
        ]
        .iter()
        .map(|s| d(s))
        .collect();
        assert_eq!(current_streak(&active, d("2026-12-06")), 2);
        assert_eq!(
            current_streak(&active, d("2026-12-07")),
            2,
            "today isn't over yet"
        );
        assert_eq!(current_streak(&active, d("2026-12-08")), 0);
        assert_eq!(best_streak(&active), 3);
    }

    #[test]
    fn peaks_and_momentum() {
        let mut h = [0; 24];
        h[8] = 5;
        h[9] = 4;
        assert_eq!(peak_label(&h).as_deref(), Some("Mornings (8–11)"));
        assert_eq!(momentum(&[10, 10, 20, 20], 2), Some(100));
        assert_eq!(momentum(&[0, 0, 5, 5], 2), None);
        assert_eq!(percent(1, 3), 33);
        assert_eq!(median(&mut [5, 1, 3]), Some(3));
    }

    proptest! {
        #[test]
        fn levels_are_monotonic(values in proptest::collection::vec(0i64..500, 0..60), a in 0i64..500, b in 0i64..500) {
            let l = levels(&values);
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            prop_assert!(l(lo) <= l(hi));
            prop_assert!(l(hi) <= 4);
            prop_assert_eq!(l(0), 0);
            if hi > 0 { prop_assert!(l(hi) >= 1); }
        }

        #[test]
        fn current_streak_never_beats_best(days in proptest::collection::btree_set(0i64..120, 0..80), t in 0i64..130) {
            let base = d("2026-01-01");
            let active: BTreeSet<_> = days.iter().map(|o| base + Duration::days(*o)).collect();
            prop_assert!(current_streak(&active, base + Duration::days(t)) <= best_streak(&active));
        }

        #[test]
        fn rolling_stays_within_range(values in proptest::collection::vec(0i64..1000, 1..40), w in 1usize..8) {
            let r = rolling(&values, w);
            let (min, max) = (*values.iter().min().unwrap(), *values.iter().max().unwrap());
            for v in r {
                #[allow(clippy::cast_precision_loss)]
                { prop_assert!(v >= min as f64 - 1e-9 && v <= max as f64 + 1e-9); }
            }
        }
    }
}
