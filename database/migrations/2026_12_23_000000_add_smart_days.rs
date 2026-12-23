use laravel::db::{self, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    db::query!(tx, r#"
-- Smart days. A routine can be due more than once a day; a habit can have a daily goal
-- (separate from its cap, which stays a limit). Any routine or habit can say roughly when
-- in the day it happens. Nothing here depends on what a card is called.
ALTER TABLE cards ADD COLUMN per_day INTEGER CHECK (per_day IS NULL OR per_day BETWEEN 1 AND 50);
ALTER TABLE cards ADD COLUMN parts TEXT CHECK (parts IS NULL OR parts <> '');

-- How many reminders a day a person wants: off, gentle (2), normal (4) or firm (6).
ALTER TABLE notification_prefs ADD COLUMN nudges TEXT NOT NULL DEFAULT 'gentle'
    CHECK (nudges IN ('off','gentle','normal','firm'));

-- Which card a smart reminder was about: to see whether it was acted on, and to answer
-- its Done / Later / Skip buttons.
ALTER TABLE notifications ADD COLUMN card_id INTEGER REFERENCES cards(id) ON DELETE SET NULL;

-- "Later" and "Skip today" on a reminder: no reminders for that card until `until`
-- (a skip holds until the day rolls over).
CREATE TABLE nudge_holds (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    card_id INTEGER NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    day     TEXT    NOT NULL,
    until   TEXT,
    PRIMARY KEY (user_id, card_id, day)
);
"#)
    .unprepared()
    .await?;

    Ok(())
}
