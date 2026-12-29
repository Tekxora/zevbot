//! The tables, and how a database from an older version is brought up to date.

use rusqlite::{Connection, Result};

const SETTINGS: &str = "
    PRAGMA foreign_keys = ON;
    PRAGMA journal_mode = WAL;
    PRAGMA synchronous = NORMAL;
    PRAGMA busy_timeout = 5000;";

const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS provider_usage (day TEXT PRIMARY KEY, input INTEGER NOT NULL, output INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS bot_sections (id TEXT PRIMARY KEY, name TEXT NOT NULL);

    CREATE TABLE IF NOT EXISTS bots (
        id TEXT PRIMARY KEY, created_at INTEGER NOT NULL, primary_bot INTEGER NOT NULL DEFAULT 0,
        name TEXT NOT NULL, shape TEXT NOT NULL, color TEXT NOT NULL,
        harness TEXT NOT NULL, model TEXT, session_id TEXT,
        unread INTEGER NOT NULL DEFAULT 0
    );

    CREATE TABLE IF NOT EXISTS messages (
        id INTEGER PRIMARY KEY AUTOINCREMENT, created_at INTEGER NOT NULL,
        bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
        role TEXT NOT NULL, status TEXT, error INTEGER NOT NULL DEFAULT 0,
        text TEXT NOT NULL, question TEXT
    );
    CREATE INDEX IF NOT EXISTS messages_bot ON messages(bot_id, id);

    CREATE TABLE IF NOT EXISTS routines (
        id TEXT PRIMARY KEY, created_at INTEGER NOT NULL, last_run_at INTEGER,
        bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
        name TEXT NOT NULL, cron TEXT NOT NULL, instruction TEXT NOT NULL,
        enabled INTEGER NOT NULL DEFAULT 1
    );

    CREATE TABLE IF NOT EXISTS delegations (
        id INTEGER PRIMARY KEY AUTOINCREMENT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, finished_at INTEGER,
        from_bot TEXT NOT NULL, to_bot TEXT NOT NULL, peer_msg INTEGER NOT NULL, card_msg INTEGER,
        task TEXT NOT NULL, status TEXT NOT NULL, summary TEXT
    );
    CREATE INDEX IF NOT EXISTS delegations_peer ON delegations(peer_msg);
    CREATE INDEX IF NOT EXISTS delegations_open ON delegations(status, id);";

/// Columns that came later: table, column and its definition. New ones go at the end.
const LATER: [(&str, &str, &str); 6] = [
    ("messages", "from_bot", "TEXT"),
    ("messages", "pinned", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "reaction", "TEXT"),
    ("bots", "effort", "TEXT"),
    ("bots", "pinned", "INTEGER NOT NULL DEFAULT 0"),
    ("bots", "section_id", "TEXT REFERENCES bot_sections(id) ON DELETE SET NULL"),
];

/// Makes the database ready for this version. Running it again changes nothing.
pub fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(SETTINGS)?;
    db.execute_batch(TABLES)?;
    for (table, column, definition) in LATER {
        let there: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name = ?)", [table, column], |row| row.get(0))?;
        if !there {
            db.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"))?;
        }
    }
    // Harness sessions from before conversations could move between models are started anew, once.
    db.execute_batch(
        "BEGIN;
         UPDATE bots SET session_id = NULL WHERE NOT EXISTS (SELECT 1 FROM preferences WHERE key = 'conversation_handoff_v1');
         INSERT OR IGNORE INTO preferences VALUES ('conversation_handoff_v1', 'ready');
         COMMIT;",
    )?;
    let features = [
        crate::planner::init, crate::article_planner::init, crate::studio::init, crate::reports::init,
        crate::bookmarks::init, crate::voice::init, crate::video_qa::init, crate::projects::init,
        crate::ads::init, crate::websites::init, crate::queue::init, crate::agents::init, crate::storage::init,
    ];
    features.into_iter().try_for_each(|init| init(db))
}
