//! You: your photo, your settings (notifications, devices, password, time zone, account
//! log) and your data, exported.

use axum::{
    extract::{Multipart, Path, Query},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Form,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{
    auth::{device_name, Me},
    render, AppState,
};
use crate::{
    support::{AppError, AppResult},
    repo::{api_tokens, auth as store, push, users},
    views::{Member, Shell},
};

const PHOTO_MAX_MB: usize = 5;
const PHOTO_SIZE: u32 = 256;

fn when(at: impl Into<DateTime<Utc>>, tz: chrono_tz::Tz) -> String {
    let at: DateTime<Utc> = at.into();
    at.with_timezone(&tz).format("%-d %b %Y, %H:%M").to_string()
}

// ── Photo ────────────────────────────────────────────────────────────────

impl super::View for PhotoSheet {
    const VIEW: &'static str = "team._photo_sheet";
}

#[derive(serde::Serialize)]
struct PhotoSheet {
    me: Member,
    error: Option<String>,
    max_mb: usize,
}

impl super::View for YouSheet {
    const VIEW: &'static str = "team._you_sheet";
}

#[derive(serde::Serialize)]
struct YouSheet {
    me: Member,
    csrf: String,
    reminders: &'static str,
}

/// Tapping your own face: who you are, your photo, settings, signing out.
pub async fn you_sheet(me: Me) -> AppResult<Response> {
    let prefs = crate::repo::push::prefs(me.user.id).await?;
    render(&YouSheet {
        me: Member::from(&me.user),
        csrf: me.session.csrf_token.clone(),
        reminders: match prefs.nudges.as_str() {
            "off" => "Off",
            "normal" => "Normal",
            "firm" => "Firm",
            _ => "Gentle",
        },
    })
}

pub async fn photo_sheet(me: Me) -> AppResult<Response> {
    render(&PhotoSheet {
        me: Member::from(&me.user),
        error: None,
        max_mb: PHOTO_MAX_MB,
    })
}

/// Square, centred, 256 px, lossless WebP. Anything that doesn't decode as an image is refused.
fn square_webp(bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "That file couldn't be read.")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8000);
    limits.max_image_height = Some(8000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    if !matches!(
        reader.format(),
        Some(
            image::ImageFormat::Jpeg
                | image::ImageFormat::Png
                | image::ImageFormat::WebP
                | image::ImageFormat::Gif
        )
    ) {
        return Err("That isn't a JPEG, PNG, WebP or GIF.");
    }
    let img = reader
        .decode()
        .map_err(|_| "That image couldn't be opened. Try another one.")?;
    let side = img.width().min(img.height());
    let img = img
        .crop_imm(
            (img.width() - side) / 2,
            (img.height() - side) / 2,
            side,
            side,
        )
        .resize_exact(
            PHOTO_SIZE,
            PHOTO_SIZE,
            image::imageops::FilterType::Lanczos3,
        )
        .to_rgba8();
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out)
        .encode(
            &img,
            PHOTO_SIZE,
            PHOTO_SIZE,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|_| "That image couldn't be saved.")?;
    Ok(out)
}

pub async fn upload_photo(
    state: AppState,
    me: Me,
    mut form: Multipart,
) -> AppResult<Response> {
    let mut bytes = None;
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|_| AppError::invalid("The upload was cut off."))?
    {
        if field.name() == Some("photo") {
            bytes = Some(
                field
                    .bytes()
                    .await
                    .map_err(|_| AppError::invalid("The upload was cut off."))?,
            );
        }
    }
    let error = match bytes {
        None => Some("Choose a photo first.".to_string()),
        Some(b) if b.len() > PHOTO_MAX_MB * 1024 * 1024 => {
            Some(format!("That's over {PHOTO_MAX_MB} MB."))
        }
        Some(b) => match tokio::task::spawn_blocking(move || square_webp(&b))
            .await
            ?
        {
            Ok(webp) => {
                users::set_avatar(me.user.id, Some(webp.clone()), state.now()).await?;
                // The photo shows in several places: reload, so they all agree.
                return Ok((StatusCode::OK, [("hx-refresh", "true")]).into_response());
            }
            Err(e) => Some(e.to_string()),
        },
    };
    render(&PhotoSheet {
        me: Member::from(&me.user),
        error,
        max_mb: PHOTO_MAX_MB,
    })
}

pub async fn remove_photo(state: AppState, me: Me) -> AppResult<Response> {
    users::set_avatar(me.user.id, None, state.now()).await?;
    Ok((StatusCode::OK, [("hx-refresh", "true")]).into_response())
}

/// Photos are for the team only, so they need a session too. The URL carries a version,
/// so they can be cached for good.
pub async fn avatar(
    _state: AppState,
    _me: Me,
    Path(pid): Path<String>,
) -> AppResult<Response> {
    let bytes = users::avatar(&pid)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("image/webp")),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=31536000, immutable"),
            ),
        ],
        bytes,
    )
        .into_response())
}

// ── Settings ─────────────────────────────────────────────────────────────

#[derive(serde::Serialize)]
pub struct DeviceRow {
    pub id: i64,
    pub name: String,
    pub status: String,
    pub healthy: bool,
}

#[derive(serde::Serialize)]
pub struct SessionRow {
    pub id: String,
    pub name: String,
    pub last_seen: String,
    pub ip: String,
    pub current: bool,
}

#[derive(serde::Serialize)]
pub struct AuditRow {
    pub what: &'static str,
    pub detail: String,
    pub when: String,
}

#[derive(serde::Serialize)]
pub struct SentRow {
    pub title: String,
    pub when: String,
    pub outcome: String,
}

impl super::View for SettingsPage {
    const VIEW: &'static str = "settings.index";
}

#[derive(serde::Serialize)]
struct SettingsPage {
    shell: Shell,
    notice: Option<&'static str>,
    error: Option<&'static str>,
    devices: Vec<DeviceRow>,
    prefs: push::Prefs,
    sent: Vec<SentRow>,
    zones: Vec<&'static str>,
    timezone: String,
    sessions: Vec<SessionRow>,
    email: String,
    min: usize,
    audit: Vec<AuditRow>,
    tokens: Vec<TokenRow>,
    /// A token just made: shown this once, never again.
    fresh_token: Option<String>,
    api_url: String,
}

#[derive(serde::Serialize)]
pub struct TokenRow {
    pub id: i64,
    pub name: String,
    pub hint: String,
    pub made: String,
    pub used: String,
}

fn event_label(event: &str) -> &'static str {
    match event {
        "login" => "Signed in",
        "logout" => "Signed out",
        "login.failed" => "Wrong password",
        "login.throttled" => "Sign-in paused after too many tries",
        "reset.sent" => "Password reset link sent",
        "password.reset" => "Password reset",
        "password.changed" => "Password changed",
        "invite.accepted" => "Joined",
        "session.ended" => "Signed out a device",
        "sessions.ended" => "Signed out all other devices",
        "push.subscribed" => "Notifications turned on",
        "push.unsubscribed" => "Notifications turned off",
        "timezone" => "Time zone changed",
        "token.created" => "API token made",
        "token.revoked" => "API token revoked",
        "tokens.revoked" => "API tokens revoked by the new password",
        _ => "Account change",
    }
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct SettingsQuery {
    done: Option<String>,
    error: Option<String>,
}

pub async fn settings(
    state: AppState,
    me: Me,
    Query(q): Query<SettingsQuery>,
) -> AppResult<Response> {
    settings_page(&state, &me, &q, None).await
}

async fn settings_page(
    state: &AppState,
    me: &Me,
    q: &SettingsQuery,
    fresh_token: Option<String>,
) -> AppResult<Response> {
    let tz = me.user.tz();
    let day = state.clock.today(tz);
    let devices = push::of_user(me.user.id)
        .await?
        .into_iter()
        .map(|s| DeviceRow {
            id: s.id,
            name: device_name(&s.user_agent),
            healthy: s.failures == 0,
            status: match (&s.last_error, s.last_success_at) {
                (Some(e), _) if s.failures > 0 => {
                    format!("Last try failed ({e}). Retired after 5 in a row.")
                }
                (_, Some(at)) => format!("Last delivered {}", when(at, tz)),
                _ => format!("Added {}", when(s.created_at, tz)),
            },
        })
        .collect();
    let sent = push::recent(me.user.id, 15)
        .await?
        .into_iter()
        .map(|s| SentRow {
            title: s.title,
            when: when(s.created_at, tz),
            outcome: match s.status.as_str() {
                "sent" => format!(
                    "Delivered to {} device{}",
                    s.delivered,
                    if s.delivered == 1 { "" } else { "s" }
                ),
                "partial" => format!(
                    "Delivered to {} device{}, some failed",
                    s.delivered,
                    if s.delivered == 1 { "" } else { "s" }
                ),
                "failed" => "Couldn't be delivered".into(),
                "no_devices" => "No device had notifications on".into(),
                "quiet" => "Held back: quiet hours".into(),
                _ => "Sending…".into(),
            },
        })
        .collect();
    let sessions = store::sessions_of(me.user.id)
        .await?
        .into_iter()
        .map(|s| SessionRow {
            id: crate::http::handlers::auth::session_handle(&s.id),
            name: device_name(s.user_agent.as_deref().unwrap_or("")),
            last_seen: when(s.last_seen(), tz),
            ip: s.ip_address.clone().unwrap_or_default(),
            current: s.id == me.session.raw_id,
        })
        .collect();
    let audit = store::audit_of(me.user.id, 30)
        .await?
        .into_iter()
        .map(|a| AuditRow {
            what: event_label(&a.event),
            detail: [
                a.detail,
                if a.ip.is_empty() {
                    String::new()
                } else {
                    format!("from {}", a.ip)
                },
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
            when: when(a.at, tz),
        })
        .collect();
    let notice = match q.done.as_deref() {
        Some("password") => Some("Password changed. Your other devices are signed out."),
        Some("timezone") => Some("Time zone saved."),
        Some("notifications") => Some("Notification settings saved."),
        Some("sessions") => Some("Signed out."),
        Some("device") => Some("That device won't get notifications any more."),
        Some("token") => Some("Token revoked. Anything using it is locked out now."),
        _ => None,
    };
    let error = match q.error.as_deref() {
        Some("current") => Some("Your current password wasn't right."),
        Some("match") => Some("The two new passwords don't match."),
        Some("weak") => {
            Some("Choose a longer password: at least 10 characters, not your name or email.")
        }
        _ => None,
    };
    render(&SettingsPage {
        shell: Shell::new(&me.user, "Settings", &me.session.csrf_token, state.version, day),
        notice,
        error,
        devices,
        prefs: push::prefs(me.user.id).await?,
        sent,
        zones: chrono_tz::TZ_VARIANTS
            .iter()
            .map(|z| z.name())
            .filter(|n| n.contains('/') && !n.starts_with("Etc/"))
            .collect(),
        timezone: me.user.timezone.clone(),
        sessions,
        email: me.user.email.clone(),
        min: store::MIN_PASSWORD,
        audit,
        tokens: api_tokens::of_user(me.user.id)
            .await?
            .into_iter()
            .map(|t| TokenRow {
                id: t.id,
                name: t.name,
                hint: t.hint,
                made: when(t.created_at, tz),
                used: t.last_used_at.map_or_else(|| "never".into(), |at| when(at, tz)),
            })
            .collect(),
        fresh_token,
        api_url: state.link("/api/v1"),
    })
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct TokenForm {
    name: String,
}

/// Makes a token and shows it once, on the settings page itself: it isn't stored anywhere it
/// could be shown again.
pub async fn create_token(
    state: AppState,
    me: Me,
    addr: crate::http::middleware::ClientIp,
    Form(f): Form<TokenForm>,
) -> AppResult<Response> {
    let now = state.now();
    let (token, plain) = api_tokens::create(me.user.id, &f.name, now).await?;
    store::audit(Some(me.user.id), "token.created", &addr.to_string(), &token.name, now).await?;
    let q = SettingsQuery { done: None, error: None };
    settings_page(&state, &me, &q, Some(plain)).await
}

pub async fn revoke_token(
    state: AppState,
    me: Me,
    addr: crate::http::middleware::ClientIp,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    let now = state.now();
    let name = api_tokens::revoke(me.user.id, id, now).await?;
    store::audit(Some(me.user.id), "token.revoked", &addr.to_string(), &name, now).await?;
    Ok(Redirect::to("/settings?done=token#api").into_response())
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct PasswordForm {
    current: String,
    password: String,
    confirm: String,
}

pub async fn change_password(
    state: AppState,
    me: Me,
    auth: laravel::auth::Auth<crate::models::User>,
    Form(f): Form<PasswordForm>,
) -> AppResult<Response> {
    let now = state.now();
    let ok = match me.user.password.as_ref() {
        Some(hash) => laravel::hash::check(&f.current, hash.as_str()).await,
        None => false,
    };
    if !ok {
        store::audit(Some(me.user.id),
            "login.failed",
            "",
            "wrong current password in settings",
            now,
        )
        .await?;
        return Ok(Redirect::to("/settings?error=current#password").into_response());
    }
    if f.password != f.confirm {
        return Ok(Redirect::to("/settings?error=match").into_response());
    }
    if store::password_problem(&f.password, &me.user.email, &me.user.name).is_some() {
        return Ok(Redirect::to("/settings?error=weak").into_response());
    }
    // A new hash signs every other device out (Laravel checks each session's fingerprint of
    // it); their rows go too.
    auth.update_password(&laravel::hash::Password::from(f.password.clone())).await?;
    store::end_sessions(me.user.id, Some(&me.session.raw_id)).await?;
    store::audit(Some(me.user.id), "password.changed", "", "", now).await?;
    // Tokens are keys to the account too: a new password ends them.
    if api_tokens::revoke_all(me.user.id, now).await? > 0 {
        store::audit(Some(me.user.id), "tokens.revoked", "", "", now).await?;
    }
    Ok(Redirect::to("/settings?done=password").into_response())
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct TimezoneForm {
    timezone: String,
}

pub async fn set_timezone(
    state: AppState,
    me: Me,
    Form(f): Form<TimezoneForm>,
) -> AppResult<Response> {
    let tz: chrono_tz::Tz = f
        .timezone
        .parse()
        .map_err(|_| AppError::invalid("Unknown time zone."))?;
    users::set_timezone(me.user.id, tz.name(), state.now()).await?;
    store::audit(Some(me.user.id),
        "timezone",
        "",
        tz.name(),
        state.now(),
    )
    .await?;
    Ok(Redirect::to("/settings?done=timezone").into_response())
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct ThemeForm {
    theme: String,
}

/// Light, dark, or whatever each device prefers. Saved on the account, so every device matches.
pub async fn set_theme(
    state: AppState,
    me: Me,
    Form(f): Form<ThemeForm>,
) -> AppResult<Response> {
    if !matches!(f.theme.as_str(), "auto" | "light" | "dark") {
        return Err(AppError::invalid("Unknown theme.").into());
    }
    users::set_theme(me.user.id, &f.theme, state.now()).await?;
    Ok(Redirect::to("/settings").into_response())
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct NotificationForm {
    morning: Option<String>,
    morning_hour: i64,
    evening: Option<String>,
    evening_hour: i64,
    tasks_due: Option<String>,
    team_activity: Option<String>,
    list_activity: Option<String>,
    weekly_recap: Option<String>,
    quiet_start: i64,
    quiet_end: i64,
    #[serde(default)]
    nudges: Option<String>,
}

pub async fn save_notifications(
    _state: AppState,
    me: Me,
    Form(f): Form<NotificationForm>,
) -> AppResult<Response> {
    let p = push::Prefs {
        morning: f.morning.is_some(),
        morning_hour: f.morning_hour.clamp(0, 23),
        evening: f.evening.is_some(),
        evening_hour: f.evening_hour.clamp(0, 23),
        tasks_due: f.tasks_due.is_some(),
        team_activity: f.team_activity.is_some(),
        list_activity: f.list_activity.is_some(),
        weekly_recap: f.weekly_recap.is_some(),
        quiet_start: f.quiet_start.clamp(0, 23),
        quiet_end: f.quiet_end.clamp(0, 23),
        nudges: match f.nudges.as_deref() {
            Some(n @ ("off" | "gentle" | "normal" | "firm")) => n.to_string(),
            _ => "gentle".to_string(),
        },
    };
    push::save_prefs(me.user.id, &p).await?;
    Ok(Redirect::to("/settings?done=notifications#notifications").into_response())
}

pub async fn end_session(
    state: AppState,
    me: Me,
    Path(id): Path<String>,
) -> AppResult<Response> {
    if id == me.session.id {
        return Err(AppError::invalid("Use Sign out for this device.").into());
    }
    if store::end_session(me.user.id, &id).await? {
        store::audit(Some(me.user.id),
            "session.ended",
            "",
            "",
            state.now(),
        )
        .await?;
    }
    Ok(Redirect::to("/settings?done=sessions").into_response())
}

pub async fn end_other_sessions(state: AppState, me: Me) -> AppResult<Response> {
    store::end_sessions(me.user.id, Some(&me.session.raw_id)).await?;
    store::audit(Some(me.user.id),
        "sessions.ended",
        "",
        "",
        state.now(),
    )
    .await?;
    Ok(Redirect::to("/settings?done=sessions").into_response())
}

// ── Export ───────────────────────────────────────────────────────────────

async fn json_rows(query: laravel::db::Query<'_>) -> AppResult<serde_json::Value> {
    let raw: String = query.scalar().await?.unwrap_or_else(|| "[]".into());
    Ok(serde_json::from_str(&raw)?)
}

/// Everything this person can see, as one JSON file.
pub async fn export_json(state: AppState, me: Me) -> AppResult<Response> {
    let id = me.user.id;
    let cards = json_rows(laravel::db::query!(
        "SELECT COALESCE(json_group_array(json_object('id', c.id, 'owner', u.name, 'kind', c.kind, 'title', c.title, \
         'notes', c.notes, 'difficulty', c.difficulty, 'shared', json(CASE c.shared WHEN 1 THEN 'true' ELSE 'false' END), \
         'recurrence', json(c.recurrence), 'start_on', c.start_on, 'due_on', c.due_on, 'daily_cap', c.daily_cap, \
         'per_day', c.per_day, 'parts', c.parts, 'at_time', c.at_time, \
         'emoji', c.emoji, 'emoji_hue', c.emoji_hue, 'archived_at', c.archived_at, 'created_at', c.created_at, \
         'subtasks', (SELECT json_group_array(json_object('title', s.title, 'done', s.done)) FROM subtasks s WHERE s.card_id = c.id))), '[]') \
         FROM cards c JOIN users u ON u.id = c.user_id WHERE c.deleted_at IS NULL AND (c.user_id = {id} OR c.shared = 1)"
    ))
    .await?;
    let completions = json_rows(laravel::db::query!(
        "SELECT COALESCE(json_group_array(json_object('card_id', x.card_id, 'done_task_id', x.done_task_id, 'by', u.name, \
         'day', x.day, 'count', x.count, 'points', x.points, 'at', x.created_at)), '[]') \
         FROM completions x JOIN users u ON u.id = x.user_id \
         LEFT JOIN cards c ON c.id = x.card_id LEFT JOIN done_tasks d ON d.id = x.done_task_id \
         WHERE x.user_id = {id} OR c.shared = 1 OR c.user_id = {id} OR d.shared = 1 OR d.user_id = {id}"
    ))
    .await?;
    let done_tasks = json_rows(laravel::db::query!(
        "SELECT COALESCE(json_group_array(json_object('id', id, 'title', title, 'notes', notes, 'difficulty', difficulty, \
         'due_on', due_on, 'done_on', done_on, 'subtasks', json(subtasks))), '[]') FROM done_tasks WHERE user_id = {id} OR shared = 1"
    ))
    .await?;
    let lists = json_rows(laravel::db::query!(
        "SELECT COALESCE(json_group_array(json_object('id', l.id, 'title', l.title, 'kind', l.kind, 'emoji', l.emoji, \
         'items', (SELECT json_group_array(json_object('title', i.title, 'quantity', i.quantity, 'note', i.note, 'link', i.link, \
         'state', i.state)) FROM list_items i WHERE i.list_id = l.id))), '[]') \
         FROM lists l WHERE l.deleted_at IS NULL AND (l.user_id = {id} OR l.shared = 1)"
    ))
    .await?;
    let body = serde_json::json!({
        "format": "hantera-export",
        "version": 2,
        "exported_at": state.now(),
        "me": { "name": me.user.name, "email": me.user.email, "timezone": me.user.timezone },
        "cards": cards,
        "completions": completions,
        "done_tasks": done_tasks,
        "lists": lists,
    });
    let file = format!(
        "attachment; filename=\"hantera-{}.json\"",
        state.clock.today(me.user.tz())
    );
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_str(&file)?,
            ),
        ],
        serde_json::to_vec_pretty(&body)?,
    )
        .into_response())
}

/// Every completion this person can see, one row each.
pub async fn export_csv(state: AppState, me: Me) -> AppResult<Response> {
    let id = me.user.id;
    let rows: Vec<(String, String, String, String, i64, i64)> = laravel::db::query!(
        "SELECT x.day, u.name, COALESCE(c.kind, 'task'), COALESCE(c.title, d.title, ''), x.count, x.points \
         FROM completions x JOIN users u ON u.id = x.user_id \
         LEFT JOIN cards c ON c.id = x.card_id LEFT JOIN done_tasks d ON d.id = x.done_task_id \
         WHERE x.user_id = {id} OR c.shared = 1 OR c.user_id = {id} OR d.shared = 1 OR d.user_id = {id} ORDER BY x.day, x.id"
    )
    .select_as()
    .await?;
    // Quote every field; a leading = + - @ is neutralised so spreadsheets don't run it.
    let cell = |s: &str| {
        let s = if s.starts_with(['=', '+', '-', '@']) {
            format!("'{s}")
        } else {
            s.to_string()
        };
        format!("\"{}\"", s.replace('"', "\"\""))
    };
    let mut out = String::from("day,who,kind,card,count,points\n");
    for (day, who, kind, title, count, points) in rows {
        out.push_str(&format!(
            "{},{},{},{},{count},{points}\n",
            cell(&day),
            cell(&who),
            cell(&kind),
            cell(&title)
        ));
    }
    let file = format!(
        "attachment; filename=\"hantera-{}.csv\"",
        state.clock.today(me.user.tz())
    );
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/csv; charset=utf-8"),
            ),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_str(&file)?,
            ),
        ],
        out,
    )
        .into_response())
}
