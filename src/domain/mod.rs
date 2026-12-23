//! Pure rules: no database, no HTTP. Everything here is unit- and property-tested.

pub mod day;
pub mod plan;
pub mod recurrence;
pub mod smart;
pub mod stats;
pub mod text;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Routine,
    Habit,
    Task,
}

impl Kind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Routine => "routine",
            Self::Habit => "habit",
            Self::Task => "task",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "routine" => Some(Self::Routine),
            "habit" => Some(Self::Habit),
            "task" => Some(Self::Task),
            _ => None,
        }
    }

    #[must_use]
    pub const fn default_emoji(self) -> &'static str {
        match self {
            Self::Routine => "🔁",
            Self::Habit => "✨",
            Self::Task => "📌",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Routine => "Routine",
            Self::Habit => "Habit",
            Self::Task => "Task",
        }
    }
}

/// Sort modes per section. The first is the default.
#[must_use]
pub fn sort_modes(kind: &str) -> &'static [&'static str] {
    match kind {
        "task" => &["due_asc", "due_desc", "custom", "alpha_asc", "alpha_desc"],
        _ => &["custom", "done_desc", "done_asc", "alpha_asc", "alpha_desc"],
    }
}

#[must_use]
pub const fn sort_label(mode: &str) -> (&'static str, &'static str) {
    match mode.as_bytes() {
        b"done_desc" => ("Most done", "Last 30 days"),
        b"done_asc" => ("Least done", "Last 30 days"),
        b"alpha_asc" => ("A–Z", "Alphabetical"),
        b"alpha_desc" => ("Z–A", "Alphabetical, backwards"),
        b"due_asc" => ("Soonest", "By due date"),
        b"due_desc" => ("Latest", "By due date, latest first"),
        _ => ("Custom", "Your own order — drag to change"),
    }
}

/// How someone likes each section of Today arranged. JSON-compatible with Hantera 1.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CardPrefs {
    #[serde(default)]
    pub sort: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub order: std::collections::HashMap<String, Vec<i64>>,
}

impl CardPrefs {
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        serde_json::from_str(raw).unwrap_or_default()
    }

    #[must_use]
    pub fn sort_for(&self, kind: &str) -> &'static str {
        let modes = sort_modes(kind);
        self.sort
            .get(kind)
            .and_then(|m| modes.iter().find(|x| **x == m.as_str()))
            .copied()
            .unwrap_or(modes[0])
    }

    #[must_use]
    pub fn order_for(&self, kind: &str) -> &[i64] {
        self.order.get(kind).map(Vec::as_slice).unwrap_or_default()
    }
}

pub const COLORS: [&str; 7] = ["aqua", "blue", "purple", "orange", "yellow", "red", "green"];
