//! Through the router, no browser: sign-in, sessions, CSRF, privacy and notifications.
//! Each test has its own application, database copy, clock and push capture.

use app::domain::Kind;
use app::http::handlers::{Hantera, state};
use app::push::{Message, Transport, scheduler};
use app::repo::{cards, push as store, users};
use app::support::At;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::NaiveDate;
use laravel::db;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

const PASSWORD: &str = "tram 28 to Graça";

fn at(time: &str) -> laravel::time::Timestamp {
    time.parse().expect("a time")
}

async fn hantera() -> laravel::container::Inject<Hantera> {
    state().await.expect("state")
}

async fn person(email: &str, name: &str) -> app::models::User {
    let now = hantera().await.now();
    let user = users::create(email, name, "aqua", now).await.expect("user");
    let hash = laravel::hash::make(PASSWORD).await.expect("hash");
    users::set_password(user.id, &hash, now).await.expect("password");
    user
}

/// Signs in like a browser; the response carries the session cookie.
async fn sign_in(app: &Application, email: &str) -> TestResponse {
    let res = app.post("/login").form([("email", email), ("password", PASSWORD)]).await;
    res.assert_redirect_to("/");
    res
}

/// The session's CSRF token, as the page hands it to htmx.
async fn csrf(app: &Application, session: &TestResponse) -> String {
    let page = app.get("/").with_cookies_from(session).await;
    page.assert_ok();
    let html = page.text();
    html.split(r#"name="csrf-token" content=""#).nth(1).and_then(|s| s.split('"').next()).expect("csrf meta").to_owned()
}

/// A browser subscription with a real P-256 point (the curve's generator) and a 16-byte secret.
fn subscription(endpoint: &str) -> store::SubscriptionJson {
    let g = hex::decode(
        "046B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C2964FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5",
    )
    .expect("hex");
    serde_json::from_value(serde_json::json!({
        "endpoint": endpoint,
        "keys": { "p256dh": URL_SAFE_NO_PAD.encode(g), "auth": URL_SAFE_NO_PAD.encode([7u8; 16]) }
    }))
    .expect("subscription")
}

async fn today(user: &app::models::User) -> NaiveDate {
    hantera().await.clock.today(user.tz())
}

async fn daily_routine(owner: i64, title: &str, today: NaiveDate) -> cards::Card {
    let f = cards::CardForm {
        kind: "routine".into(),
        title: title.into(),
        repeat: Some("daily".into()),
        ..Default::default()
    };
    let fields = f.fields(Kind::Routine, today).expect("fields");
    cards::create(owner, Kind::Routine, false, &fields, None, hantera().await.now()).await.expect("card")
}

async fn with_device(user: i64) {
    let now = hantera().await.now();
    store::save(user, &subscription("https://fcm.googleapis.com/fcm/send/abc"), "Firefox/140 Linux", now)
        .await
        .expect("device");
}

async fn sent() -> Vec<(String, Message)> {
    let state = hantera().await;
    let Transport::Capture(list) = &state.pusher.transport else {
        panic!("tests capture push messages (HANTERA_PUSH_CAPTURE)");
    };
    list.lock().await.clone()
}

// ── Sign-in and sessions ─────────────────────────────────────────────────

#[laravel::test]
async fn sign_in_pauses_after_repeated_misses_even_with_the_right_password(app: Application) {
    app.travel_to(at("2026-12-11T10:00:00Z"));
    person("ann@example.test", "Ann").await;
    for _ in 0..8 {
        app.post("/login")
            .form([("email", "ann@example.test"), ("password", "wrong one here")])
            .await
            .assert_status(401);
    }
    app.post("/login")
        .form([("email", "ann@example.test"), ("password", PASSWORD)])
        .await
        .assert_status(429)
        .assert_guest();
    app.assert_database_has("audit_log", serde_json::json!({ "event": "login.throttled" })).await;
}

#[laravel::test]
async fn unknown_addresses_get_the_same_answer_as_wrong_passwords(app: Application) {
    person("ann@example.test", "Ann").await;
    let wrong = app.post("/login").form([("email", "ann@example.test"), ("password", "not it at all")]).await;
    let unknown = app.post("/login").form([("email", "nobody@example.test"), ("password", "not it at all")]).await;
    assert_eq!(wrong.status(), unknown.status());
    wrong.assert_see("password don");
    unknown.assert_see("password don");
}

#[laravel::test]
async fn signing_out_kills_the_cookie_everywhere(app: Application) {
    person("ann@example.test", "Ann").await;
    let session = sign_in(&app, "ann@example.test").await;
    app.get("/").with_cookies_from(&session).await.assert_ok();
    app.post("/logout").with_cookies_from(&session).await.assert_redirect();
    // The stolen-cookie case: the old value no longer works.
    app.get("/").with_cookies_from(&session).await.assert_redirect_to("/login");
}

#[laravel::test]
async fn changing_the_password_signs_out_other_devices_only(app: Application) {
    person("ann@example.test", "Ann").await;
    let phone = sign_in(&app, "ann@example.test").await;
    let laptop = sign_in(&app, "ann@example.test").await;
    let changed = app
        .post("/settings/password")
        .with_cookies_from(&laptop)
        .form([("current", PASSWORD), ("password", "a new long phrase here"), ("confirm", "a new long phrase here")])
        .await;
    changed.assert_redirect_to("/settings?done=password");
    app.get("/").with_cookies_from(&changed).await.assert_ok();
    app.get("/").with_cookies_from(&phone).await.assert_redirect_to("/login");
}

#[laravel::test]
async fn reset_links_work_once(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    let now = hantera().await.now();
    let token = app::repo::auth::create_link(ann.id, "reset", chrono::Duration::hours(1), now).await.expect("link");
    let path = format!("/reset/{token}");
    let body = [("password", "another good phrase"), ("confirm", "another good phrase")];
    app.post(&path).form(body).await.assert_redirect_to("/login?done=reset");
    app.post(&path).form(body).await.assert_see("doesn't work any more");
    // And the new password is the one that works.
    app.post("/login")
        .form([("email", "ann@example.test"), ("password", "another good phrase")])
        .await
        .assert_redirect_to("/");
}

#[laravel::test]
async fn hantera_1_passwords_still_work_and_become_bcrypt(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    // Hantera 1 stored Argon2id hashes; this one is of PASSWORD.
    let argon = {
        use argon2::PasswordHasher;
        let salt = argon2::password_hash::SaltString::from_b64("c2FsdHNhbHRzYWx0").expect("salt");
        argon2::Argon2::default().hash_password(PASSWORD.as_bytes(), &salt).expect("argon2").to_string()
    };
    db::query!("UPDATE users SET password = {argon} WHERE id = {ann.id}").update().await.expect("set");
    sign_in(&app, "ann@example.test").await.assert_authenticated();
    let stored: Option<String> = db::query!("SELECT password FROM users WHERE id = {ann.id}").scalar().await.expect("read");
    assert!(stored.is_some_and(|h| h.starts_with("$2y$")), "upgraded to bcrypt on sign-in");
    app.assert_database_has("audit_log", serde_json::json!({ "event": "password.upgraded", "user_id": ann.id })).await;
}

// ── Writes ───────────────────────────────────────────────────────────────

#[laravel::test]
async fn writes_need_the_sessions_csrf_token_and_this_site(app: Application) {
    person("ann@example.test", "Ann").await;
    let session = sign_in(&app, "ann@example.test").await;
    let token = csrf(&app, &session).await;
    let body = [("kind", "routine"), ("mode", "alpha_asc")];
    // A request no browser marked same-origin must carry the token.
    let unmarked = || app.post("/cards/sort").with_cookies_from(&session).header("sec-fetch-site", "none");
    unmarked().form(body).await.assert_forbidden();
    unmarked().header("x-csrf-token", "forged").form(body).await.assert_forbidden();
    unmarked().header("x-csrf-token", &token).form(body).await.assert_ok();
    // A form field works as well as the header.
    unmarked()
        .form([("kind", "routine"), ("mode", "alpha_asc"), ("_token", token.as_str())])
        .await
        .assert_ok();
    // From another site: refused, token or not.
    app.post("/cards/sort")
        .with_cookies_from(&session)
        .header("sec-fetch-site", "cross-site")
        .header("x-csrf-token", &token)
        .form(body)
        .await
        .assert_forbidden();
    app.post("/cards/sort")
        .with_cookies_from(&session)
        .header("sec-fetch-site", "same-origin")
        .form(body)
        .await
        .assert_ok();
}

#[laravel::test]
async fn someone_elses_private_card_is_invisible(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    person("bo@example.test", "Bo").await;
    let card = daily_routine(ann.id, "Ann's walk", today(&ann).await).await;
    let bo = sign_in(&app, "bo@example.test").await;
    app.post(&format!("/cards/{}/check", card.id)).with_cookies_from(&bo).await.assert_not_found();
    // Its edit page sends Bo back to the card list, as for a card that doesn't exist.
    app.get(&format!("/cards/{}/edit", card.id)).with_cookies_from(&bo).await.assert_redirect_to("/cards");
    app.get("/").with_cookies_from(&bo).await.assert_ok().assert_dont_see("Ann&#x27;s walk").assert_dont_see("Ann's walk");
}

#[laravel::test]
async fn a_double_tap_on_a_routine_counts_once(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    let card = daily_routine(ann.id, "Walk", today(&ann).await).await;
    let session = sign_in(&app, "ann@example.test").await;
    let path = format!("/cards/{}/check", card.id);
    let (one, two) = tokio::join!(
        app.post(&path).with_cookies_from(&session).into_future(),
        app.post(&path).with_cookies_from(&session).into_future(),
    );
    one.assert_ok();
    two.assert_ok();
    let points: Option<i64> = db::query!("SELECT SUM(points) FROM completions").scalar().await.expect("sum");
    assert_eq!(points, Some(card.difficulty));
    one.assert_see(&format!(r#"id="card-{}""#, card.id));
    one.assert_see(r#"hx-swap-oob="true""#);
}

// ── Notifications ────────────────────────────────────────────────────────

#[laravel::test]
async fn push_subscriptions_only_go_to_real_push_services(app: Application) {
    person("ann@example.test", "Ann").await;
    let session = sign_in(&app, "ann@example.test").await;
    for endpoint in ["http://fcm.googleapis.com/x", "https://169.254.169.254/latest", "https://evil.example/fcm.googleapis.com"] {
        let res = app
            .post("/push/subscribe")
            .with_cookies_from(&session)
            .json(serde_json::json!({ "endpoint": endpoint, "keys": { "p256dh": "x", "auth": "y" } }))
            .await;
        assert_eq!(res.status().as_u16(), 422, "{endpoint}");
    }
}

#[laravel::test]
async fn the_morning_plan_goes_out_exactly_once(app: Application) {
    // 08:30 in Lisbon (UTC in December): inside the default 08:00 window.
    app.travel_to(at("2026-12-11T08:30:00Z"));
    let ann = person("ann@example.test", "Ann").await;
    let day = today(&ann).await;
    daily_routine(ann.id, "Walk", day).await;
    daily_routine(ann.id, "Stretch", day).await;
    with_device(ann.id).await;
    let state = hantera().await;
    for _ in 0..3 {
        scheduler::tick(&state).await.expect("tick");
    }
    let sent = sent().await;
    assert_eq!(sent.len(), 1, "three ticks, one message");
    assert_eq!(sent[0].1.title, "2 things today");
    assert_eq!(sent[0].1.body, "Walk, Stretch");
    app.assert_database_has("notifications", serde_json::json!({ "status": "sent" })).await;
}

#[laravel::test]
async fn finishing_a_shared_card_tells_the_rest_of_the_team(app: Application) {
    app.travel_to(at("2026-12-11T12:00:00Z"));
    let ann = person("ann@example.test", "Ann").await;
    let bo = person("bo@example.test", "Bo").await;
    let day = today(&ann).await;
    let f = cards::CardForm { kind: "routine".into(), title: "Walk the dog".into(), repeat: Some("daily".into()), ..Default::default() };
    let fields = f.fields(Kind::Routine, day).expect("fields");
    let card = cards::create(ann.id, Kind::Routine, true, &fields, None, hantera().await.now()).await.expect("card");
    with_device(ann.id).await;
    with_device(bo.id).await;
    // Off unless asked for.
    scheduler::card_done(&*hantera().await, card.id, ann.id).await;
    assert!(sent().await.is_empty());
    store::save_prefs(bo.id, &store::Prefs { team_activity: true, ..Default::default() }).await.expect("prefs");
    scheduler::card_done(&*hantera().await, card.id, ann.id).await;
    let sent = sent().await;
    assert_eq!(sent.len(), 1, "Bo hears about it, Ann doesn't");
    assert!(sent[0].1.title.ends_with("Walk the dog"));
    assert_eq!(sent[0].1.body, "Done by Ann");
}

#[laravel::test]
async fn nothing_is_sent_past_the_morning_window(app: Application) {
    // 11:30: past the morning window. A server that was down at 08:00 stays quiet.
    app.travel_to(at("2026-12-11T11:30:00Z"));
    let ann = person("ann@example.test", "Ann").await;
    daily_routine(ann.id, "Walk", today(&ann).await).await;
    with_device(ann.id).await;
    scheduler::tick(&*hantera().await).await.expect("tick");
    assert!(sent().await.is_empty());
}

#[laravel::test]
async fn nothing_is_sent_in_quiet_hours(app: Application) {
    // 08:30, but this person's quiet hours run until 09:00.
    app.travel_to(at("2026-12-11T08:30:00Z"));
    let bo = person("bo@example.test", "Bo").await;
    daily_routine(bo.id, "Walk", today(&bo).await).await;
    with_device(bo.id).await;
    store::save_prefs(bo.id, &store::Prefs { quiet_start: 22, quiet_end: 9, ..Default::default() }).await.expect("prefs");
    scheduler::tick(&*hantera().await).await.expect("tick");
    assert!(sent().await.is_empty());
}

#[laravel::test]
async fn the_evening_nudge_only_mentions_what_is_still_open(app: Application) {
    app.travel_to(at("2026-12-11T20:15:00Z"));
    let ann = person("ann@example.test", "Ann").await;
    let day = today(&ann).await;
    let walk = daily_routine(ann.id, "Walk", day).await;
    daily_routine(ann.id, "Stretch", day).await;
    cards::check(walk.id, ann.id, day, 1, hantera().await.now()).await.expect("check");
    with_device(ann.id).await;
    scheduler::tick(&*hantera().await).await.expect("tick");
    let sent = sent().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1.title, "Quick check: 1 still open");
    assert_eq!(sent[0].1.body, "Stretch");
    assert_eq!(sent[0].1.url, "/check");
}

// ── Smart reminders ──────────────────────────────────────────────────────

/// A once-a-day routine that's still open at 19:30 is worth one reminder (Gentle: two a day).
async fn open_at_half_past_seven(app: &Application) -> (app::models::User, cards::Card) {
    app.travel_to(at("2026-12-11T19:30:00Z"));
    let ann = person("ann@example.test", "Ann").await;
    let stretch = daily_routine(ann.id, "Stretch", today(&ann).await).await;
    with_device(ann.id).await;
    (ann, stretch)
}

fn smart(sent: &[(String, Message)]) -> Vec<Message> {
    sent.iter().map(|s| s.1.clone()).filter(|m| m.tag == "smart").collect()
}

#[laravel::test]
async fn one_reminder_about_the_most_pressing_thing_with_buttons(app: Application) {
    let (_, stretch) = open_at_half_past_seven(&app).await;
    scheduler::tick(&*hantera().await).await.expect("tick");
    let first = smart(&sent().await);
    assert_eq!(first.len(), 1);
    assert!(first[0].title.ends_with("Stretch"));
    assert_eq!(first[0].body, "Still open today");
    assert_eq!(first[0].url, format!("/#card-{}", stretch.id));
    let buttons: Vec<&str> = first[0].actions.iter().map(|a| a.action).collect();
    assert_eq!(buttons, ["done", "later", "skip"]);
    // The next minute, and the next: nothing more (90 minutes apart at least).
    app.travel_to(at("2026-12-11T19:31:00Z"));
    scheduler::tick(&*hantera().await).await.expect("tick");
    assert_eq!(smart(&sent().await).len(), 1);
}

#[laravel::test]
async fn done_on_a_reminder_checks_the_card(app: Application) {
    let (ann, stretch) = open_at_half_past_seven(&app).await;
    scheduler::tick(&*hantera().await).await.expect("tick");
    let id = smart(&sent().await)[0].id.expect("logged");
    let session = sign_in(&app, "ann@example.test").await;
    app.post(&format!("/nudges/{id}/done"))
        .with_cookies_from(&session)
        .header("sec-fetch-site", "same-origin")
        .await
        .assert_status(204);
    let day = today(&ann).await;
    let mut conn = db::begin().await.expect("db");
    let done = cards::completions_on(&mut conn, &[stretch.id], day).await.expect("completions");
    conn.commit().await.expect("commit");
    assert_eq!(done.len(), 1);
    // Someone else's reminder can't be answered.
    person("bo@example.test", "Bo").await;
    let bo = sign_in(&app, "bo@example.test").await;
    app.post(&format!("/nudges/{id}/done")).with_cookies_from(&bo).header("sec-fetch-site", "same-origin").await.assert_status(404);
}

#[laravel::test]
async fn skip_today_means_no_more_reminders_about_it(app: Application) {
    let (_, _) = open_at_half_past_seven(&app).await;
    scheduler::tick(&*hantera().await).await.expect("tick");
    let id = smart(&sent().await)[0].id.expect("logged");
    let session = sign_in(&app, "ann@example.test").await;
    app.post(&format!("/nudges/{id}/skip")).with_cookies_from(&session).header("sec-fetch-site", "same-origin").await.assert_status(204);
    // Two hours later the budget would allow another, but the card is on hold.
    app.travel_to(at("2026-12-11T21:30:00Z"));
    scheduler::tick(&*hantera().await).await.expect("tick");
    assert_eq!(smart(&sent().await).len(), 1);
}

#[laravel::test]
async fn reminders_can_be_turned_off(app: Application) {
    let (ann, _) = open_at_half_past_seven(&app).await;
    store::save_prefs(ann.id, &store::Prefs { nudges: "off".into(), ..Default::default() }).await.expect("prefs");
    scheduler::tick(&*hantera().await).await.expect("tick");
    assert!(smart(&sent().await).is_empty());
}

#[laravel::test]
async fn a_routine_can_be_due_twice_a_day(app: Application) {
    app.travel_to(at("2026-12-11T10:00:00Z"));
    let ann = person("ann@example.test", "Ann").await;
    let day = today(&ann).await;
    let f = cards::CardForm {
        kind: "routine".into(),
        title: "Brush teeth".into(),
        repeat: Some("daily".into()),
        per_day: Some("2".into()),
        parts: vec!["evening".into(), "morning".into()],
        ..Default::default()
    };
    let fields = f.fields(Kind::Routine, day).expect("fields");
    assert_eq!(fields.parts.as_deref(), Some("morning,evening"));
    let teeth = cards::create(ann.id, Kind::Routine, false, &fields, None, hantera().await.now()).await.expect("card");
    let now = hantera().await.now();
    assert!(matches!(cards::check(teeth.id, ann.id, day, 1, now).await.expect("1st"), cards::Checked::Earned(_)));
    assert!(matches!(cards::check(teeth.id, ann.id, day, 1, now).await.expect("2nd"), cards::Checked::Earned(_)));
    assert!(matches!(cards::check(teeth.id, ann.id, day, 1, now).await.expect("3rd"), cards::Checked::AlreadyDone));
}

#[laravel::test]
async fn a_dead_device_is_dropped_after_five_failures(_app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    with_device(ann.id).await;
    let id = store::of_user(ann.id).await.expect("devices")[0].id;
    for _ in 0..4 {
        store::failed(id, "500").await.expect("failed");
    }
    assert_eq!(store::of_user(ann.id).await.expect("devices").len(), 1);
    store::failed(id, "500").await.expect("failed");
    assert!(store::of_user(ann.id).await.expect("devices").is_empty());
    let _: At = hantera().await.now();
}

#[laravel::test]
async fn the_backup_keeps_goals_and_times_of_day(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    let day = today(&ann).await;
    let f = cards::CardForm {
        kind: "routine".into(),
        often: Some("daily".into()),
        title: "Water".into(),
        per_day: Some("8".into()),
        parts: vec!["day".into()],
        ..Default::default()
    };
    let fields = f.fields(Kind::Routine, day).expect("fields");
    cards::create(ann.id, Kind::Routine, false, &fields, None, hantera().await.now()).await.expect("card");
    let f = cards::CardForm {
        kind: "routine".into(),
        often: Some("days".into()),
        title: "Meds".into(),
        weekdays: vec!["thu".into(), "sun".into()],
        at_on: Some("1".into()),
        at_time: Some("17:00".into()),
        ..Default::default()
    };
    let fields = f.fields(Kind::Routine, day).expect("fields");
    cards::create(ann.id, Kind::Routine, false, &fields, None, hantera().await.now()).await.expect("card");
    let session = sign_in(&app, "ann@example.test").await;
    let res = app.get("/history/export.json").with_cookies_from(&session).await;
    res.assert_ok();
    let json: serde_json::Value = serde_json::from_str(&res.text()).expect("json");
    let water = &json["cards"][0];
    assert_eq!(water["per_day"], 8);
    assert_eq!(water["parts"], "day");
    assert_eq!(json["cards"][1]["at_time"], 17 * 60);
}

/// Posts the card sheet as a browser would.
async fn sheet(app: &Application, session: &laravel::testing::TestResponse, path: &str, fields: &[(&str, &str)]) -> laravel::testing::TestResponse {
    app.post(path).with_cookies_from(session).header("sec-fetch-site", "same-origin").form(fields.to_vec()).await
}

async fn card_titled(user: i64, title: &str) -> cards::Card {
    cards::visible_to(user).await.expect("cards").into_iter().find(|c| c.title == title).expect("the card")
}

#[laravel::test]
async fn how_often_decides_what_kind_of_card_it_is(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    let session = sign_in(&app, "ann@example.test").await;
    let base = [("kind", "routine")];
    for (title, often) in [("Pay rent", "once"), ("Love", "count"), ("Make the bed", "daily")] {
        let mut f = base.to_vec();
        f.extend([("title", title), ("often", often)]);
        sheet(&app, &session, "/cards", &f).await.assert_redirect();
    }
    assert_eq!(card_titled(ann.id, "Pay rent").await.kind(), Kind::Task);
    assert_eq!(card_titled(ann.id, "Love").await.kind(), Kind::Habit);
    assert_eq!(card_titled(ann.id, "Make the bed").await.kind(), Kind::Routine);

    // Meds on Thursdays and Sundays at five.
    sheet(&app, &session, "/cards", &[("kind", "routine"), ("title", "Meds"), ("often", "days"), ("days_every", "1"), ("weekdays", "thu"), ("weekdays", "sun"), ("at_on", "1"), ("at_time", "17:00"), ("parts", "morning")]).await.assert_redirect();
    let meds = card_titled(ann.id, "Meds").await;
    assert_eq!(meds.kind(), Kind::Routine);
    assert_eq!(meds.at_time, Some(17 * 60));
    assert_eq!(meds.parts, None, "a set time replaces parts of the day");
    let day = today(&ann).await;
    assert_eq!(meds.plan(true).sentence(day), "Thursdays and Sundays · reminder at 17:00");

    // "Just count it" turns a routine into a habit, and back.
    let bed = card_titled(ann.id, "Make the bed").await;
    sheet(&app, &session, &format!("/cards/{}", bed.id), &[("title", "Make the bed"), ("often", "count")]).await.assert_redirect();
    assert_eq!(card_titled(ann.id, "Make the bed").await.kind(), Kind::Habit);
    sheet(&app, &session, &format!("/cards/{}", bed.id), &[("title", "Make the bed"), ("often", "daily"), ("per_day", "2")]).await.assert_redirect();
    let bed = card_titled(ann.id, "Make the bed").await;
    assert_eq!((bed.kind(), bed.per_day), (Kind::Routine, Some(2)));
    // A task stays a task.
    let rent = card_titled(ann.id, "Pay rent").await;
    sheet(&app, &session, &format!("/cards/{}", rent.id), &[("title", "Pay rent"), ("often", "daily")]).await.assert_redirect();
    assert_eq!(card_titled(ann.id, "Pay rent").await.kind(), Kind::Task);

    // The sheet's sentence, live.
    let res = sheet(&app, &session, "/cards/describe", &[("kind", "routine"), ("title", ""), ("often", "every"), ("interval", "2"), ("unit", "day"), ("after", "1"), ("parts", "evening")]).await;
    res.assert_ok();
    assert_eq!(res.text(), "Every 2 days after the last time, in the evening · reminded when it&#x27;s due, until you do it".replace("&#x27;", "'"));
}

#[laravel::test]
async fn every_other_day_after_the_last_time_moves_with_you(app: Application) {
    app.travel_to(at("2026-12-11T10:00:00Z"));
    let ann = person("ann@example.test", "Ann").await;
    let session = sign_in(&app, "ann@example.test").await;
    sheet(&app, &session, "/cards", &[("kind", "routine"), ("title", "Shower"), ("often", "every"), ("interval", "2"), ("unit", "day"), ("after", "1")]).await.assert_redirect();
    let shower = card_titled(ann.id, "Shower").await;
    let fri = today(&ann).await;
    assert!(shower.is_due_on(fri), "never done: due now");
    // Not done on Friday: still due Saturday (it waits for you, it doesn't skip ahead).
    app.travel_to(at("2026-12-12T10:00:00Z"));
    let session = sign_in(&app, "ann@example.test").await;
    let sat = today(&ann).await;
    assert!(card_titled(ann.id, "Shower").await.is_due_on(sat));
    app.post(&format!("/cards/{}/check", shower.id)).with_cookies_from(&session).header("sec-fetch-site", "same-origin").await.assert_ok();
    let shower = card_titled(ann.id, "Shower").await;
    assert_eq!(shower.last_done_on.map(|d| d.0), Some(sat));
    // Done Saturday: not Sunday, due Monday.
    assert!(!shower.is_due_on(sat + chrono::Duration::days(1)));
    assert!(shower.is_due_on(sat + chrono::Duration::days(2)));
    assert_eq!(shower.next_due_after(sat), Some(sat + chrono::Duration::days(2)));
    // Early is fine for this kind: on Sunday (not due) it can still be done, and moves on.
    app.travel_to(at("2026-12-13T10:00:00Z"));
    let session = sign_in(&app, "ann@example.test").await;
    let sun = today(&ann).await;
    let page = app.get("/").with_cookies_from(&session).await.text();
    assert!(page.contains("Coming up") && page.contains(r#"aria-label="Do “Shower” early"#), "offered early on Today");
    app.post(&format!("/cards/{}/check", shower.id)).with_cookies_from(&session).header("sec-fetch-site", "same-origin").await.assert_ok();
    assert_eq!(card_titled(ann.id, "Shower").await.next_due_after(sun), Some(sun + chrono::Duration::days(2)));
    app.post(&format!("/cards/{}/undo", shower.id)).with_cookies_from(&session).header("sec-fetch-site", "same-origin").await.assert_ok();
    app.travel_to(at("2026-12-12T10:00:00Z"));
    let session = sign_in(&app, "ann@example.test").await;
    // Undo: due again today.
    app.post(&format!("/cards/{}/undo", shower.id)).with_cookies_from(&session).header("sec-fetch-site", "same-origin").await.assert_ok();
    assert!(card_titled(ann.id, "Shower").await.is_due_on(sat));
}

#[laravel::test]
async fn a_set_time_is_kept_whatever_the_budget(app: Application) {
    // Friday 19:30. Meds every day at 19:45.
    let (ann, _) = open_at_half_past_seven(&app).await;
    let session = sign_in(&app, "ann@example.test").await;
    sheet(&app, &session, "/cards", &[("kind", "routine"), ("title", "Meds"), ("often", "daily"), ("at_on", "1"), ("at_time", "19:45")]).await.assert_redirect();
    let meds = card_titled(ann.id, "Meds").await;
    scheduler::tick(&*hantera().await).await.expect("tick");
    let set = |all: &[(String, Message)]| all.iter().filter(|s| s.1.tag.starts_with("at-")).count();
    assert_eq!(set(&sent().await), 0, "not before its time");
    // The smart reminder never spends itself on Meds.
    assert!(smart(&sent().await).iter().all(|m| !m.title.ends_with("Meds")));
    app.travel_to(at("2026-12-11T19:45:00Z"));
    scheduler::tick(&*hantera().await).await.expect("tick");
    let all = sent().await;
    let msg = all.iter().map(|s| &s.1).find(|m| m.tag.starts_with("at-")).expect("sent at its time");
    assert_eq!(msg.body, "Set for 19:45");
    assert_eq!(msg.url, format!("/#card-{}", meds.id));
    // Once only.
    app.travel_to(at("2026-12-11T19:46:00Z"));
    scheduler::tick(&*hantera().await).await.expect("tick");
    assert_eq!(set(&sent().await), 1);
}

#[laravel::test]
async fn today_reads_in_the_order_it_happens(app: Application) {
    // Friday 10:00.
    app.travel_to(at("2026-12-11T10:00:00Z"));
    let ann = person("ann@example.test", "Ann").await;
    let session = sign_in(&app, "ann@example.test").await;
    for f in [
        vec![("title", "Make the bed"), ("often", "daily"), ("parts", "morning")],
        vec![("title", "Water"), ("often", "daily"), ("per_day", "8")],
        vec![("title", "Meds"), ("often", "daily"), ("at_on", "1"), ("at_time", "17:00")],
        vec![("title", "Love"), ("often", "count")],
        vec![("title", "Fix the bike"), ("often", "once")],
    ] {
        let mut f = f;
        f.push(("kind", "routine"));
        sheet(&app, &session, "/cards", &f).await.assert_redirect();
    }
    let _ = ann;
    let page = app.get("/").with_cookies_from(&session).await.text();
    let pos = |s: &str| page.find(s).unwrap_or_else(|| panic!("{s} not on Today"));
    assert!(pos("Now · Morning") < pos("Make the bed"));
    assert!(pos("Make the bed") < pos("Any time today"));
    assert!(pos("Any time today") < pos("Water") && pos("Water") < pos("Later today"));
    assert!(pos("Later today") < pos("Meds") && pos("Meds") < pos("Counted"));
    assert!(pos("Counted") < pos("Love") && pos("Love") < pos("Someday") && pos("Someday") < pos("Fix the bike"));
    for gone in [">Routines<", ">Habits<", ">Tasks<", "Next up"] {
        assert!(!page.contains(gone), "{gone} still on Today");
    }
}

#[laravel::test]
async fn your_face_opens_you_and_settings(app: Application) {
    person("ann@example.test", "Ann").await;
    let session = sign_in(&app, "ann@example.test").await;
    let today = app.get("/").with_cookies_from(&session).await;
    assert!(today.text().contains(r#"hx-get="/me""#));
    let you = app.get("/me").with_cookies_from(&session).await;
    you.assert_ok();
    let html = you.text();
    assert!(html.contains(r#"href="/settings""#) && html.contains(r#"action="/logout""#) && html.contains("Gentle"));
}

#[laravel::test]
async fn the_theme_is_the_same_on_every_device(app: Application) {
    person("ann@example.test", "Ann").await;
    let phone = sign_in(&app, "ann@example.test").await;
    let laptop = sign_in(&app, "ann@example.test").await;
    assert!(app.get("/").with_cookies_from(&phone).await.text().contains(r#"data-theme="auto""#));
    let token = csrf(&app, &phone).await;
    app.post("/settings/theme")
        .with_cookies_from(&phone)
        .form([("theme", "dark"), ("_token", token.as_str())])
        .await
        .assert_redirect();
    let html = app.get("/").with_cookies_from(&laptop).await.text();
    assert!(html.contains(r#"data-theme="dark""#) && html.contains(r##"<meta name="theme-color" content="#282828">"##));
    let token = csrf(&app, &laptop).await;
    let bad = app.post("/settings/theme").with_cookies_from(&laptop).form([("theme", "neon"), ("_token", token.as_str())]).await;
    assert!(bad.status().is_client_error());
}
