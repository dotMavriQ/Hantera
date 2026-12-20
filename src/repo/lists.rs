//! Shopping lists and wishlists.

use serde::Deserialize;

use laravel::db::{self, FromRow};

use crate::{
    support::At,
    domain::text,
    support::{AppError, AppResult},
};

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct List {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
    pub kind: String,
    pub shared: bool,
    pub emoji: Option<String>,
    pub emoji_hue: Option<i64>,
    pub version: i64,
    pub created_at: At,
}

impl List {
    #[must_use]
    pub fn is_wish(&self) -> bool {
        self.kind == "wish"
    }

    #[must_use]
    pub fn emoji(&self) -> &str {
        self.emoji
            .as_deref()
            .unwrap_or(if self.is_wish() { "🎁" } else { "🛒" })
    }

    #[must_use]
    pub fn hue(&self) -> i64 {
        self.emoji_hue.unwrap_or(0).rem_euclid(360)
    }
}


#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct Item {
    pub id: i64,
    pub list_id: i64,
    pub user_id: i64,
    pub title: String,
    pub quantity: Option<String>,
    pub note: Option<String>,
    pub link: Option<String>,
    pub emoji: Option<String>,
    pub state: String,
    pub missed: bool,
    pub state_at: Option<At>,
    pub state_by: Option<i64>,
    pub position: i64,
    pub created_at: At,
}


#[derive(Debug, Default, Deserialize)]
pub struct ListForm {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub shared: Option<String>,
    #[serde(default)]
    pub emoji: Option<String>,
    #[serde(default)]
    pub emoji_hue: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ItemForm {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub quantity: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub emoji: Option<String>,
}

/// # Errors
/// On a database error.
pub async fn visible_to(user_id: i64) -> AppResult<Vec<List>> {
    Ok(db::query!("SELECT id, user_id, title, kind, shared, emoji, emoji_hue, version, created_at FROM lists WHERE deleted_at IS NULL AND (user_id = {user_id} OR shared = 1) ORDER BY position, id").select_as().await?)
}

/// # Errors
/// `NotFound` when it's gone or private to someone else.
pub async fn find_visible(id: i64, user_id: i64) -> AppResult<List> {
    db::query!("SELECT id, user_id, title, kind, shared, emoji, emoji_hue, version, created_at FROM lists WHERE id = {id} AND deleted_at IS NULL AND (user_id = {user_id} OR shared = 1)").select_one_as().await?
    .ok_or_else(|| AppError::NotFound.into())
}

/// # Errors
/// On a database error.
pub async fn version(id: i64) -> AppResult<i64> {
    Ok(db::query!("SELECT version FROM lists WHERE id = {id}").select_one_as().await.and_then(|row| row.ok_or_else(|| crate::support::AppError::NotFound.into()))?)
}

/// # Errors
/// When the name is empty.
pub async fn create(
    user_id: i64,
    f: &ListForm,
    now: At,
) -> AppResult<List> {
    let title =
        text::title(&f.title, 80).ok_or_else(|| AppError::invalid("A list needs a name."))?;
    let kind = if f.kind.as_deref() == Some("wish") {
        "wish"
    } else {
        "shopping"
    };
    let emoji = text::emoji(f.emoji.as_deref());
    let id: i64 = { let b3 = f.shared.is_some(); let b5 = if emoji.is_some() { text::hue(f.emoji_hue.as_deref()) } else { None }; db::query!("INSERT INTO lists (user_id, title, kind, shared, emoji, emoji_hue, position, created_at, updated_at) VALUES ({user_id},{title},{kind},{b3},{emoji},{b5},(SELECT COALESCE(MAX(position), -1) + 1 FROM lists),{now},{now}) RETURNING id").insert_returning_as().await.and_then(|row| row.ok_or_else(|| crate::support::AppError::NotFound.into())) }?;
    find_visible(id, user_id).await
}

/// Renames the list and changes its emoji (anyone who can see it); sharing only for the owner.
///
/// # Errors
/// When the name is empty.
pub async fn update(
    list: &List,
    f: &ListForm,
    can_share: bool,
    now: At,
) -> AppResult<()> {
    let title =
        text::title(&f.title, 80).ok_or_else(|| AppError::invalid("A list needs a name."))?;
    let emoji = text::emoji(f.emoji.as_deref());
    { let b2 = if emoji.is_some() { text::hue(f.emoji_hue.as_deref()) } else { None }; let b3 = if can_share { f.shared.is_some() } else { list.shared }; db::query!("UPDATE lists SET title = {title}, emoji = {emoji}, emoji_hue = {b2}, shared = {b3}, version = version + 1, updated_at = {now} WHERE id = {list.id}").update().await }?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn delete(id: i64, now: At) -> AppResult<()> {
    db::query!("UPDATE lists SET deleted_at = {now}, updated_at = {now} WHERE id = {id}").update().await?;
    Ok(())
}

async fn touch(tx: &mut db::Transaction<'_>, id: i64, now: At) -> AppResult<()> {
    db::query!(tx, "UPDATE lists SET version = version + 1, updated_at = {now} WHERE id = {id}").update().await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn items(list_id: i64) -> AppResult<Vec<Item>> {
    Ok(
        db::query!("SELECT id, list_id, user_id, title, quantity, note, link, emoji, state, missed, state_at, state_by, position, created_at FROM list_items WHERE list_id = {list_id} ORDER BY position, id").select_as().await?,
    )
}

/// Item counts per list: (list id, open, total).
///
/// # Errors
/// On a database error.
pub async fn counts() -> AppResult<Vec<(i64, i64, i64)>> {
    Ok(db::query!("SELECT list_id, SUM(state != 'got'), COUNT(*) FROM list_items GROUP BY list_id").select_as().await?)
}

/// Item `id`, but only on `list_id`.
///
/// # Errors
/// `NotFound` otherwise.
pub async fn item(list_id: i64, id: i64) -> AppResult<Item> {
    db::query!("SELECT id, list_id, user_id, title, quantity, note, link, emoji, state, missed, state_at, state_by, position, created_at FROM list_items WHERE id = {id} AND list_id = {list_id}").select_one_as().await?
        .ok_or_else(|| AppError::NotFound.into())
}

/// Adds an item to the top. "2 milk" becomes two of milk.
///
/// # Errors
/// When the name is empty.
pub async fn add_item(
    list: &List,
    user_id: i64,
    f: &ItemForm,
    now: At,
) -> AppResult<i64> {
    let (title, parsed) = text::split_quantity(&f.title);
    let title =
        text::title(&title, 120).ok_or_else(|| AppError::invalid("An item needs a name."))?;
    let mut tx = crate::support::begin_write().await?;
    let top: i64 = db::query!(&mut tx, "SELECT COALESCE(MIN(position), 1) - 1 FROM list_items WHERE list_id = {list.id}").select_one_as().await.and_then(|row| row.ok_or_else(|| crate::support::AppError::NotFound.into()))?;
    let id: i64 = { let b3 = text::clip(f.quantity.as_deref(), 20).or(parsed); let b4 = text::clip(f.note.as_deref(), 1000); let b5 = text::link(f.link.as_deref()); let b6 = text::emoji(f.emoji.as_deref()); db::query!(&mut tx, "INSERT INTO list_items (list_id, user_id, title, quantity, note, link, emoji, position, created_at, updated_at) VALUES ({list.id},{user_id},{title},{b3},{b4},{b5},{b6},{top},{now},{now}) RETURNING id").insert_returning_as().await.and_then(|row| row.ok_or_else(|| crate::support::AppError::NotFound.into())) }?;
    touch(&mut tx, list.id, now).await?;
    tx.commit().await?;
    Ok(id)
}

/// # Errors
/// When the name is empty.
pub async fn edit_item(
    item: &Item,
    f: &ItemForm,
    now: At,
) -> AppResult<()> {
    let title =
        text::title(&f.title, 120).ok_or_else(|| AppError::invalid("An item needs a name."))?;
    let mut tx = crate::support::begin_write().await?;
    { let b1 = text::clip(f.quantity.as_deref(), 20); let b2 = text::clip(f.note.as_deref(), 1000); let b3 = text::link(f.link.as_deref()); let b4 = text::emoji(f.emoji.as_deref()); db::query!(&mut tx, "UPDATE list_items SET title = {title}, quantity = {b1}, note = {b2}, link = {b3}, emoji = {b4}, updated_at = {now} WHERE id = {item.id}").update().await }?;
    touch(&mut tx, item.list_id, now).await?;
    tx.commit().await?;
    Ok(())
}

/// Sets the state outright (not a toggle), so two people tapping at once agree.
///
/// # Errors
/// For an unknown state.
pub async fn set_state(
    item: &Item,
    state: &str,
    user_id: i64,
    now: At,
) -> AppResult<()> {
    if !matches!(state, "open" | "got" | "missing") {
        return Err(AppError::invalid("Unknown state.").into());
    }
    let open = state == "open";
    let mut tx = crate::support::begin_write().await?;
    { let b1 = (!open).then_some(now); let b2 = (!open).then_some(user_id); db::query!(&mut tx, "UPDATE list_items SET state = {state}, state_at = {b1}, state_by = {b2}, updated_at = {now} WHERE id = {item.id}").update().await }?;
    touch(&mut tx, item.list_id, now).await?;
    tx.commit().await?;
    Ok(())
}

/// # Errors
/// On a database error.
pub async fn remove_item(item: &Item, now: At) -> AppResult<()> {
    let mut tx = crate::support::begin_write().await?;
    db::query!(&mut tx, "DELETE FROM list_items WHERE id = {item.id}").delete().await?;
    touch(&mut tx, item.list_id, now).await?;
    tx.commit().await?;
    Ok(())
}

/// The end of a shopping trip: clears everything got, and puts what couldn't be found back
/// on top, flagged. Records the trip for the stats. Returns (got, missing).
///
/// # Errors
/// On a database error.
pub async fn finish_trip(
    list: &List,
    user_id: i64,
    now: At,
) -> AppResult<(i64, i64)> {
    let mut tx = crate::support::begin_write().await?;
    let (got, missing): (i64, i64) = db::query!(&mut tx, "SELECT COALESCE(SUM(state = 'got'), 0), COALESCE(SUM(state = 'missing'), 0) FROM list_items WHERE list_id = {list.id}").select_one_as().await.and_then(|row| row.ok_or_else(|| crate::support::AppError::NotFound.into()))?;
    if got + missing == 0 {
        tx.rollback().await?;
        return Ok((0, 0));
    }
    db::query!(&mut tx, "DELETE FROM list_items WHERE list_id = {list.id} AND state = 'got'").delete().await?;
    db::query!(&mut tx, "UPDATE list_items SET missed = 0 WHERE list_id = {list.id}").update().await?;
    db::query!(&mut tx, "UPDATE list_items SET state = 'open', missed = 1, state_at = NULL, state_by = NULL, updated_at = {now} WHERE list_id = {list.id} AND state = 'missing'").update().await?;
    if !list.is_wish() {
        db::query!(&mut tx, "INSERT INTO trips (list_id, user_id, got, missing, at) VALUES ({list.id},{user_id},{got},{missing},{now})").insert().await?;
    }
    touch(&mut tx, list.id, now).await?;
    tx.commit().await?;
    Ok((got, missing))
}

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct Trip {
    pub list_id: i64,
    pub user_id: i64,
    pub got: i64,
    pub missing: i64,
    pub at: At,
}

/// Trips on lists `user_id` can see.
///
/// # Errors
/// On a database error.
pub async fn trips(user_id: i64) -> AppResult<Vec<Trip>> {
    Ok(db::query!("SELECT t.list_id, t.user_id, t.got, t.missing, t.at FROM trips t JOIN lists l ON l.id = t.list_id WHERE l.deleted_at IS NULL AND (l.user_id = {user_id} OR l.shared = 1) ORDER BY t.at").select_as().await?)
}
