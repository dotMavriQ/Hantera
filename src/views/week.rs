//! The weekly scoreboard, Monday to Sunday.

use chrono::{Datelike, Duration, NaiveDate};

use super::Member;
use crate::{
    models::User,
    support::AppResult,
    repo::{
        cards,
        users,
    },
};

#[derive(Debug, Clone, serde::Serialize)]
pub struct BoardRow {
    pub member: Member,
    pub is_me: bool,
    pub points: i64,
    pub cleared: i64,
    pub percent: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DayBar {
    pub label: String,
    pub points: i64,
    pub percent: i64,
    pub is_today: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(remote = "Self")]
pub struct Week {
    pub back: i64,
    pub range: String,
    pub board: Vec<BoardRow>,
    pub days: Vec<DayBar>,
}

impl Week {
    #[must_use]
    pub fn title(&self) -> String {
        match self.back {
            0 => "This week".into(),
            1 => "Last week".into(),
            n => format!("{n} weeks ago"),
        }
    }
}

/// The week `back` weeks ago (0 = this one).
///
/// # Errors
/// On a database error.
pub async fn load(me: &User, today: NaiveDate, back: i64) -> AppResult<Week> {
    let back = back.clamp(0, 520);
    let monday = today
        - Duration::days(i64::from(today.weekday().num_days_from_monday()))
        - Duration::weeks(back);
    let sunday = monday + Duration::days(6);
    let rows = cards::completions_between(monday, sunday).await?;
    let team = users::team().await?;

    let mut board: Vec<BoardRow> = team
        .iter()
        .map(|u| {
            let theirs = rows.iter().filter(|r| r.user_id == u.id);
            BoardRow {
                member: Member::from(u),
                is_me: u.id == me.id,
                points: theirs.clone().map(|r| r.points).sum(),
                cleared: theirs.map(|r| r.count).sum(),
                percent: 0,
            }
        })
        .collect();
    // Highest first; on a tie, you come first, so a fresh week doesn't put you last.
    board.sort_by_key(|r| (-r.points, !r.is_me));
    let top = board.first().map_or(0, |r| r.points).max(1);
    for r in &mut board {
        r.percent = r.points * 100 / top;
    }

    let mut days: Vec<DayBar> = (0..7)
        .map(|i| {
            let day = monday + Duration::days(i);
            DayBar {
                label: day.format("%a").to_string().chars().take(2).collect(),
                points: rows
                    .iter()
                    .filter(|r| r.user_id == me.id && r.day == day)
                    .map(|r| r.points)
                    .sum(),
                percent: 0,
                is_today: day == today,
            }
        })
        .collect();
    let best = days.iter().map(|d| d.points).max().unwrap_or(0).max(1);
    for d in &mut days {
        d.percent = d.points * 100 / best;
    }

    Ok(Week {
        back,
        range: format!("{} – {}", monday.format("%-d %b"), sunday.format("%-d %b")),
        board,
        days,
    })
}

crate::computed!(Week { title });
