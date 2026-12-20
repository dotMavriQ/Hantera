//! Errors a person can act on. Each carries its status, and the renderer in `app.rs` answers with
//! the sentence alone, as plain text: htmx shows it in a toast, a plain request just reads it.

use laravel::errors::Status;

#[derive(Debug, thiserror::Error, Status)]
pub enum AppError {
    /// Something the person can fix.
    #[error("{0}")]
    #[status(422)]
    Invalid(String),
    /// Not there, or not theirs to see: the same answer either way.
    #[error("That isn't here any more.")]
    #[status(404)]
    NotFound,
    #[error("{0}")]
    #[status(403)]
    Forbidden(&'static str),
    /// Too many tries; the seconds to wait.
    #[error("Too many tries. Wait {} and try again.", wait_label(*.0))]
    #[status(429)]
    TooMany(u64),
    /// Someone else got there first.
    #[error("{0}")]
    #[status(409)]
    Conflict(String),
}

pub type AppResult<T> = laravel::Result<T>;

impl AppError {
    /// The error as a failed result, for `return AppError::NotFound.fail();`.
    ///
    /// # Errors
    /// Always.
    pub fn fail<T>(self) -> AppResult<T> {
        Err(self.into())
    }

    #[must_use]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }
}

fn wait_label(seconds: u64) -> String {
    if seconds < 90 {
        format!("{seconds} seconds")
    } else {
        format!("{} minutes", seconds.div_ceil(60))
    }
}
