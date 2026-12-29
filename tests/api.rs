//! The JSON API under `/api/v1`: tokens, privacy, and the same rules as the pages.

use app::domain::Kind;
use app::http::handlers::{Hantera, state};
use app::repo::{api_tokens, cards, lists, users};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::json;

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

async fn token(user: i64) -> String {
    api_tokens::create(user, "test", hantera().await.now()).await.expect("token").1
}

async fn sign_in(app: &Application, email: &str) -> TestResponse {
    let res = app.post("/login").form([("email", email), ("password", PASSWORD)]).await;
    res.assert_redirect_to("/");
    res
}

async fn csrf(app: &Application, session: &TestResponse) -> String {
    let page = app.get("/").with_cookies_from(session).await;
    page.assert_ok();
    let html = page.text();
    html.split(r#"name="csrf-token" content=""#).nth(1).and_then(|s| s.split('"').next()).expect("csrf meta").to_owned()
}

fn bearer(t: &str) -> String {
    format!("Bearer {t}")
}

async fn task(owner: i64, title: &str, shared: bool) -> cards::Card {
    let f = cards::CardForm { kind: "task".into(), title: title.into(), ..Default::default() };
    let day = hantera().await.clock.today(chrono_tz::UTC);
    let fields = f.fields(Kind::Task, day).expect("fields");
    cards::create(owner, Kind::Task, shared, &fields, None, hantera().await.now()).await.expect("card")
}

// ── Tokens ───────────────────────────────────────────────────────────────

#[laravel::test]
async fn no_token_or_a_wrong_one_gets_nothing(app: Application) {
    person("ann@example.test", "Ann").await;
    app.get("/api/v1/me").header("accept", "application/json").await.assert_status(401);
    app.get("/api/v1/me").header("authorization", "Bearer hantera_not-a-real-one").header("accept", "application/json").await.assert_status(401);
    app.get("/api/v1/cards").header("authorization", "Bearer x").header("accept", "application/json").await.assert_status(401);
}

#[laravel::test]
async fn a_signed_in_browser_cookie_is_not_a_token(app: Application) {
    person("ann@example.test", "Ann").await;
    let session = sign_in(&app, "ann@example.test").await;
    app.get("/api/v1/me").with_cookies_from(&session).header("accept", "application/json").await.assert_status(401);
}

#[laravel::test]
async fn a_token_made_in_settings_works_once_shown_and_stops_when_revoked(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    let session = sign_in(&app, "ann@example.test").await;
    let token = csrf(&app, &session).await;
    let page = app
        .post("/settings/tokens")
        .with_cookies_from(&session)
        .form([("name", "laptop"), ("_token", token.as_str())])
        .await;
    page.assert_ok();
    let html = page.text();
    let plain = html.split("value=\"hantera_").nth(1).and_then(|s| s.split('"').next()).map(|s| format!("hantera_{s}")).expect("token shown");
    // Only its hash is stored.
    app.assert_database_missing("api_tokens", json!({ "token_hash": plain })).await;
    app.assert_database_has("audit_log", json!({ "event": "token.created", "detail": "laptop" })).await;

    app.get("/api/v1/me").header("authorization", bearer(&plain)).await.assert_ok().assert_json_path("name", "Ann");
    // Shown once: the settings page lists it by its hint only.
    let again = app.get("/settings").with_cookies_from(&session).await;
    again.assert_ok().assert_see("laptop").assert_dont_see(&plain);

    let id = api_tokens::of_user(ann.id).await.expect("tokens")[0].id;
    app.post(format!("/settings/tokens/{id}/revoke"))
        .with_cookies_from(&session)
        .form([("_token", token.as_str())])
        .await
        .assert_redirect();
    app.get("/api/v1/me").header("authorization", bearer(&plain)).header("accept", "application/json").await.assert_status(401);
}

#[laravel::test]
async fn nobody_can_revoke_someone_elses_token(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    person("bo@example.test", "Bo").await;
    let ann_token = token(ann.id).await;
    let id = api_tokens::of_user(ann.id).await.expect("tokens")[0].id;
    let session = sign_in(&app, "bo@example.test").await;
    let csrf = csrf(&app, &session).await;
    app.post(format!("/settings/tokens/{id}/revoke")).with_cookies_from(&session).form([("_token", csrf.as_str())]).await.assert_status(404);
    app.get("/api/v1/me").header("authorization", bearer(&ann_token)).await.assert_ok();
}

#[laravel::test]
async fn a_new_password_ends_every_token(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    let t = token(ann.id).await;
    let session = sign_in(&app, "ann@example.test").await;
    let csrf = csrf(&app, &session).await;
    app.post("/settings/password")
        .with_cookies_from(&session)
        .form([("current", PASSWORD), ("password", "a new long phrase here"), ("confirm", "a new long phrase here"), ("_token", csrf.as_str())])
        .await
        .assert_redirect();
    app.get("/api/v1/me").header("authorization", bearer(&t)).header("accept", "application/json").await.assert_status(401);
    app.assert_database_has("audit_log", json!({ "event": "tokens.revoked" })).await;
}

// ── Cards ────────────────────────────────────────────────────────────────

#[laravel::test]
async fn cards_are_found_moved_and_timed(app: Application) {
    app.travel_to(at("2026-12-29T08:00:00Z"));
    let ann = person("ann@example.test", "Ann").await;
    let t = token(ann.id).await;
    let made = app
        .post("/api/v1/cards")
        .header("authorization", bearer(&t))
        .json(json!({ "title": "Receive the parcel", "due_on": "today", "at": "09:00", "subtasks": ["Tell the courier about the door"] }))
        .await;
    made.assert_status(201).assert_json_path("kind", "task").assert_json_path("due_on", "2026-12-29").assert_json_path("at", "09:00");
    let id = made.json()["id"].as_i64().expect("id");

    let found = app.get("/api/v1/cards?q=parcel").header("authorization", bearer(&t)).await;
    found.assert_ok().assert_json_count(1).assert_json_path("0.subtasks.0.title", "Tell the courier about the door");

    app.patch(format!("/api/v1/cards/{id}"))
        .header("authorization", bearer(&t))
        .json(json!({ "due_on": "tomorrow" }))
        .await
        .assert_ok()
        .assert_json_path("due_on", "2026-12-30")
        .assert_json_path("at", "09:00");
    // Off today's list, on tomorrow's.
    app.get("/api/v1/cards?due=today").header("authorization", bearer(&t)).await.assert_ok().assert_json_count(0);
    app.get("/api/v1/cards?due=tomorrow").header("authorization", bearer(&t)).await.assert_ok().assert_json_count(1);

    // Clearing the date clears the time that belonged to it.
    app.patch(format!("/api/v1/cards/{id}"))
        .header("authorization", bearer(&t))
        .json(json!({ "due_on": null }))
        .await
        .assert_ok()
        .assert_json_path("due_on", serde_json::Value::Null)
        .assert_json_path("at", serde_json::Value::Null);
    app.patch(format!("/api/v1/cards/{id}"))
        .header("authorization", bearer(&t))
        .json(json!({ "at": "10:00" }))
        .await
        .assert_status(422)
        .assert_json_path("error", "A set time needs a date: give due_on too.");
}

#[laravel::test]
async fn private_cards_stay_private_and_sharing_is_the_owners_call(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    let bo = person("bo@example.test", "Bo").await;
    let mine = task(ann.id, "Ann's own", false).await;
    let ours = task(ann.id, "Both of us", true).await;
    let bo_token = token(bo.id).await;

    app.get(format!("/api/v1/cards/{}", mine.id)).header("authorization", bearer(&bo_token)).await.assert_status(404);
    app.patch(format!("/api/v1/cards/{}", mine.id)).header("authorization", bearer(&bo_token)).json(json!({ "title": "mine now" })).await.assert_status(404);
    app.get("/api/v1/cards").header("authorization", bearer(&bo_token)).await.assert_ok().assert_json_count(1);

    app.patch(format!("/api/v1/cards/{}", ours.id))
        .header("authorization", bearer(&bo_token))
        .json(json!({ "shared": false }))
        .await
        .assert_status(403);
    app.patch(format!("/api/v1/cards/{}", ours.id))
        .header("authorization", bearer(&bo_token))
        .json(json!({ "title": "Both of us, renamed" }))
        .await
        .assert_ok()
        .assert_json_path("shared", true)
        .assert_json_path("mine", false);
}

#[laravel::test]
async fn a_task_with_open_steps_waits_for_them(app: Application) {
    app.travel_to(at("2026-12-29T08:00:00Z"));
    let ann = person("ann@example.test", "Ann").await;
    let t = token(ann.id).await;
    let made = app
        .post("/api/v1/cards")
        .header("authorization", bearer(&t))
        .json(json!({ "title": "Pack", "subtasks": ["Shoes"] }))
        .await;
    let id = made.json()["id"].as_i64().expect("id");
    let step = made.json()["subtasks"][0]["id"].as_i64().expect("step");

    app.post(format!("/api/v1/cards/{id}/check")).header("authorization", bearer(&t)).await.assert_status(422);
    app.patch(format!("/api/v1/cards/{id}/subtasks/{step}"))
        .header("authorization", bearer(&t))
        .json(json!({ "done": true }))
        .await
        .assert_ok()
        .assert_json_path("subtasks.0.done", true);
    let checked = app.post(format!("/api/v1/cards/{id}/check")).header("authorization", bearer(&t)).await;
    checked.assert_ok().assert_json_path("already_done", false).assert_json_path("card.done", true);
    app.post(format!("/api/v1/cards/{id}/check"))
        .header("authorization", bearer(&t))
        .await
        .assert_ok()
        .assert_json_path("already_done", true);
}

#[laravel::test]
async fn bad_json_says_what_is_wrong(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    let t = token(ann.id).await;
    app.post("/api/v1/cards")
        .header("authorization", bearer(&t))
        .header("content-type", "application/json")
        .body("{not json")
        .await
        .assert_status(422)
        .assert_json_path_where("error", |e: String| e.starts_with("That JSON doesn't fit"));
    app.post("/api/v1/cards")
        .header("authorization", bearer(&t))
        .json(json!({ "title": "x", "often": "sometimes" }))
        .await
        .assert_status(422);
}

// ── Lists ────────────────────────────────────────────────────────────────

#[laravel::test]
async fn list_items_are_added_and_ticked(app: Application) {
    let ann = person("ann@example.test", "Ann").await;
    let t = token(ann.id).await;
    let list = lists::create(ann.id, &lists::ListForm { title: "Groceries".into(), ..Default::default() }, hantera().await.now())
        .await
        .expect("list");

    app.get("/api/v1/lists").header("authorization", bearer(&t)).await.assert_ok().assert_json_path("0.title", "Groceries");
    let item = app
        .post(format!("/api/v1/lists/{}/items", list.id))
        .header("authorization", bearer(&t))
        .json(json!({ "title": "2 milk" }))
        .await;
    item.assert_status(201).assert_json_path("title", "milk").assert_json_path("quantity", "2");
    let item_id = item.json()["id"].as_i64().expect("id");
    app.patch(format!("/api/v1/lists/{}/items/{item_id}", list.id))
        .header("authorization", bearer(&t))
        .json(json!({ "state": "got" }))
        .await
        .assert_ok()
        .assert_json_path("state", "got");
    app.get(format!("/api/v1/lists/{}", list.id)).header("authorization", bearer(&t)).await.assert_ok().assert_json_count_at("items", 1);
    app.delete(format!("/api/v1/lists/{}/items/{item_id}", list.id)).header("authorization", bearer(&t)).await.assert_status(204);
}

#[laravel::test]
async fn a_script_without_an_accept_header_still_gets_a_401(app: Application) {
    app.get("/api/v1/me").await.assert_status(401);
    app.get("/api/v1/cards/1").header("authorization", "Bearer hantera_nope").await.assert_status(401);
}
