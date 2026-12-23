use laravel::config::Section;

/// Hantera's own settings. Everything else (URL, database, sessions, mail) is Laravel's.
#[derive(Clone, Section)]
pub struct Hantera {
    /// Before this hour (local time) it is still yesterday.
    #[env("HANTERA_ROLLOVER_HOUR", default = 6)]
    pub rollover_hour: u32,
    /// Who push services contact about this server's notifications.
    #[env("HANTERA_VAPID_SUBJECT", default = "mailto:hantera@localhost")]
    pub vapid_subject: String,
    /// A session ends this many days after sign-in, however active.
    #[env("HANTERA_SESSION_MAX_DAYS", default = 180)]
    pub session_max_days: i64,
    /// Pins "now" for the end-to-end suite (RFC 3339). Never set in production.
    #[env("HANTERA_FIXED_NOW")]
    pub fixed_now: Option<String>,
    /// Push notifications go nowhere and are kept for inspection (end-to-end suite).
    #[env("HANTERA_PUSH_CAPTURE", default = false)]
    pub push_capture: bool,
    /// Shows `/smart`, a page that explains what the reminders would do and why. For
    /// trying settings out locally; leave off in production.
    #[env("HANTERA_SMART_PREVIEW", default = false)]
    pub smart_preview: bool,
}
