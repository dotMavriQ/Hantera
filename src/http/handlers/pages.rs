//! The read-mostly pages: Today, Week, Stats, Team.

use axum::{
    extract::Query,
    response::{IntoResponse, Response},
    Form,
};
use serde::Deserialize;

use super::{auth::Me, back_to, render, AppState};
use crate::{
    support::{AppError, AppResult},
    repo::users,
    views::{history, today, week, Member, Shell},
};

impl super::View for TodayPage {
    const VIEW: &'static str = "today.index";
}

#[derive(serde::Serialize)]
pub struct TodayPage {
    pub shell: Shell,
    pub t: today::Today,
}

/// Today's whole list, for htmx swaps that re-arrange it (sorting, dragging).
impl super::View for TodayList {
    const VIEW: &'static str = "today._main";
}

#[derive(serde::Serialize)]
pub struct TodayList {
    pub shell: Shell,
    pub t: today::Today,
}

pub async fn today(state: AppState, me: Me) -> AppResult<Response> {
    let day = state.clock.today(me.user.tz());
    let t = today::load(&me.user,
        day,
        &state.clock.rollover_label(),
        None,
    )
    .await?;
    render(&TodayPage {
        shell: Shell::new(
            &me.user,
            "Today",
            &me.session.csrf_token,
            state.version,
            day,
        ),
        t,
    })
}

impl super::View for WeekPage {
    const VIEW: &'static str = "week.index";
}

#[derive(serde::Serialize)]
struct WeekPage {
    shell: Shell,
    w: week::Week,
    rollover: String,
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct WeekQuery {
    #[serde(default)]
    back: i64,
}

pub async fn week(
    state: AppState,
    me: Me,
    Query(q): Query<WeekQuery>,
) -> AppResult<Response> {
    let day = state.clock.today(me.user.tz());
    let w = week::load(&me.user, day, q.back.clamp(0, 520)).await?;
    render(&WeekPage {
        shell: Shell::new(&me.user, "Week", &me.session.csrf_token, state.version, day),
        w,
        rollover: state.clock.rollover_label(),
    })
}

impl super::View for HistoryPage {
    const VIEW: &'static str = "history.index";
}

#[derive(serde::Serialize)]
struct HistoryPage {
    shell: Shell,
    h: history::History,
}

pub async fn history(state: AppState, me: Me) -> AppResult<Response> {
    let day = state.clock.today(me.user.tz());
    let h = history::load(&me.user, day).await?;
    render(&HistoryPage {
        shell: Shell::new(&me.user, "Week", &me.session.csrf_token, state.version, day),
        h,
    })
}

impl super::View for TeamPage {
    const VIEW: &'static str = "team.index";
}

#[derive(serde::Serialize)]
struct TeamPage {
    shell: Shell,
    members: Vec<Member>,
}

pub async fn team(state: AppState, me: Me) -> AppResult<Response> {
    let day = state.clock.today(me.user.tz());
    let members = users::team()
        .await?
        .iter()
        .map(Member::from)
        .collect();
    render(&TeamPage {
        shell: Shell::new(&me.user, "Team", &me.session.csrf_token, state.version, day),
        members,
    })
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct TabForm {
    tab: String,
}

/// Week or Lists in the bottom bar's second spot.
pub async fn set_tab(
    state: AppState,
    me: Me,
    Form(f): Form<TabForm>,
) -> AppResult<Response> {
    let tab = match f.tab.as_str() {
        "week" | "lists" => f.tab.as_str(),
        _ => return Err(AppError::invalid("Unknown tab.").into()),
    };
    users::set_second_tab(me.user.id, tab, state.now()).await?;
    Ok(back_to(Some(if tab == "lists" {
        "/lists"
    } else {
        "/week"
    })))
}

/// Anything else: Hantera's own 404 page.
pub async fn not_found() -> Response {
    (
        axum::http::StatusCode::NOT_FOUND,
        axum::response::Html(include_str!("../../../public/static/404.html")),
    )
        .into_response()
}
