//! Shopping lists and wishlists.

use axum::{
    extract::{Path, Query},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    Form,
};
use serde::Deserialize;

use super::{auth::Me, is_htmx, render, AppState};
use crate::{
    support::{AppError, AppResult},
    push::scheduler,
    repo::lists::{self, ItemForm, ListForm},
    views::{
        lists::{self as view, ItemView, Items, ListInfo, ListSummary},
        Shell,
    },
};

impl super::View for IndexPage {
    const VIEW: &'static str = "lists.index";
}

#[derive(serde::Serialize)]
struct IndexPage {
    shell: Shell,
    lists: Vec<ListSummary>,
}

pub async fn index(state: AppState, me: Me) -> AppResult<Response> {
    let day = state.clock.today(me.user.tz());
    let lists = view::summaries(&me.user).await?;
    render(&IndexPage {
        shell: Shell::new(
            &me.user,
            "Lists",
            &me.session.csrf_token,
            state.version,
            day,
        ),
        lists,
    })
}

pub async fn create(
    state: AppState,
    me: Me,
    Form(f): Form<ListForm>,
) -> AppResult<Response> {
    let list = lists::create(me.user.id, &f, state.now()).await?;
    Ok(Redirect::to(&format!("/lists/{}", list.id)).into_response())
}

impl super::View for ShowPage {
    const VIEW: &'static str = "lists.show";
}

#[derive(serde::Serialize)]
struct ShowPage {
    shell: Shell,
    items: Items,
}

pub async fn show(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    let list = lists::find_visible(id, me.user.id).await?;
    let day = state.clock.today(me.user.tz());
    let items = view::load(&me.user, &list).await?;
    render(&ShowPage {
        shell: Shell::new(
            &me.user,
            "Lists",
            &me.session.csrf_token,
            state.version,
            day,
        ),
        items,
    })
}

pub async fn update(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
    Form(f): Form<ListForm>,
) -> AppResult<Response> {
    let list = lists::find_visible(id, me.user.id).await?;
    lists::update(&list,
        &f,
        list.user_id == me.user.id,
        state.now(),
    )
    .await?;
    Ok(Redirect::to(&format!("/lists/{id}")).into_response())
}

pub async fn destroy(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    let list = lists::find_visible(id, me.user.id).await?;
    if list.user_id != me.user.id {
        return Err(AppError::Forbidden("Only the owner can do that.").into());
    }
    lists::delete(list.id, state.now()).await?;
    Ok(Redirect::to("/lists").into_response())
}

impl super::View for ItemsPartial {
    const VIEW: &'static str = "lists._items";
}

#[derive(serde::Serialize)]
struct ItemsPartial {
    items: Items,
}

async fn items_partial(_state: &AppState, me: &Me, id: i64) -> AppResult<Response> {
    let list = lists::find_visible(id, me.user.id).await?;
    render(&ItemsPartial {
        items: view::load(&me.user, &list).await?,
    })
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct PollQuery {
    v: Option<i64>,
}

/// The items, for polling: an unchanged list answers 204 (htmx then leaves the page alone).
pub async fn poll(
    _state: AppState,
    me: Me,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Query(q): Query<PollQuery>,
) -> AppResult<Response> {
    if !is_htmx(&headers) {
        return Ok(Redirect::to(&format!("/lists/{id}")).into_response());
    }
    let list = lists::find_visible(id, me.user.id).await?;
    if q.v == Some(list.version) {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    render(&ItemsPartial {
        items: view::load(&me.user, &list).await?,
    })
}

pub async fn add_item(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
    Form(f): Form<ItemForm>,
) -> AppResult<Response> {
    let list = lists::find_visible(id, me.user.id).await?;
    lists::add_item(&list, me.user.id, &f, state.now()).await?;
    scheduler::list_item_added(&state, &list, me.user.id, &f.title).await;
    items_partial(&state, &me, id).await
}

impl super::View for ItemSheet {
    const VIEW: &'static str = "lists._item_sheet";
}

#[derive(serde::Serialize)]
struct ItemSheet {
    list: ListInfo,
    item: ItemView,
}

pub async fn edit_item(
    _state: AppState,
    me: Me,
    headers: HeaderMap,
    Path((id, item)): Path<(i64, i64)>,
) -> AppResult<Response> {
    if !is_htmx(&headers) {
        return Ok(Redirect::to(&format!("/lists/{id}")).into_response());
    }
    let list = lists::find_visible(id, me.user.id).await?;
    let (list, item) = view::item(&me.user, &list, item).await?;
    render(&ItemSheet { list, item })
}

pub async fn update_item(
    state: AppState,
    me: Me,
    Path((id, item)): Path<(i64, i64)>,
    Form(f): Form<ItemForm>,
) -> AppResult<Response> {
    let list = lists::find_visible(id, me.user.id).await?;
    let item = lists::item(list.id, item).await?;
    lists::edit_item(&item, &f, state.now()).await?;
    items_partial(&state, &me, id).await
}

#[derive(Deserialize)]
#[derive(serde::Serialize)]
pub struct StateForm {
    state: String,
}

pub async fn set_state(
    state: AppState,
    me: Me,
    Path((id, item)): Path<(i64, i64)>,
    Form(f): Form<StateForm>,
) -> AppResult<Response> {
    let list = lists::find_visible(id, me.user.id).await?;
    let item = lists::item(list.id, item).await?;
    lists::set_state(&item, &f.state, me.user.id, state.now()).await?;
    items_partial(&state, &me, id).await
}

pub async fn delete_item(
    state: AppState,
    me: Me,
    Path((id, item)): Path<(i64, i64)>,
) -> AppResult<Response> {
    let list = lists::find_visible(id, me.user.id).await?;
    let item = lists::item(list.id, item).await?;
    lists::remove_item(&item, state.now()).await?;
    items_partial(&state, &me, id).await
}

pub async fn finish(
    state: AppState,
    me: Me,
    Path(id): Path<i64>,
) -> AppResult<Response> {
    let list = lists::find_visible(id, me.user.id).await?;
    lists::finish_trip(&list, me.user.id, state.now()).await?;
    items_partial(&state, &me, id).await
}
