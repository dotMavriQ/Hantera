//! Accounts from the command line: Hantera has no sign-up page, people are invited.

use chrono::Duration;
use laravel::console::{Console, command};

use crate::domain::COLORS;
use crate::repo::{auth, users};

fn link(path: &str) -> String {
    format!("{}{path}", laravel::config().app.url.as_str().trim_end_matches('/'))
}

/// Invite someone: makes their account and prints a link (valid a week, once) where they set
/// a password.
#[command("hantera:invite")]
pub async fn invite(
    /// Their email address.
    email: String,
    /// Their name, as the team sees it.
    name: String,
    console: &mut Console,
) -> laravel::Result<()> {
    let now = crate::http::handlers::state().await?.now();
    let email = email.trim().to_lowercase();
    if users::by_email(&email).await?.is_some() {
        return Err(laravel::Error::msg(format!("{email} already has an account; use hantera:reset-link")));
    }
    let taken: Vec<String> = users::team().await?.into_iter().map(|u| u.color).collect();
    let color = COLORS.iter().find(|c| !taken.iter().any(|t| t == *c)).unwrap_or(&COLORS[0]);
    let user = users::create(&email, name.trim(), color, now).await?;
    let days = crate::http::handlers::auth::INVITE_VALID_DAYS;
    let token = auth::create_link(user.id, "invite", Duration::days(days), now).await?;
    console.info(format!(
        "Invite for {} (valid {days} days, once):\n{}",
        user.name,
        link(&format!("/reset/{token}"))
    ));
    Ok(())
}

/// Print a password reset link for someone (valid an hour, once).
#[command("hantera:reset-link")]
pub async fn reset_link(
    /// Their email address.
    email: String,
    console: &mut Console,
) -> laravel::Result<()> {
    let now = crate::http::handlers::state().await?.now();
    let email = email.trim().to_lowercase();
    let user = users::by_email(&email).await?.ok_or_else(|| laravel::Error::msg(format!("no account for {email}")))?;
    let token = auth::create_link(user.id, "reset", Duration::hours(1), now).await?;
    console.info(format!(
        "Reset link for {} (valid an hour, once):\n{}",
        user.name,
        link(&format!("/reset/{token}"))
    ));
    Ok(())
}

/// Delete someone's account and everything that is only theirs (shared cards and lists they
/// made go with it; their marks on others' lists stay, unattributed). Without `--yes` it only
/// says who it would delete.
#[command("hantera:delete-user")]
pub async fn delete_user(
    /// Their email address.
    email: String,
    /// Really delete.
    #[arg(long)]
    yes: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let email = email.trim().to_lowercase();
    let user = users::by_email(&email).await?.ok_or_else(|| laravel::Error::msg(format!("no account for {email}")))?;
    if !yes {
        console.info(format!(
            "Would delete {} <{}> (pid {}). Run again with --yes to delete.",
            user.name, user.email, user.pid
        ));
        return Ok(());
    }
    auth::end_sessions(user.id, None).await?;
    users::delete(user.id).await?;
    tracing::info!(pid = %user.pid, "user deleted");
    console.info(format!("Deleted {} <{}>.", user.name, user.email));
    Ok(())
}
