use laravel::auth::{Authenticatable, RememberToken};
use laravel::hash::PasswordHash;
use laravel::model::model;
use laravel::time::Timestamp;

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: i64,
    pub pid: String,
    pub email: String,
    pub name: String,
    #[serde(skip)]
    pub password: Option<PasswordHash>,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    pub color: String,
    pub second_tab: String,
    pub theme: String,
    pub card_prefs: String,
    pub timezone: String,
    pub avatar_version: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl User {
    #[must_use]
    pub fn tz(&self) -> chrono_tz::Tz {
        crate::domain::day::tz(&self.timezone)
    }

    #[must_use]
    pub fn prefs(&self) -> crate::domain::CardPrefs {
        crate::domain::CardPrefs::parse(&self.card_prefs)
    }

    /// Invited, hasn't set a password yet.
    #[must_use]
    pub const fn is_pending(&self) -> bool {
        self.password.is_none()
    }

    #[must_use]
    pub fn initial(&self) -> String {
        self.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()
    }

    #[must_use]
    pub fn avatar_url(&self) -> Option<String> {
        self.avatar_version.as_ref().map(|v| format!("/avatars/{}?v={v}", self.pid))
    }
}
