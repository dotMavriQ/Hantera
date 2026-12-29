//! Hantera's pages and actions, plus the few helpers every handler shares.

pub mod account;
pub mod api;
pub mod auth;
pub mod cards;
pub mod lists;
pub mod pages;
pub mod pwa;
pub mod smart;

use std::ops::Deref;

use axum::extract::FromRequestParts;
use axum::http::{HeaderMap, request::Parts};
use axum::response::{Html, IntoResponse, Redirect, Response};

use crate::config::hantera::Hantera as Settings;
use crate::domain::day::Clock;
use crate::push::{Pusher, Transport, Vapid};
use crate::support::{AppResult, At};

/// What every request shares: settings, the clock, push delivery and the asset version.
pub struct Hantera {
    pub config: Settings,
    pub clock: Clock,
    pub pusher: Pusher,
    /// Changes whenever a file under `public/` does: busts caches and names the service
    /// worker's cache.
    pub version: &'static str,
}

impl Hantera {
    #[must_use]
    pub fn now(&self) -> At {
        At(self.clock.now())
    }

    /// An absolute link to `path` on this server.
    #[must_use]
    pub fn link(&self, path: &str) -> String {
        format!("{}{path}", laravel::config().app.url.as_str().trim_end_matches('/'))
    }

    #[must_use]
    pub fn secure(&self) -> bool {
        laravel::config().app.url.as_str().starts_with("https://")
    }
}

impl Hantera {
    /// Builds the state from configuration (the push keys live in the database). Registered as
    /// a container singleton in `src/app.rs`, so every application, and every test, has its own.
    ///
    /// # Errors
    /// When the database can't be read or `HANTERA_FIXED_NOW` isn't a time.
    pub async fn build() -> laravel::Result<Self> {
        let config = laravel::config().section::<Settings>().clone();
        let vapid = Vapid::load_or_create(&config.vapid_subject).await?;
        let transport = if config.push_capture { Transport::capture() } else { Transport::http() };
        let fixed_now = config
            .fixed_now
            .as_deref()
            .map(chrono::DateTime::parse_from_rfc3339)
            .transpose()
            .map_err(|e| laravel::Error::msg(format!("HANTERA_FIXED_NOW: {e}")))?
            .map(|t| t.with_timezone(&chrono::Utc));
        Ok(Self {
            clock: Clock { rollover_hour: config.rollover_hour.min(23), fixed_now },
            pusher: Pusher { vapid, transport },
            version: asset_version(&laravel::config().app.public_path("")),
            config,
        })
    }
}

/// The shared state, from the container.
///
/// # Errors
/// When it can't be built (see [`Hantera::build`]).
pub async fn state() -> laravel::Result<laravel::container::Inject<Hantera>> {
    laravel::resolve::<Hantera>().await
}

/// The shared state as a handler argument: `state: AppState`, then `state.clock` and so on.
#[derive(Clone)]
pub struct AppState(laravel::container::Inject<Hantera>);

impl Deref for AppState {
    type Target = Hantera;

    fn deref(&self) -> &Hantera {
        &self.0
    }
}

impl<S: Send + Sync> FromRequestParts<S> for AppState {
    type Rejection = laravel::Error;

    async fn from_request_parts(_: &mut Parts, _: &S) -> Result<Self, laravel::Error> {
        state().await.map(Self)
    }
}

/// A hash of everything under `public/`, so a deploy never serves yesterday's JS with
/// today's HTML.
#[must_use]
pub fn asset_version(dir: &std::path::Path) -> &'static str {
    use sha2::{Digest, Sha256};
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(entries) = std::fs::read_dir(&d) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() { stack.push(p) } else { files.push(p) }
            }
        }
    }
    files.sort();
    let mut h = Sha256::new();
    for f in files {
        h.update(f.to_string_lossy().as_bytes());
        h.update(std::fs::read(&f).unwrap_or_default());
    }
    Box::leak(hex::encode(&h.finalize()[..5]).into_boxed_str())
}

/// A page or partial: a serializable struct that names its template.
pub trait View: serde::Serialize {
    const VIEW: &'static str;
}

/// Renders a template. Template errors come back as errors (a 500), never as half a page.
///
/// # Errors
/// When the template fails, such as by reading a field the struct doesn't have.
pub fn render<T: View>(t: &T) -> AppResult<Response> {
    let html = laravel::view::view(T::VIEW, t).render()?;
    Ok(Html(html.into_string()).into_response())
}

/// Was this request made by htmx (a partial update) rather than a plain navigation?
#[must_use]
pub fn is_htmx(headers: &HeaderMap) -> bool {
    headers.contains_key("hx-request") && !headers.contains_key("hx-boosted")
}

/// After a plain form post: back to where it came from (same-site only).
#[must_use]
pub fn back_to(path: Option<&str>) -> Response {
    Redirect::to(crate::domain::text::safe_next(path)).into_response()
}

/// A toast for htmx to show, alongside whatever else the response carries.
pub fn with_toast(mut res: Response, message: &str) -> Response {
    if let Ok(v) = serde_json::json!({ "toast": message }).to_string().parse() {
        res.headers_mut().insert("hx-trigger", v);
    }
    res
}
