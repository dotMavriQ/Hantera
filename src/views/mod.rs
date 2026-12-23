//! What the pages show, computed from the database. Templates only format these.

pub mod history;
pub mod lists;
pub mod smart;
pub mod today;
pub mod week;

use crate::models::User;

/// A person as the pages show them.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Member {
    pub id: i64,
    pub pid: String,
    pub name: String,
    pub color: String,
    pub initial: String,
    pub avatar: Option<String>,
    pub pending: bool,
}

impl From<&User> for Member {
    fn from(u: &User) -> Self {
        Self {
            id: u.id,
            pid: u.pid.clone(),
            name: u.name.clone(),
            color: u.color.clone(),
            initial: u.initial(),
            avatar: u.avatar_url(),
            pending: u.is_pending(),
        }
    }
}

/// Everything the page frame needs: who's signed in, which tab is lit, the bottom bar.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Shell {
    pub me: Member,
    pub active: &'static str,
    pub tab2: &'static str,
    /// "auto", "light" or "dark".
    pub theme: &'static str,
    pub csrf: String,
    /// Cache-busting version for static files.
    pub v: &'static str,
    /// The new-card sheet's defaults.
    pub blank: today::CardFormView,
}

impl Shell {
    #[must_use]
    pub fn new(
        me: &User,
        active: &'static str,
        csrf: &str,
        v: &'static str,
        today: chrono::NaiveDate,
    ) -> Self {
        Self {
            me: Member::from(me),
            active,
            tab2: if me.second_tab == "lists" {
                "Lists"
            } else {
                "Week"
            },
            theme: match me.theme.as_str() {
                "light" => "light",
                "dark" => "dark",
                _ => "auto",
            },
            csrf: csrf.to_string(),
            v,
            blank: today::CardFormView::blank(today),
        }
    }
}

/// Owner's name as the viewer sees it: "You" for themselves.
#[must_use]
pub fn owner_name(team: &[User], owner: i64, me: i64) -> String {
    if owner == me {
        "You".to_string()
    } else {
        team.iter()
            .find(|u| u.id == owner)
            .map(|u| u.name.clone())
            .unwrap_or_default()
    }
}
