use laravel::db::{self, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    db::query!(tx, r#"
-- Hantera schema. Timestamps are UTC RFC 3339 text ("2026-12-11T10:00:00Z"), days are
-- "YYYY-MM-DD" in the household's calendar (after the rollover hour). The database enforces
-- what the old app only checked in code: kinds, ranges and one-row-per-day are constraints.


CREATE TABLE users (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    pid            TEXT    NOT NULL UNIQUE,
    email          TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    name           TEXT    NOT NULL CHECK (length(name) BETWEEN 1 AND 60),
    -- NULL until an invite is accepted. Bcrypt; Hantera 1's argon2 hashes are upgraded at sign-in.
    password       TEXT,
    remember_token TEXT,
    color          TEXT    NOT NULL DEFAULT 'aqua'
                   CHECK (color IN ('aqua','blue','purple','orange','yellow','red','green')),
    second_tab     TEXT    NOT NULL DEFAULT 'week' CHECK (second_tab IN ('week','lists')),
    card_prefs     TEXT    NOT NULL DEFAULT '{{}}' CHECK (json_valid(card_prefs)),
    timezone       TEXT    NOT NULL DEFAULT 'Europe/Lisbon',
    avatar         BLOB,
    avatar_version TEXT,
    created_at     TEXT    NOT NULL,
    updated_at     TEXT    NOT NULL
);

-- One-time links: password resets and invites. Only the hash is stored.
CREATE TABLE auth_tokens (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    purpose    TEXT    NOT NULL CHECK (purpose IN ('reset','invite')),
    token_hash TEXT    NOT NULL UNIQUE,
    created_at TEXT    NOT NULL,
    expires_at TEXT    NOT NULL,
    used_at    TEXT
);

-- Who did what to the account: sign-ins, password changes, devices, exports.
CREATE TABLE audit_log (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id    INTEGER REFERENCES users(id) ON DELETE SET NULL,
    event      TEXT    NOT NULL,
    ip         TEXT    NOT NULL DEFAULT '',
    detail     TEXT    NOT NULL DEFAULT '',
    at         TEXT    NOT NULL
);
CREATE INDEX idx_audit_user ON audit_log(user_id, at);

CREATE TABLE cards (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind        TEXT    NOT NULL CHECK (kind IN ('routine','habit','task')),
    title       TEXT    NOT NULL CHECK (length(title) BETWEEN 1 AND 120),
    notes       TEXT    CHECK (notes IS NULL OR length(notes) <= 1000),
    difficulty  INTEGER NOT NULL CHECK (difficulty BETWEEN 1 AND 5),
    shared      INTEGER NOT NULL DEFAULT 0 CHECK (shared IN (0,1)),
    recurrence  TEXT    CHECK (recurrence IS NULL OR json_valid(recurrence)),
    start_on    TEXT,
    due_on      TEXT,
    daily_cap   INTEGER CHECK (daily_cap IS NULL OR daily_cap BETWEEN 1 AND 50),
    emoji       TEXT,
    emoji_hue   INTEGER CHECK (emoji_hue IS NULL OR emoji_hue BETWEEN 0 AND 359),
    position    INTEGER NOT NULL DEFAULT 0,
    archived_at TEXT,
    deleted_at  TEXT,
    created_at  TEXT    NOT NULL,
    updated_at  TEXT    NOT NULL,
    -- A routine always has a rule and a start; nothing else has either.
    CHECK ((kind = 'routine') = (recurrence IS NOT NULL AND start_on IS NOT NULL)),
    CHECK (kind = 'task' OR due_on IS NULL),
    CHECK (kind = 'habit' OR daily_cap IS NULL)
);
CREATE INDEX idx_cards_user ON cards(user_id);

CREATE TABLE subtasks (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    card_id    INTEGER NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    title      TEXT    NOT NULL CHECK (length(title) BETWEEN 1 AND 120),
    done       INTEGER NOT NULL DEFAULT 0 CHECK (done IN (0,1)),
    done_by    INTEGER REFERENCES users(id) ON DELETE SET NULL,
    done_at    TEXT,
    position   INTEGER NOT NULL DEFAULT 0,
    created_at TEXT    NOT NULL,
    updated_at TEXT    NOT NULL
);
CREATE INDEX idx_subtasks_card ON subtasks(card_id, position);

-- A task, as it was when it was finished and its day had rolled over.
CREATE TABLE done_tasks (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title           TEXT    NOT NULL,
    notes           TEXT,
    difficulty      INTEGER NOT NULL CHECK (difficulty BETWEEN 1 AND 5),
    shared          INTEGER NOT NULL CHECK (shared IN (0,1)),
    emoji           TEXT,
    emoji_hue       INTEGER,
    due_on          TEXT,
    subtasks        TEXT    CHECK (subtasks IS NULL OR json_valid(subtasks)),
    card_created_at TEXT,
    done_on         TEXT    NOT NULL,
    created_at      TEXT    NOT NULL
);

-- One row per person, card and day. A habit's taps add to `count`; `points` is what they earned.
CREATE TABLE completions (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    card_id      INTEGER REFERENCES cards(id) ON DELETE SET NULL,
    done_task_id INTEGER REFERENCES done_tasks(id) ON DELETE CASCADE,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    day          TEXT    NOT NULL,
    count        INTEGER NOT NULL CHECK (count >= 1),
    points       INTEGER NOT NULL CHECK (points >= 0),
    created_at   TEXT    NOT NULL,
    updated_at   TEXT    NOT NULL
);
CREATE UNIQUE INDEX idx_completions_card_user_day ON completions(card_id, user_id, day);
CREATE INDEX idx_completions_day ON completions(day);
CREATE INDEX idx_completions_done_task ON completions(done_task_id);

-- Every single tap, with its time: what the time-of-day and weekday stats are made of.
-- (Completions only keep the first tap's time.) Undo removes the latest tap.
CREATE TABLE taps (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    card_id    INTEGER REFERENCES cards(id) ON DELETE SET NULL,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    day        TEXT    NOT NULL,
    points     INTEGER NOT NULL,
    at         TEXT    NOT NULL
);
CREATE INDEX idx_taps_user_day ON taps(user_id, day);
CREATE INDEX idx_taps_card_day ON taps(card_id, day);

CREATE TABLE lists (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title      TEXT    NOT NULL CHECK (length(title) BETWEEN 1 AND 80),
    kind       TEXT    NOT NULL CHECK (kind IN ('shopping','wish')),
    shared     INTEGER NOT NULL DEFAULT 1 CHECK (shared IN (0,1)),
    emoji      TEXT,
    emoji_hue  INTEGER CHECK (emoji_hue IS NULL OR emoji_hue BETWEEN 0 AND 359),
    version    INTEGER NOT NULL DEFAULT 1,
    position   INTEGER NOT NULL DEFAULT 0,
    deleted_at TEXT,
    created_at TEXT    NOT NULL,
    updated_at TEXT    NOT NULL
);

CREATE TABLE list_items (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    list_id    INTEGER NOT NULL REFERENCES lists(id) ON DELETE CASCADE,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title      TEXT    NOT NULL CHECK (length(title) BETWEEN 1 AND 120),
    quantity   TEXT,
    note       TEXT,
    link       TEXT    CHECK (link IS NULL OR link LIKE 'http://%' OR link LIKE 'https://%'),
    emoji      TEXT,
    state      TEXT    NOT NULL DEFAULT 'open' CHECK (state IN ('open','got','missing')),
    missed     INTEGER NOT NULL DEFAULT 0 CHECK (missed IN (0,1)),
    state_at   TEXT,
    state_by   INTEGER REFERENCES users(id) ON DELETE SET NULL,
    position   INTEGER NOT NULL DEFAULT 0,
    created_at TEXT    NOT NULL,
    updated_at TEXT    NOT NULL
);
CREATE INDEX idx_list_items_list ON list_items(list_id, position);

-- Finished shopping trips, for the list stats.
CREATE TABLE trips (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    list_id  INTEGER NOT NULL REFERENCES lists(id) ON DELETE CASCADE,
    user_id  INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    got      INTEGER NOT NULL,
    missing  INTEGER NOT NULL,
    at       TEXT    NOT NULL
);

-- ── Push notifications ───────────────────────────────────────────────────
CREATE TABLE push_subscriptions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    endpoint        TEXT    NOT NULL UNIQUE,
    p256dh          TEXT    NOT NULL,
    auth            TEXT    NOT NULL,
    user_agent      TEXT    NOT NULL DEFAULT '',
    created_at      TEXT    NOT NULL,
    last_success_at TEXT,
    last_error      TEXT,
    failures        INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_push_user ON push_subscriptions(user_id);

CREATE TABLE notification_prefs (
    user_id        INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    morning        INTEGER NOT NULL DEFAULT 1 CHECK (morning IN (0,1)),
    morning_hour   INTEGER NOT NULL DEFAULT 8 CHECK (morning_hour BETWEEN 0 AND 23),
    evening        INTEGER NOT NULL DEFAULT 1 CHECK (evening IN (0,1)),
    evening_hour   INTEGER NOT NULL DEFAULT 20 CHECK (evening_hour BETWEEN 0 AND 23),
    tasks_due      INTEGER NOT NULL DEFAULT 1 CHECK (tasks_due IN (0,1)),
    team_activity  INTEGER NOT NULL DEFAULT 0 CHECK (team_activity IN (0,1)),
    list_activity  INTEGER NOT NULL DEFAULT 1 CHECK (list_activity IN (0,1)),
    weekly_recap   INTEGER NOT NULL DEFAULT 1 CHECK (weekly_recap IN (0,1)),
    quiet_start    INTEGER NOT NULL DEFAULT 22 CHECK (quiet_start BETWEEN 0 AND 23),
    quiet_end      INTEGER NOT NULL DEFAULT 7 CHECK (quiet_end BETWEEN 0 AND 23)
);

-- Every notification that was sent (or deliberately skipped), keyed so the scheduler can
-- run as often as it likes, and restart whenever, without ever sending one twice.
CREATE TABLE notifications (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind       TEXT    NOT NULL,
    dedupe_key TEXT    NOT NULL,
    title      TEXT    NOT NULL,
    body       TEXT    NOT NULL,
    url        TEXT    NOT NULL DEFAULT '/',
    status     TEXT    NOT NULL CHECK (status IN ('queued','sent','partial','failed','no_devices','quiet')),
    delivered  INTEGER NOT NULL DEFAULT 0,
    created_at TEXT    NOT NULL,
    UNIQUE (user_id, kind, dedupe_key)
);
CREATE INDEX idx_notifications_user ON notifications(user_id, created_at);

-- Small key/value store for server state (the VAPID key pair, the schema's import source).
CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#)
    .unprepared()
    .await?;

    Ok(())
}
