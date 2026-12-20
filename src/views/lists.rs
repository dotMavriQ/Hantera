//! Lists and their items, grouped the way a shopping trip goes.

use std::collections::HashMap;


use super::{owner_name, Member};
use crate::{
    models::User,
    domain::{day, text},
    support::{AppError, AppResult},
    repo::{
        lists::{self, Item, List},
        users,
    },
};

#[derive(Debug, Clone, serde::Serialize)]
pub struct ListSummary {
    pub id: i64,
    pub title: String,
    pub emoji: String,
    pub hue: i64,
    pub wish: bool,
    pub shared: bool,
    pub owner: String,
    pub open: i64,
    pub total: i64,
}

/// # Errors
/// On a database error.
pub async fn summaries(me: &User) -> AppResult<Vec<ListSummary>> {
    let team = users::team().await?;
    let counts: HashMap<i64, (i64, i64)> = lists::counts()
        .await?
        .into_iter()
        .map(|(id, o, t)| (id, (o, t)))
        .collect();
    Ok(lists::visible_to(me.id)
        .await?
        .into_iter()
        .map(|l| {
            let (open, total) = counts.get(&l.id).copied().unwrap_or((0, 0));
            ListSummary {
                id: l.id,
                title: l.title.clone(),
                emoji: l.emoji().to_string(),
                hue: l.hue(),
                wish: l.is_wish(),
                shared: l.shared,
                owner: owner_name(&team, l.user_id, me.id),
                open,
                total,
            }
        })
        .collect())
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(remote = "Self")]
pub struct ItemView {
    pub id: i64,
    pub title: String,
    pub quantity: Option<String>,
    pub note: Option<String>,
    pub link: Option<String>,
    pub link_host: Option<String>,
    pub emoji: Option<String>,
    pub state: &'static str,
    pub missed: bool,
    pub by: Option<Member>,
    pub at: String,
}

impl ItemView {
    #[must_use]
    pub fn tap_state(&self) -> &'static str {
        if self.state == "got" {
            "open"
        } else {
            "got"
        }
    }

    #[must_use]
    pub fn hold_state(&self) -> &'static str {
        if self.state == "missing" {
            "open"
        } else {
            "missing"
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(remote = "Self")]
pub struct ListInfo {
    pub id: i64,
    pub title: String,
    pub emoji: String,
    pub hue: i64,
    pub emoji_set: String,
    pub wish: bool,
    pub shared: bool,
    pub owner: String,
    pub is_owner: bool,
    pub version: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(remote = "Self")]
pub struct Items {
    pub list: ListInfo,
    pub open: Vec<ItemView>,
    pub missing: Vec<ItemView>,
    pub got: Vec<ItemView>,
}

impl ListInfo {
    #[must_use]
    pub fn share_note(&self) -> String {
        format!("Only {} can change who sees this list.", self.owner)
    }
}

impl Items {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.open.is_empty() && self.missing.is_empty() && self.got.is_empty()
    }

    /// The "Done shopping" confirmation, in words.
    #[must_use]
    pub fn finish_question(&self) -> String {
        let (g, m) = (self.got.len(), self.missing.len());
        if self.list.wish {
            return format!(
                "Clear the {g} got {}?",
                if g == 1 { "wish" } else { "wishes" }
            );
        }
        let mut q = format!(
            "Done shopping? {g} got {}",
            if g == 1 { "item clears" } else { "items clear" }
        );
        if m > 0 {
            q.push_str(&format!(
                ", and {m} you couldn't find {} back on the list",
                if m == 1 { "goes" } else { "go" }
            ));
        }
        q.push('.');
        q
    }

    #[must_use]
    pub fn find(&self, id: i64) -> Option<&ItemView> {
        self.open
            .iter()
            .chain(&self.missing)
            .chain(&self.got)
            .find(|i| i.id == id)
    }
}

/// # Errors
/// On a database error.
pub async fn load(me: &User, list: &List) -> AppResult<Items> {
    let team = users::team().await?;
    let members: HashMap<i64, Member> = team.iter().map(|u| (u.id, Member::from(u))).collect();
    let tz = me.tz();
    let mut view = Items {
        list: ListInfo {
            id: list.id,
            title: list.title.clone(),
            emoji: list.emoji().to_string(),
            hue: list.hue(),
            emoji_set: list.emoji.clone().unwrap_or_default(),
            wish: list.is_wish(),
            shared: list.shared,
            owner: owner_name(&team, list.user_id, me.id),
            is_owner: list.user_id == me.id,
            version: list.version,
        },
        open: vec![],
        missing: vec![],
        got: vec![],
    };
    for item in lists::items(list.id).await? {
        let v = item_view(&item, &members, tz);
        match item.state.as_str() {
            "got" => view.got.push(v),
            "missing" => view.missing.push(v),
            _ => view.open.push(v),
        }
    }
    // Things missed last trip come first: they're the ones most likely to be forgotten again.
    view.open.sort_by_key(|i| !i.missed);
    Ok(view)
}

fn item_view(item: &Item, members: &HashMap<i64, Member>, tz: chrono_tz::Tz) -> ItemView {
    ItemView {
        id: item.id,
        title: item.title.clone(),
        quantity: item.quantity.clone(),
        note: item.note.clone(),
        link_host: item.link.as_deref().and_then(text::link_host),
        link: item.link.clone(),
        emoji: item.emoji.clone(),
        state: match item.state.as_str() {
            "got" => "got",
            "missing" => "missing",
            _ => "open",
        },
        missed: item.missed,
        by: item.state_by.and_then(|id| members.get(&id).cloned()),
        at: item
            .state_at
            .map(|t| day::clock_time(t, tz))
            .unwrap_or_default(),
    }
}

/// One item for its sheet.
///
/// # Errors
/// `NotFound` when it isn't on the list.
pub async fn item(
    me: &User,
    list: &List,
    id: i64,
) -> AppResult<(ListInfo, ItemView)> {
    let items = load(me, list).await?;
    let item = items.find(id).cloned().ok_or(AppError::NotFound)?;
    Ok((items.list, item))
}

crate::computed!(ListInfo { share_note });

crate::computed!(ItemView { tap_state, hold_state });

crate::computed!(Items { finish_question });
