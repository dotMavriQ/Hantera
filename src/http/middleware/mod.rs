//! What every request passes through, besides Laravel's own session, cookie and CSRF layers:
//! security headers and a strict CSP, a refusal of cross-site writes, the client's address,
//! and per-address rate limits.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::{HeaderValue, Method, header, request::Parts};
use axum::response::IntoResponse;
use laravel::http::{Next, Request, Response, middleware};
use tokio::sync::Mutex;

use crate::support::AppError;

/// No inline scripts, no eval, nothing from other origins. Inline `style` attributes are
/// allowed (emoji tints and bar widths are set that way); `<style>` elements are not.
pub const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; \
img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; manifest-src 'self'; worker-src 'self'; \
object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

#[middleware]
pub async fn security_headers(request: Request, next: Next) -> Response {
    let is_static = is_static(request.path());
    let mut response = next.run(request).await.into_response();
    let headers = response.headers_mut();
    let cached = headers.contains_key(header::CACHE_CONTROL);
    let mut set = |name: &'static str, value: &'static str| {
        headers.insert(name, HeaderValue::from_static(value));
    };
    set("content-security-policy", CSP);
    set("x-content-type-options", "nosniff");
    set("x-frame-options", "DENY");
    set("referrer-policy", "strict-origin-when-cross-origin");
    set("cross-origin-opener-policy", "same-origin");
    set("cross-origin-resource-policy", "same-origin");
    set("permissions-policy", "camera=(), microphone=(), geolocation=(), payment=(), usb=(), interest-cohort=()");
    if laravel::config().app.url.as_str().starts_with("https://") {
        set("strict-transport-security", "max-age=31536000; includeSubDomains");
    }
    if !is_static && !cached {
        // Pages hold personal data: never in shared caches, always revalidated.
        set("cache-control", "private, no-cache");
    }
    Response::new(response)
}

fn is_static(path: &str) -> bool {
    path.starts_with("/static/")
}

/// Writes from another site are refused outright, token or not. Laravel's CSRF check
/// (`PreventRequestForgery`) then wants the session's token from anything a browser didn't
/// mark as same-origin.
#[middleware]
pub async fn refuse_cross_site(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    if matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(request).await;
    }
    let refused = if let Some(site) = request.header("sec-fetch-site") {
        !matches!(site, "same-origin" | "none")
    } else {
        request.header(header::ORIGIN).is_some_and(|origin| {
            let host = request.header(header::HOST).unwrap_or("");
            let origin_host = origin.split_once("://").map_or(origin, |(_, rest)| rest);
            origin_host != host && origin != laravel::config().app.url.as_str().trim_end_matches('/')
        })
    };
    if refused {
        return Response::new((axum::http::StatusCode::FORBIDDEN, "Forms on Hantera can only be sent from Hantera."));
    }
    next.run(request).await
}

/// The client's address, as Laravel sees it (behind a trusted proxy: the address it reports).
#[derive(Clone, Copy, Debug)]
pub struct ClientIp(pub IpAddr);

impl std::fmt::Display for ClientIp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(parts.extensions.get::<Self>().copied().unwrap_or(Self(IpAddr::from([0, 0, 0, 0]))))
    }
}

/// Fixed-window counters per address: one budget for everything, a smaller one for writes.
/// Over budget, the answer is a 429 with the wait, before any handler runs.
#[middleware]
pub async fn client_ip_and_rate_limit(
    limiter: laravel::container::Inject<Limiter>,
    request: Request,
    next: Next,
) -> Response {
    let ip = request.ip();
    let write = !matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !is_static(request.path())
        && let Err(wait) = limiter.hit(ip, write).await
    {
        return Response::new(laravel::Error::from(AppError::TooMany(wait)));
    }
    let mut http = request.into_http();
    http.extensions_mut().insert(ClientIp(ip));
    next.run(Request::from_http(http)).await
}

#[derive(Default)]
pub struct Limiter {
    inner: Mutex<HashMap<(IpAddr, bool), (Instant, u32)>>,
}

const WINDOW: Duration = Duration::from_secs(60);
const READS_PER_MINUTE: u32 = 600;
const WRITES_PER_MINUTE: u32 = 120;

impl Limiter {
    /// `Err(seconds to wait)` when over budget.
    pub async fn hit(&self, ip: IpAddr, write: bool) -> Result<(), u64> {
        let mut map = self.inner.lock().await;
        let now = Instant::now();
        if map.len() > 10_000 {
            map.retain(|_, (start, _)| now.duration_since(*start) < WINDOW);
        }
        let entry = map.entry((ip, write)).or_insert((now, 0));
        if now.duration_since(entry.0) >= WINDOW {
            *entry = (now, 0);
        }
        entry.1 += 1;
        let cap = if write { WRITES_PER_MINUTE } else { READS_PER_MINUTE };
        if entry.1 > cap {
            Err(WINDOW.saturating_sub(now.duration_since(entry.0)).as_secs().max(1))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn limiter_counts_per_ip() {
        let l = Limiter::default();
        let ip = IpAddr::from([10, 0, 0, 1]);
        for _ in 0..WRITES_PER_MINUTE {
            assert!(l.hit(ip, true).await.is_ok());
        }
        assert!(l.hit(ip, true).await.is_err());
        assert!(l.hit(IpAddr::from([10, 0, 0, 2]), true).await.is_ok());
        assert!(l.hit(ip, false).await.is_ok(), "reads have their own budget");
    }
}
