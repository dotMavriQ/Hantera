use laravel::db::{self, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    db::query!(tx, r#"
-- Simpler setup. A routine can come due "every N days after the last time", so cards
-- remember the last day they were done. A routine or task can carry a set time
-- (minutes after midnight) for a reminder that's always sent then.
ALTER TABLE cards ADD COLUMN last_done_on TEXT;
ALTER TABLE cards ADD COLUMN at_time INTEGER CHECK (at_time IS NULL OR at_time BETWEEN 0 AND 1439);

UPDATE cards SET last_done_on = (SELECT MAX(day) FROM completions WHERE completions.card_id = cards.id);
"#)
    .unprepared()
    .await?;

    Ok(())
}
