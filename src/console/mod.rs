mod accounts;
mod import;
use laravel::schedule::{self, Schedule};

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    // Scheduled notifications, finished tasks moving to history, and housekeeping. Safe to run
    // any time; it works out what's due itself.
    schedule.call(tick).every_minute().name("hantera:tick").without_overlapping();
}

async fn tick() -> laravel::Result<()> {
    crate::push::scheduler::tick(&*crate::http::handlers::state().await?).await
}
