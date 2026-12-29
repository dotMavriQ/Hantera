//! The JSON API, under `/api/v1`: bearer tokens only, no cookies, no CSRF.

use laravel::auth::Authenticate;
use laravel::prelude::*;

use crate::http::guards::ApiTokens;
use crate::http::handlers::api;

pub fn routes(route: &mut Router) {
    route.middleware(Authenticate::via::<ApiTokens>()).group(|route| {
        route.get("/me", api::me);

        route.get("/cards", api::cards_index);
        route.post("/cards", api::cards_create);
        route.get("/cards/{id}", api::cards_show);
        route.patch("/cards/{id}", api::cards_update);
        route.post("/cards/{id}/check", api::cards_check);
        route.post("/cards/{id}/undo", api::cards_undo);
        route.post("/cards/{id}/subtasks", api::subtasks_create);
        route.patch("/cards/{id}/subtasks/{sid}", api::subtasks_update);

        route.get("/lists", api::lists_index);
        route.get("/lists/{id}", api::lists_show);
        route.post("/lists/{id}/items", api::items_create);
        route.patch("/lists/{id}/items/{item}", api::items_update);
        route.delete("/lists/{id}/items/{item}", api::items_delete);
    });
}
