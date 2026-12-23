//! The installable app: manifest, service worker, offline page, and push subscriptions.

use axum::{
    extract::Path,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Json,
};
use serde::Deserialize;

use super::{
    auth::{Me, SessionOnly},
    render, with_toast, AppState,
};
use crate::{
    support::{AppError, AppResult},
    push::{Message, Urgency},
    repo::{auth as audit_store, push},
};

const SW: &str = include_str!("../../../assets/sw.js");
const MANIFEST: &str = include_str!("../../../assets/manifest.webmanifest");

/// Served from the root so it controls the whole site. Never cached by the browser: an
/// update must be noticed on the next visit.
pub async fn service_worker(state: AppState) -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/javascript; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            (
                header::HeaderName::from_static("service-worker-allowed"),
                HeaderValue::from_static("/"),
            ),
        ],
        SW.replace("__VERSION__", state.version),
    )
        .into_response()
}

pub async fn manifest() -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/manifest+json"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=3600"),
            ),
        ],
        MANIFEST,
    )
        .into_response()
}

impl super::View for Offline {
    const VIEW: &'static str = "offline";
}

#[derive(serde::Serialize)]
struct Offline {
    v: &'static str,
}

pub async fn offline(state: AppState) -> AppResult<Response> {
    let mut r = render(&Offline { v: state.version })?;
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(r)
}

/// The VAPID public key, for `pushManager.subscribe`.
pub async fn push_key(state: AppState, _me: Me) -> Response {
    (
        [(header::CONTENT_TYPE, "text/plain")],
        state.pusher.vapid.public.clone(),
    )
        .into_response()
}

fn user_agent(headers: &HeaderMap) -> &str {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

pub async fn subscribe(
    state: AppState,
    me: Me,
    headers: HeaderMap,
    Json(sub): Json<push::SubscriptionJson>,
) -> AppResult<Response> {
    push::save(me.user.id,
        &sub,
        user_agent(&headers),
        state.now(),
    )
    .await?;
    audit_store::audit(Some(me.user.id),
        "push.subscribed",
        "",
        &super::auth::device_name(user_agent(&headers)),
        state.now(),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct Unsubscribe {
    endpoint: String,
}

pub async fn unsubscribe(
    state: AppState,
    me: Me,
    Json(u): Json<Unsubscribe>,
) -> AppResult<Response> {
    push::remove(me.user.id, &u.endpoint).await?;
    audit_store::audit(Some(me.user.id),
        "push.unsubscribed",
        "",
        "",
        state.now(),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct Renew {
    old_endpoint: Option<String>,
    subscription: push::SubscriptionJson,
}

/// From the service worker when the push service rotates a subscription. There's no CSRF
/// token there, so the request has to name an endpoint this person already had: a forged
/// cross-site request can't know one.
pub async fn renew(
    state: AppState,
    SessionOnly(me): SessionOnly,
    headers: HeaderMap,
    Json(r): Json<Renew>,
) -> AppResult<Response> {
    let Some(old) = r.old_endpoint else {
        return Err(AppError::Forbidden("That isn't one of your devices.").into());
    };
    let known = push::of_user(me.user.id)
        .await?
        .into_iter()
        .any(|s| s.endpoint == old);
    if !known {
        return Err(AppError::Forbidden("That isn't one of your devices.").into());
    }
    push::remove(me.user.id, &old).await?;
    push::save(me.user.id,
        &r.subscription,
        user_agent(&headers),
        state.now(),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn test_push(state: AppState, me: Me) -> AppResult<Response> {
    let msg = Message {
        title: "Hantera".into(),
        body: "Notifications work on this device. 🎉".into(),
        url: "/settings#notifications".into(),
        tag: "test".into(),
        actions: vec![],
        id: None,
        urgency: Urgency::High,
        ttl: 60,
    };
    let out = state
        .pusher
        .send_to_user(me.user.id, &msg)
        .await?;
    let text = match out.status() {
        "sent" => format!(
            "Sent to {} device{}.",
            out.devices,
            if out.devices == 1 { "" } else { "s" }
        ),
        "partial" => format!(
            "Sent to {} of {} devices. See the list for the rest.",
            out.delivered, out.devices
        ),
        "no_devices" => "No device has notifications on yet.".to_string(),
        _ => "Couldn't reach any device. See the list for why.".to_string(),
    };
    Ok(with_toast(StatusCode::NO_CONTENT.into_response(), &text))
}

pub async fn remove_device(
    _state: AppState,
    me: Me,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    push::remove_by_id(me.user.id, id).await?;
    Ok(Redirect::to("/settings?done=device#notifications").into_response())
}
