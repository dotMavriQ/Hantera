use laravel::prelude::*;

use crate::http::handlers::{account, auth, cards, lists, pages, pwa, smart};

pub fn routes(route: &mut Router) {
    route.get("/", pages::today);
    route.get("/week", pages::week);
    route.get("/history", pages::history);
    route.get("/history/export.json", account::export_json);
    route.get("/history/export.csv", account::export_csv);
    route.get("/team", pages::team);
    route.post("/team/tab", pages::set_tab);

    // Cards
    route.get("/cards", cards::index);
    route.post("/cards", cards::create);
    route.post("/cards/describe", cards::describe);
    route.post("/cards/sort", cards::sort);
    route.post("/cards/order", cards::order);
    route.post("/cards/{id}", cards::update);
    route.get("/cards/{id}/edit", cards::edit);
    route.post("/cards/{id}/check", cards::check);
    route.post("/cards/{id}/undo", cards::undo);
    route.post("/cards/{id}/subtasks", cards::add_subtask);
    route.post("/cards/{id}/subtasks/{sid}", cards::subtask);
    route.post("/cards/{id}/archive", cards::archive);
    route.post("/cards/{id}/restore", cards::restore);
    route.post("/cards/{id}/delete", cards::delete);

    // Lists
    route.get("/lists", lists::index);
    route.post("/lists", lists::create);
    route.get("/lists/{id}", lists::show);
    route.post("/lists/{id}", lists::update);
    route.post("/lists/{id}/delete", lists::destroy);
    route.get("/lists/{id}/items", lists::poll);
    route.post("/lists/{id}/items", lists::add_item);
    route.post("/lists/{id}/finish", lists::finish);
    route.get("/lists/{id}/items/{item}", lists::edit_item);
    route.post("/lists/{id}/items/{item}", lists::update_item);
    route.post("/lists/{id}/items/{item}/state", lists::set_state);
    route.post("/lists/{id}/items/{item}/delete", lists::delete_item);

    // You
    route.get("/avatars/{pid}", account::avatar);
    route.get("/me", account::you_sheet);
    route.get("/me/photo", account::photo_sheet);
    route.post("/me/photo", account::upload_photo);
    route.post("/me/photo/remove", account::remove_photo);
    route.get("/settings", account::settings);
    route.post("/settings/password", account::change_password);
    route.post("/settings/timezone", account::set_timezone);
    route.post("/settings/theme", account::set_theme);
    route.post("/settings/notifications", account::save_notifications);
    route.post("/settings/sessions/{id}/end", account::end_session);
    route.post("/settings/sessions/end-others", account::end_other_sessions);
    route.post("/settings/tokens", account::create_token);
    route.post("/settings/tokens/{id}/revoke", account::revoke_token);

    // Push
    route.get("/push/key", pwa::push_key);
    route.post("/push/subscribe", pwa::subscribe);
    route.post("/push/unsubscribe", pwa::unsubscribe);
    route.post("/push/renew", pwa::renew);
    route.post("/push/test", pwa::test_push);
    route.post("/push/devices/{id}/remove", pwa::remove_device);

    // Smart days
    route.get("/check", smart::check);
    route.get("/smart", smart::preview);
    route.post("/smart/send", smart::send_now);
    route.post("/nudges/{id}/{action}", smart::nudge_action);

    // Signing in
    route.get("/login", auth::login_form);
    route.post("/login", auth::login);
    route.post("/logout", auth::logout);
    route.get("/forgot", auth::forgot_form);
    route.post("/forgot", auth::forgot);
    route.get("/reset/{token}", auth::reset_form);
    route.post("/reset/{token}", auth::reset);

    // The app shell
    route.get("/sw.js", pwa::service_worker);
    route.get("/manifest.webmanifest", pwa::manifest);
    route.get("/offline", pwa::offline);
    route.get("/healthz", async || "ok");

    route.fallback(pages::not_found);
}
