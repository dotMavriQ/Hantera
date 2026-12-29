//! Signing in and out, forgotten passwords and invites, and the `Me` extractor that guards
//! every other page.
//!
//! * Sessions are Laravel's, server-side in the `sessions` table: signing out deletes the row,
//!   so a stolen cookie stops working everywhere at once. Every session also ends
//!   `HANTERA_SESSION_MAX_DAYS` after sign-in, however active.
//! * Writes need the session's CSRF token or a same-origin browser request (Laravel's
//!   `PreventRequestForgery`); writes from other sites are refused outright (`middleware`).
//! * Sign-in is throttled per address and per IP (in the cache table, so restarts don't reset
//!   it), and unknown addresses cost the same time as wrong passwords.
//! * Hantera 1 passwords (Argon2) verify once more at the next sign-in and are replaced by
//!   Laravel's bcrypt hash on the spot.

use axum::{
    extract::{FromRequestParts, Path, Query},
    http::{HeaderMap, Method, StatusCode, request::Parts},
    response::{IntoResponse, Redirect, Response},
    Form,
};
use chrono::Duration;
use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::rate_limit::{self, Limit};
use laravel::session::Session;
use laravel::time::ToSpan;
use serde::Deserialize;

use super::{render, AppState};
use crate::{
    domain::text::{encode, safe_next},
    http::middleware::ClientIp,
    models::User,
    repo::{auth as store, users},
    support::{AppError, AppResult},
};

/// Misses per address in 15 minutes before sign-in pauses for it.
const LOCK_AFTER: u32 = 8;
/// Misses per IP in 15 minutes, across addresses.
const IP_LOCK_AFTER: u32 = 30;
const RESET_VALID_MIN: i64 = 60;
pub const INVITE_VALID_DAYS: i64 = 7;
const RESETS_PER_HOUR: i64 = 3;
/// Set at sign-in: the session's absolute end counts from here.
const SIGNED_IN_AT: &str = "hantera.signed_in_at";

fn limit(max: u32) -> Limit {
    Limit::per(max, 15.minutes())
}

/// The current session, as the settings page and handlers see it.
#[derive(Clone, Debug)]
pub struct SessionInfo {
    /// A public handle for the session (a hash of its id: the id itself is the cookie).
    pub id: String,
    pub csrf_token: String,
    /// The session id itself: never sent to the browser in a page.
    pub raw_id: String,
}

/// A session's public handle.
#[must_use]
pub fn session_handle(session_id: &str) -> String {
    store::hash(session_id)[..16].to_string()
}

/// The signed-in person and their session. Any handler that takes `Me` is closed to
/// everyone else.
pub struct Me {
    pub user: User,
    pub session: SessionInfo,
}

/// The signed-in person, for the service worker's one request (`/push/renew`).
pub struct SessionOnly(pub Me);

impl<S: Send + Sync> FromRequestParts<S> for SessionOnly {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Response> {
        Me::from_request_parts(parts, state).await.map(Self)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Me {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Response> {
        let auth = Auth::<User>::from_request_parts(parts, state).await.map_err(IntoResponse::into_response)?;
        let session = Session::from_request_parts(parts, state).await.map_err(IntoResponse::into_response)?;
        let user = auth.user().await.map_err(IntoResponse::into_response)?;
        let Some(user) = user.filter(|u| !u.is_pending()) else {
            return Err(signed_out(parts));
        };
        let hantera = super::state().await.map_err(IntoResponse::into_response)?;
        let expired = session.get::<i64>(SIGNED_IN_AT).is_none_or(|at| {
            hantera.now().timestamp() - at > hantera.config.session_max_days * 86_400
        });
        if expired {
            auth.logout().await.map_err(IntoResponse::into_response)?;
            return Err(signed_out(parts));
        }
        Ok(Self {
            user,
            session: SessionInfo { id: session_handle(&session.id()), csrf_token: session.token(), raw_id: session.id() },
        })
    }
}

fn signed_out(parts: &Parts) -> Response {
    let here = parts.uri.path_and_query().map_or("/", |p| p.as_str());
    let to = if parts.method == Method::GET && here != "/" {
        format!("/login?next={}", encode(here))
    } else {
        "/login".into()
    };
    if parts.headers.contains_key("hx-request") {
        return (StatusCode::UNAUTHORIZED, [("hx-redirect", to)]).into_response();
    }
    if parts.method == Method::GET {
        return Redirect::to(&to).into_response();
    }
    (StatusCode::UNAUTHORIZED, "You've been signed out. Sign in again.").into_response()
}

// ── Pages ────────────────────────────────────────────────────────────────

impl super::View for LoginPage<'_> {
    const VIEW: &'static str = "auth.login";
}

#[derive(serde::Serialize)]
struct LoginPage<'a> {
    email: &'a str,
    next: &'a str,
    error: Option<&'a str>,
    notice: Option<&'a str>,
    v: &'static str,
}

impl super::View for ForgotPage<'_> {
    const VIEW: &'static str = "auth.forgot";
}

#[derive(serde::Serialize)]
struct ForgotPage<'a> {
    sent: bool,
    error: Option<&'a str>,
    v: &'static str,
}

impl super::View for ResetPage<'_> {
    const VIEW: &'static str = "auth.reset";
}

#[derive(serde::Serialize)]
struct ResetPage<'a> {
    token: &'a str,
    invite: bool,
    name: &'a str,
    email: &'a str,
    error: Option<&'a str>,
    valid: bool,
    min: usize,
    v: &'static str,
}

#[derive(Deserialize)]
pub struct LoginQuery {
    next: Option<String>,
    done: Option<String>,
}

#[laravel::auth::page(login)]
pub async fn login_form(state: AppState, auth: Auth<User>, Query(q): Query<LoginQuery>) -> AppResult<Response> {
    let next = safe_next(q.next.as_deref());
    if auth.check().await? {
        return Ok(Redirect::to(next).into_response());
    }
    let notice = match q.done.as_deref() {
        Some("reset") => Some("Password saved. Sign in with it."),
        Some("out") => Some("Signed out."),
        _ => None,
    };
    render(&LoginPage { email: "", next, error: None, notice, v: state.version })
}

#[derive(Deserialize)]
pub struct LoginForm {
    email: String,
    password: String,
    next: Option<String>,
}

pub async fn login(
    state: AppState,
    auth: Auth<User>,
    session: Session,
    headers: HeaderMap,
    ip: ClientIp,
    Form(f): Form<LoginForm>,
) -> AppResult<Response> {
    let now = state.now();
    let ip = ip.to_string();
    let email = f.email.trim().to_lowercase();
    let next = safe_next(f.next.as_deref()).to_string();
    let page = |status: StatusCode, error: &str| -> AppResult<Response> {
        let mut r = render(&LoginPage { email: &email, next: &next, error: Some(error), notice: None, v: state.version })?;
        *r.status_mut() = status;
        Ok(r)
    };

    let (by_email, by_ip) = (format!("login:email:{email}"), format!("login:ip:{ip}"));
    if rate_limit::check(&by_email, limit(LOCK_AFTER)).await?.is_err()
        || rate_limit::check(&by_ip, limit(IP_LOCK_AFTER)).await?.is_err()
    {
        store::audit(None, "login.throttled", &ip, &email, now).await?;
        return page(StatusCode::TOO_MANY_REQUESTS, "Too many tries. Wait 15 minutes, or reset your password.");
    }

    // A Hantera 1 password: check it the old way once, then store it the new way.
    if let Some(user) = users::by_email(&email).await?
        && let Some(hash) = user.password.as_ref().filter(|h| store::is_argon2(h.as_str()))
        && store::verify_argon2(&f.password, hash.as_str())
    {
        users::set_password(user.id, &laravel::hash::make(&f.password).await?, now).await?;
        store::audit(Some(user.id), "password.upgraded", &ip, "", now).await?;
    }

    // `validate` hashes something even for unknown addresses, so they take as long as wrong
    // passwords.
    let password = Password::from(f.password);
    let Some(user) = auth.validate(&email, &password).await?.filter(|u| !u.is_pending()) else {
        rate_limit::hit(&by_email, limit(LOCK_AFTER)).await?;
        rate_limit::hit(&by_ip, limit(IP_LOCK_AFTER)).await?;
        store::audit(None, "login.failed", &ip, &email, now).await?;
        return page(StatusCode::UNAUTHORIZED, "That email and password don't match.");
    };
    rate_limit::clear(&by_email).await?;
    auth.login(&user).await?;
    session.put(SIGNED_IN_AT, now.timestamp());
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("");
    store::audit(Some(user.id), "login", &ip, &device_name(ua), now).await?;
    Ok(Redirect::to(&next).into_response())
}

pub async fn logout(state: AppState, auth: Auth<User>, me: Me) -> AppResult<Response> {
    auth.logout().await?;
    store::audit(Some(me.user.id), "logout", "", "", state.now()).await?;
    Ok(Redirect::to("/login?done=out").into_response())
}

pub async fn forgot_form(state: AppState) -> AppResult<Response> {
    render(&ForgotPage {
        sent: false,
        error: None,
        v: state.version,
    })
}

#[derive(Deserialize)]
pub struct ForgotForm {
    email: String,
}

/// Always answers the same way, whether or not the address exists.
pub async fn forgot(
    state: AppState,
    addr: crate::http::middleware::ClientIp,
    Form(f): Form<ForgotForm>,
) -> AppResult<Response> {
    let now = state.now();
    let ip = addr.to_string();
    let email = f.email.trim().to_lowercase();
    let since = now - Duration::hours(1);
    let recent: i64 = laravel::db::query!(
        "SELECT COUNT(*) FROM audit_log WHERE event = 'reset.sent' AND detail = {email} AND at > {since}"
    )
    .scalar()
    .await?
    .unwrap_or(0);
    if recent < RESETS_PER_HOUR {
        if let Some(user) = users::by_email(&email)
            .await?
            .filter(|u| !u.is_pending())
        {
            let token = store::create_link(user.id,
                "reset",
                Duration::minutes(RESET_VALID_MIN),
                now,
            )
            .await?;
            let link = state.link(&format!("/reset/{token}"));
            let body = format!(
                "Hi {},\n\nSomeone (hopefully you) asked to reset your Hantera password. This link works for an hour, once:\n\n{link}\n\nIf it wasn't you, ignore this; nothing changes.\n",
                user.name
            );
            laravel::mail::to(user.email.as_str())
                .send(laravel::mail::Message::new().subject("Reset your Hantera password").text(body))
                .await?;
            store::audit(Some(user.id), "reset.sent", &ip, &email, now).await?;
        }
    }
    render(&ForgotPage {
        sent: true,
        error: None,
        v: state.version,
    })
}

pub async fn reset_form(
    state: AppState,
    Path(token): Path<String>,
) -> AppResult<Response> {
    let found = store::peek_link(&token, state.now()).await?;
    let user = match &found {
        Some((id, _)) => users::by_id(*id).await?,
        None => None,
    };
    let invite = found.as_ref().is_some_and(|(_, p)| p == "invite");
    let mut r = render(&ResetPage {
        token: &token,
        invite,
        name: user.as_ref().map_or("", |u| u.name.as_str()),
        email: user.as_ref().map_or("", |u| u.email.as_str()),
        error: None,
        valid: user.is_some(),
        min: store::MIN_PASSWORD,
        v: state.version,
    })?;
    // The token is in the URL: don't leak it to anything this page links to.
    r.headers_mut().insert(
        "referrer-policy",
        axum::http::HeaderValue::from_static("same-origin"),
    );
    Ok(r)
}

#[derive(Deserialize)]
pub struct ResetForm {
    password: String,
    confirm: String,
}

pub async fn reset(
    state: AppState,
    addr: crate::http::middleware::ClientIp,
    Path(token): Path<String>,
    Form(f): Form<ResetForm>,
) -> AppResult<Response> {
    let now = state.now();
    let ip = addr.to_string();
    let Some((user_id, purpose)) = store::peek_link(&token, now).await? else {
        return render(&ResetPage {
            token: &token,
            invite: false,
            name: "",
            email: "",
            error: None,
            valid: false,
            min: store::MIN_PASSWORD,
            v: state.version,
        });
    };
    let user = users::by_id(user_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let problem = if f.password != f.confirm {
        Some("The two passwords don't match.")
    } else {
        store::password_problem(&f.password, &user.email, &user.name)
    };
    if let Some(error) = problem {
        let mut r = render(&ResetPage {
            token: &token,
            invite: purpose == "invite",
            name: &user.name,
            email: &user.email,
            error: Some(error),
            valid: true,
            min: store::MIN_PASSWORD,
            v: state.version,
        })?;
        *r.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
        return Ok(r);
    }
    // Use the link up first: if two tabs race, only one gets to set the password.
    if store::consume_link(&token, now).await?.is_none() {
        return render(&ResetPage {
            token: &token,
            invite: false,
            name: "",
            email: "",
            error: None,
            valid: false,
            min: store::MIN_PASSWORD,
            v: state.version,
        });
    }
    users::set_password(user.id, &laravel::hash::make(&f.password).await?, now).await?;
    // A new password signs out every device, and ends every API token.
    store::end_sessions(user.id, None).await?;
    if crate::repo::api_tokens::revoke_all(user.id, now).await? > 0 {
        store::audit(Some(user.id), "tokens.revoked", &ip, "", now).await?;
    }
    store::audit(Some(user.id),
        if purpose == "invite" {
            "invite.accepted"
        } else {
            "password.reset"
        },
        &ip,
        "",
        now,
    )
    .await?;
    Ok(Redirect::to("/login?done=reset").into_response())
}

/// "Firefox on Linux", from a user agent, for the device list and the account log.
#[must_use]
pub fn device_name(ua: &str) -> String {
    let browser = if ua.contains("Firefox/") {
        "Firefox"
    } else if ua.contains("Edg/") {
        "Edge"
    } else if ua.contains("Chrome/") {
        "Chrome"
    } else if ua.contains("Safari/") {
        "Safari"
    } else {
        "A browser"
    };
    let os = if ua.contains("iPhone") || ua.contains("iPad") {
        "iOS"
    } else if ua.contains("Android") {
        "Android"
    } else if ua.contains("Mac OS X") {
        "macOS"
    } else if ua.contains("Windows") {
        "Windows"
    } else if ua.contains("Linux") {
        "Linux"
    } else {
        "an unknown system"
    };
    format!("{browser} on {os}")
}

#[cfg(test)]
mod tests {
    use super::device_name;

    #[test]
    fn names_devices() {
        assert_eq!(
            device_name("Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0"),
            "Firefox on Linux"
        );
        assert_eq!(
            device_name("Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Mobile Safari/537.36"),
            "Chrome on Android"
        );
        assert_eq!(device_name("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Version/18.0 Mobile/15E148 Safari/604.1"), "Safari on iOS");
    }
}
