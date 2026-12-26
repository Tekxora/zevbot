//! What ZevBot remembers in SQLite: bots, messages, routines, work handed around and settings.
//! There is one connection behind a lock, and nothing holds it for long. The tables themselves are
//! in `schema`; features with tables of their own (planner, ads, articles) bring them along.

mod schema;

use rusqlite::types::{ToSql, Value as Cell};
use rusqlite::{Connection, OptionalExtension, Params, Result, Row, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Something kept as one row of a table.
trait Record: Sized {
    fn read(row: &Row) -> Result<Self>;
}

/// A bot, as the web app and the apps see it.
#[derive(Clone, Serialize)]
pub struct Bot {
    pub id: String,
    pub name: String,
    /// The face in the list: a color and one of the shapes the web app draws.
    pub shape: String,
    pub color: String,
    /// The main bot, which runs the others and cannot be deleted.
    pub primary: bool,
    /// The program that thinks for it, with the owner's choice of model and effort.
    pub harness: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Where the harness left off.
    #[serde(skip)]
    pub session_id: Option<String>,
    pub pinned: bool,
    pub unread: bool,
    pub section_id: Option<String>,
    pub created_at: i64,
}

impl Record for Bot {
    fn read(row: &Row) -> Result<Self> {
        let (id, name) = (row.get("id")?, row.get("name")?);
        let (shape, color) = (row.get("shape")?, row.get("color")?);
        let (harness, model, effort) = (row.get("harness")?, row.get("model")?, row.get("effort")?);
        let (primary, pinned, unread) = (row.get("primary_bot")?, row.get("pinned")?, row.get("unread")?);
        let (session_id, section_id, created_at) = (row.get("session_id")?, row.get("section_id")?, row.get("created_at")?);
        Ok(Self { id, name, shape, color, primary, harness, model, effort, session_id, pinned, unread, section_id, created_at })
    }
}

/// One entry of a chat.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: i64,
    pub bot_id: String,
    /// Who or what wrote it: "user" and "bot" for the talk with the owner, "routine" for a
    /// scheduled task, "peer" and "reply" for talk between bots, and a few kinds of card.
    pub role: String,
    /// The other bot, in talk between bots.
    pub from_bot: Option<String>,
    pub text: String,
    /// The card that goes with it: a question with its options, an approval, a plan.
    pub question: Option<Value>,
    pub error: bool,
    /// How far work on it is: "routing", "queued", "running" or "done". Only for tasks.
    #[serde(skip)]
    pub status: Option<String>,
    /// Pinned by the owner (shown at the top of the chat).
    pub pinned: bool,
    /// The emoji the owner put on it.
    pub reaction: Option<String>,
    /// The owner's view of a message with sandbox paths (see `crate::shown`); never stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown: Option<Value>,
    #[serde(rename = "at")]
    pub created_at: i64,
}

impl Record for Message {
    fn read(row: &Row) -> Result<Self> {
        let card = row.get::<_, Option<String>>("question")?;
        let (id, bot_id, role, from_bot) = (row.get("id")?, row.get("bot_id")?, row.get("role")?, row.get("from_bot")?);
        let (text, error, status, created_at) = (row.get("text")?, row.get("error")?, row.get("status")?, row.get("created_at")?);
        let (pinned, reaction) = (row.get("pinned")?, row.get("reaction")?);
        let question = card.as_deref().and_then(|card| serde_json::from_str(card).ok());
        Ok(Self { id, bot_id, role, from_bot, text, question, error, status, pinned, reaction, shown: None, created_at })
    }
}

/// A task a bot does again and again.
#[derive(Clone, Serialize)]
pub struct Routine {
    pub id: String,
    pub bot_id: String,
    pub enabled: bool,
    pub name: String,
    /// When (see `crate::cron`) and what.
    pub cron: String,
    pub instruction: String,
    pub created_at: i64,
    pub last_run_at: Option<i64>,
}

impl Record for Routine {
    fn read(row: &Row) -> Result<Self> {
        let (id, bot_id, enabled) = (row.get("id")?, row.get("bot_id")?, row.get("enabled")?);
        let (name, cron, instruction) = (row.get("name")?, row.get("cron")?, row.get("instruction")?);
        let (created_at, last_run_at) = (row.get("created_at")?, row.get("last_run_at")?);
        Ok(Self { id, bot_id, enabled, name, cron, instruction, created_at, last_run_at })
    }
}

/// Work one team bot handed to another (see `crate::delegation`).
#[derive(Clone, Serialize)]
pub struct Delegation {
    pub id: i64,
    #[serde(rename = "fromBot")]
    pub from_bot: String,
    #[serde(rename = "toBot")]
    pub to_bot: String,
    /// The task message in the teammate's chat.
    #[serde(skip)]
    pub peer_msg: i64,
    /// The live card in the asker's chat.
    #[serde(rename = "cardId")]
    pub card_msg: Option<i64>,
    pub task: String,
    /// "queued" | "running" | "done" | "failed" | "stopped"
    pub status: String,
    pub summary: Option<String>,
    #[serde(rename = "at")]
    pub created_at: i64,
    #[serde(rename = "updatedAt")]
    pub updated_at: i64,
    #[serde(rename = "finishedAt")]
    pub finished_at: Option<i64>,
}

impl Record for Delegation {
    fn read(row: &Row) -> Result<Self> {
        let (id, from_bot, to_bot, task) = (row.get("id")?, row.get("from_bot")?, row.get("to_bot")?, row.get("task")?);
        let (peer_msg, card_msg) = (row.get("peer_msg")?, row.get("card_msg")?);
        let (status, summary) = (row.get("status")?, row.get("summary")?);
        let (created_at, updated_at, finished_at) = (row.get("created_at")?, row.get("updated_at")?, row.get("finished_at")?);
        Ok(Self { id, from_bot, to_bot, peer_msg, card_msg, task, status, summary, created_at, updated_at, finished_at })
    }
}

/// A change to a bot: what is None stays, and Some(None) empties a field.
#[derive(Default)]
pub struct BotPatch {
    pub name: Option<String>,
    pub shape: Option<String>,
    pub color: Option<String>,
    pub harness: Option<String>,
    pub model: Option<Option<String>>,
    pub effort: Option<Option<String>>,
    pub session_id: Option<Option<String>>,
    pub section_id: Option<Option<String>>,
    pub pinned: Option<bool>,
    pub unread: Option<bool>,
}

/// The columns of an UPDATE that really change.
#[derive(Default)]
struct Changes(Vec<&'static str>, Vec<Cell>);

impl Changes {
    fn put(mut self, column: &'static str, value: Option<impl Into<Cell>>) -> Self {
        if let Some(value) = value {
            self.0.push(column);
            self.1.push(value.into());
        }
        self
    }

    /// Writes them in one statement, so that a reader never sees half of a change.
    fn save(mut self, db: &Db, table: &str, id: &str) {
        if self.0.is_empty() {
            return;
        }
        let columns: Vec<String> = self.0.iter().map(|column| format!("{column} = ?")).collect();
        self.1.push(id.to_owned().into());
        db.write(&format!("UPDATE {table} SET {} WHERE id = ?", columns.join(", ")), rusqlite::params_from_iter(self.1));
    }
}

pub struct Db(Mutex<Connection>);

const MEDIA_PROVIDER_KEY: &str = "media_provider";
const GEMINI_MEDIA_KEY: &str = "gemini_media";
const GEMINI_MEDIA: &str = "gemini_api";
/// Media generation providers: id, label, description. The first is the default.
pub const MEDIA_PROVIDERS: [(&str, &str, &str); 3] = [
    ("google_flow_mcp", "Google Flow (MCP)", "Images and videos through the Google Flow MCP server."),
    ("google_flow_browser", "Google Flow in the bot's browser", "The bot signs in to Flow on its own screen and uses the site."),
    ("gemini_api", "Gemini API", "Google's image and video models with your Gemini key, billed per use."),
];

/// Milliseconds since 1970, the unit of every time in the database.
pub fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Finished talk, without the quick "on it" notes: what counts as the conversation.
const SAID: &str = "role != 'quick_ack' AND COALESCE(status, 'done') = 'done'";

impl Db {
    pub fn open(path: &std::path::Path) -> Result<Db> {
        let connection = Connection::open(path)?;
        schema::prepare(&connection)?;
        Ok(Db(Mutex::new(connection)))
    }

    /// The connection, for the modules that keep their own tables.
    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // The four ways everything below talks to SQLite. A statement that SQLite refuses is a mistake
    // in this file or a broken disk: writing panics, which ends that one run and not the server.

    fn many<T: Record>(&self, sql: &str, with: impl Params) -> Vec<T> {
        let connection = self.conn();
        let mut statement = connection.prepare_cached(sql).unwrap_or_else(|e| panic!("{e} in {sql}"));
        let rows = statement.query_map(with, |row| T::read(row)).unwrap_or_else(|e| panic!("{e} in {sql}"));
        rows.flatten().collect()
    }

    fn one<T: Record>(&self, sql: &str, with: impl Params) -> Option<T> {
        self.conn().query_row(sql, with, |row| T::read(row)).optional().unwrap_or_else(|e| {
            eprintln!("database: {e} in {sql}");
            None
        })
    }

    fn number(&self, sql: &str, with: impl Params) -> i64 {
        self.conn().query_row(sql, with, |row| row.get(0)).unwrap_or(0)
    }

    fn write(&self, sql: &str, with: impl Params) -> usize {
        self.conn().execute(sql, with).unwrap_or_else(|e| panic!("{e} in {sql}"))
    }

    /// Adds a row to a table that numbers its rows, and gives the number.
    fn insert(&self, sql: &str, with: impl Params) -> i64 {
        let connection = self.conn();
        connection.execute(sql, with).unwrap_or_else(|e| panic!("{e} in {sql}"));
        connection.last_insert_rowid()
    }

    // ---- Settings ----

    fn preference(&self, key: &str) -> Option<String> {
        let found = self.conn().query_row("SELECT value FROM preferences WHERE key = ?", [key], |row| row.get(0));
        found.ok()
    }

    pub fn permission(&self, key: &str, default: &str) -> String {
        self.preference(key).unwrap_or_else(|| default.into())
    }

    pub fn set_permission(&self, key: &str, value: &str) -> Result<()> {
        let sql = "INSERT INTO preferences (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value";
        self.conn().execute(sql, [key, value]).map(drop)
    }

    /// The harness and model a new bot starts with.
    pub fn default_model(&self) -> Option<(String, Option<String>)> {
        serde_json::from_str(&self.preference("default_model")?).ok()
    }

    pub fn set_default_model(&self, harness: &str, model: Option<&str>) -> Result<()> {
        self.set_permission("default_model", &json!([harness, model]).to_string())
    }

    /// Which service makes AI images and videos (Settings -> Media generation, ADR 0031).
    pub fn media_provider(&self) -> String {
        let v = self.permission(MEDIA_PROVIDER_KEY, MEDIA_PROVIDERS[0].0);
        if v == GEMINI_MEDIA && !self.gemini_media() {
            return MEDIA_PROVIDERS[0].0.into();
        }
        if MEDIA_PROVIDERS.iter().any(|(id, _, _)| *id == v) { v } else { MEDIA_PROVIDERS[0].0.into() }
    }

    pub fn set_media_provider(&self, id: &str) -> Result<(), String> {
        if !MEDIA_PROVIDERS.iter().any(|(p, _, _)| *p == id) {
            return Err(format!("Unknown media provider {id}"));
        }
        if id == GEMINI_MEDIA && !self.gemini_media() {
            return Err("Gemini is switched off for images and videos. Turn that switch on first.".into());
        }
        self.set_permission(MEDIA_PROVIDER_KEY, id).map_err(|e| e.to_string())
    }

    /// Whether the Gemini key may also make AI images and videos. Off until the owner turns it on,
    /// so a key saved for voice typing never starts a paid image or video.
    pub fn gemini_media(&self) -> bool {
        self.permission(GEMINI_MEDIA_KEY, "off") == "on"
    }

    pub fn set_gemini_media(&self, on: bool) -> Result<(), String> {
        self.set_permission(GEMINI_MEDIA_KEY, if on { "on" } else { "off" }).map_err(|e| e.to_string())
    }

    /// Counts what the owner's own API key used, by day.
    pub fn add_provider_usage(&self, input: u64, output: u64) {
        if let (Ok(input), Ok(output)) = (i64::try_from(input), i64::try_from(output)) {
            let _ = self.conn().execute(
                "INSERT INTO provider_usage (day, input, output) VALUES (date('now'), ?, ?)
                 ON CONFLICT(day) DO UPDATE SET input = input + excluded.input, output = output + excluded.output",
                [input, output],
            );
        }
    }

    /// The last seven days together.
    pub fn provider_usage(&self) -> Value {
        let week = "SELECT COALESCE(SUM(input), 0), COALESCE(SUM(output), 0) FROM provider_usage WHERE day >= date('now', '-6 days')";
        let sums = self.conn().query_row(week, [], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)));
        sums.map_or(Value::Null, |(input, output)| json!({"input": input, "output": output}))
    }

    // ---- Sections of the bot list ----

    pub fn sections(&self) -> Vec<Value> {
        let connection = self.conn();
        let list = || {
            let mut statement = connection.prepare("SELECT id, name FROM bot_sections ORDER BY rowid")?;
            let rows = statement.query_map([], |row| Ok(json!({"id": row.get::<_, String>(0)?, "name": row.get::<_, String>(1)?})))?;
            rows.collect::<Result<Vec<Value>>>()
        };
        list().unwrap_or_default()
    }

    pub fn create_section(&self, name: &str) -> Result<Value> {
        let id = crate::short_id();
        self.conn().execute("INSERT INTO bot_sections (id, name) VALUES (?, ?)", [id.as_str(), name])?;
        Ok(json!({"id": id, "name": name}))
    }

    pub fn has_section(&self, id: &str) -> bool {
        self.number("SELECT COUNT(*) FROM bot_sections WHERE id = ?", [id]) > 0
    }

    // ---- Bots ----

    /// All bots, the oldest first.
    pub fn bots(&self) -> Vec<Bot> {
        self.many("SELECT * FROM bots ORDER BY created_at, id", [])
    }

    pub fn bot(&self, id: &str) -> Option<Bot> {
        self.one("SELECT * FROM bots WHERE id = ?", [id])
    }

    pub fn create_bot(&self, name: &str, color: &str, shape: &str, harness: &str, model: Option<&str>, primary: bool) -> Bot {
        let bot = Bot {
            id: crate::short_id(),
            name: name.into(),
            shape: shape.into(),
            color: color.into(),
            primary,
            harness: harness.into(),
            model: model.map(str::to_owned),
            effort: None,
            session_id: None,
            pinned: false,
            unread: false,
            section_id: None,
            created_at: now(),
        };
        self.write(
            "INSERT INTO bots (id, created_at, primary_bot, name, shape, color, harness, model) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            params![bot.id, bot.created_at, primary, name, shape, color, harness, model],
        );
        bot
    }

    pub fn update_bot(&self, id: &str, patch: BotPatch) {
        Changes::default()
            .put("name", patch.name)
            .put("shape", patch.shape)
            .put("color", patch.color)
            .put("harness", patch.harness)
            .put("model", patch.model)
            .put("effort", patch.effort)
            .put("session_id", patch.session_id)
            .put("section_id", patch.section_id)
            .put("pinned", patch.pinned)
            .put("unread", patch.unread)
            .save(self, "bots", id);
    }

    /// A running session must not overwrite a newer model selection.
    pub fn save_session(&self, bot: &Bot, session: &str) {
        self.write(
            "UPDATE bots SET session_id = ?1 WHERE id = ?2 AND harness = ?3 AND model IS ?4 AND session_id IS ?5",
            params![session, bot.id, bot.harness, bot.model, bot.session_id],
        );
    }

    /// Its messages and routines go with it.
    pub fn delete_bot(&self, id: &str) {
        self.write("DELETE FROM bots WHERE id = ?", [id]);
    }

    // ---- Reading the chats ----

    pub fn message(&self, id: i64) -> Option<Message> {
        self.one("SELECT * FROM messages WHERE id = ?", [id])
    }

    /// The end of a chat: its last `limit` messages in the order they were written.
    pub fn messages(&self, bot_id: &str, limit: i64) -> Vec<Message> {
        self.newest("bot_id = ?1", bot_id, limit)
    }

    /// Messages of every bot after `id`, oldest first.
    pub fn messages_after(&self, id: i64, limit: i64) -> Vec<Message> {
        self.newest("id > ?1", id, limit)
    }

    fn newest(&self, which: &str, value: impl ToSql, limit: i64) -> Vec<Message> {
        let mut found: Vec<Message> = self.many(&format!("SELECT * FROM messages WHERE {which} ORDER BY id DESC LIMIT ?2"), params![value, limit]);
        found.reverse();
        found
    }

    /// The number of the newest message in any chat; 0 when there is none.
    pub fn last_id(&self) -> i64 {
        self.number("SELECT MAX(id) FROM messages", [])
    }

    /// What the owner typed to this bot in the last `hours`, oldest first.
    pub fn owner_messages(&self, bot_id: &str, hours: i64, limit: i64) -> Vec<Message> {
        let since = now() - hours * 3_600_000;
        self.messages(bot_id, 400)
            .into_iter()
            .filter(|m| m.role == "user" && m.from_bot.is_none())
            .filter(|m| m.created_at >= since)
            .rev()
            .take(limit as usize)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect()
    }

    /// The conversation so far, for a harness that starts afresh: everything finished, without the
    /// message at hand and without what still waits.
    pub fn conversation(&self, bot_id: &str, current: i64) -> Vec<Message> {
        self.many(&format!("SELECT * FROM messages WHERE bot_id = ? AND id <> ? AND {SAID} ORDER BY id"), params![bot_id, current])
    }

    /// Paginates backwards through a bot's completed chat history for the on-demand `chat_history` tool.
    /// Returns messages in chronological order (oldest -> newest within the page) plus `has_more`.
    pub fn chat_history_page(&self, bot_id: &str, before_id: Option<i64>, offset: usize, limit: usize, query: Option<&str>) -> (Vec<Message>, bool) {
        let limit = limit.clamp(1, 30);
        let query = query.map(str::trim).filter(|q| !q.is_empty());
        let sql = format!(
            "SELECT * FROM messages WHERE bot_id = ?1 AND {SAID} AND (?2 IS NULL OR id < ?2)
             AND (?3 IS NULL OR INSTR(LOWER(text), LOWER(?3)) > 0) ORDER BY id DESC LIMIT ?4 OFFSET ?5"
        );
        // One more than asked for tells whether there is another page.
        let mut page: Vec<Message> = self.many(&sql, params![bot_id, before_id, query, limit as i64 + 1, offset as i64]);
        let has_more = page.len() > limit;
        page.truncate(limit);
        page.reverse();
        (page, has_more)
    }

    fn last_except(&self, bot_id: &str, roles: &str) -> Option<Message> {
        self.one(&format!("SELECT * FROM messages WHERE bot_id = ? AND role NOT IN ({roles}) ORDER BY id DESC LIMIT 1"), [bot_id])
    }

    /// The newest message of the chat between the owner and the bot; talk between bots is only a
    /// tag there and does not move the chat up in the list.
    pub fn last_chat_message(&self, bot_id: &str) -> Option<Message> {
        self.last_except(bot_id, "'routine', 'plan', 'resume', 'peer', 'peer_reply', 'reply', 'agent'")
    }

    pub fn last_message(&self, bot_id: &str) -> Option<Message> {
        self.last_except(bot_id, "'routine', 'plan', 'resume'")
    }

    /// What the bot answered after message `after`.
    pub fn replies_after(&self, bot_id: &str, after: i64) -> Vec<Message> {
        self.many("SELECT * FROM messages WHERE id > ? AND bot_id = ? AND role IN ('bot', 'peer_reply') ORDER BY id", params![after, bot_id])
    }

    /// The bot's most recent plan (agent notes, never shown in the chat).
    pub fn latest_plan(&self, bot_id: &str) -> Option<Message> {
        self.one("SELECT * FROM messages WHERE bot_id = ? AND role = 'plan' ORDER BY id DESC LIMIT 1", [bot_id])
    }

    /// Plan cards with a step still marked in progress, of one bot or of all bots.
    pub fn running_plans(&self, bot_id: Option<&str>) -> Vec<Message> {
        let plans: Vec<Message> = self.many(
            "SELECT * FROM messages WHERE role = 'plan' AND (?1 IS NULL OR bot_id = ?1) AND question LIKE '%\"active\"%' ORDER BY id",
            [bot_id],
        );
        plans.into_iter().filter(|plan| plan.question.as_ref().is_some_and(crate::plan::running)).collect()
    }

    /// Whether the owner typed `value` themselves in one of their last 200 messages, in any chat.
    /// Messages a bot routed on the owner's behalf do not count.
    pub fn owner_said(&self, value: &str) -> bool {
        let sql = "SELECT EXISTS(SELECT 1 FROM (SELECT text FROM messages WHERE role = 'user' AND from_bot IS NULL ORDER BY id DESC LIMIT 200) WHERE instr(text, ?1) > 0)";
        !value.is_empty() && self.number(sql, [value]) == 1
    }

    // ---- Writing the chats ----

    pub fn add_message(&self, bot_id: &str, role: &str, text: &str, question: Option<&Value>, error: bool, status: Option<&str>) -> Message {
        self.add_message_from(bot_id, role, text, question, error, status, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_message_from(&self, bot_id: &str, role: &str, text: &str, question: Option<&Value>, error: bool, status: Option<&str>, from_bot: Option<&str>) -> Message {
        let id = self.insert(
            "INSERT INTO messages (created_at, bot_id, from_bot, role, status, error, text, question) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            params![now(), bot_id, from_bot, role, status, error, text, question.map(Value::to_string)],
        );
        self.message(id).expect("the message just written")
    }

    pub fn set_text(&self, id: i64, text: &str) {
        self.write("UPDATE messages SET text = ? WHERE id = ?", params![text, id]);
    }

    pub fn set_question(&self, id: i64, card: &Value) {
        self.write("UPDATE messages SET question = ? WHERE id = ?", params![card.to_string(), id]);
    }

    /// Answers a question once: only while its card still is what the caller saw.
    pub fn answer_choice(&self, id: i64, seen: &str, card: &Value) -> bool {
        self.write("UPDATE messages SET question = ?1 WHERE id = ?2 AND question = ?3", params![card.to_string(), id, seen]) == 1
    }

    /// Approvals and sign-ins that waited when the server stopped can no longer be given.
    pub fn expire_file_approvals(&self) {
        let _ = self.conn().execute(
            "UPDATE messages SET question = json_set(question, '$.state', 'expired')
             WHERE json_extract(question, '$.state') = 'pending' AND role IN ('approval', 'secure_login')",
            [],
        );
    }

    /// Changes one message of this bot; None when the bot has no such message.
    fn mark(&self, column: &str, value: impl ToSql, bot_id: &str, id: i64) -> Option<Message> {
        let changed = self.write(&format!("UPDATE messages SET {column} = ? WHERE id = ? AND bot_id = ?"), params![value, id, bot_id]);
        (changed == 1).then(|| self.message(id)).flatten()
    }

    /// Puts the owner's emoji on a message, or takes it off.
    pub fn set_message_reaction(&self, bot_id: &str, id: i64, reaction: Option<&str>) -> Option<Message> {
        self.mark("reaction", reaction, bot_id, id)
    }

    pub fn set_message_pinned(&self, bot_id: &str, id: i64, pinned: bool) -> Option<Message> {
        self.mark("pinned", pinned, bot_id, id)
    }

    /// Replaces `value` with `with` in every saved message text and card. Returns rows changed.
    pub fn redact(&self, value: &str, with: &str) -> usize {
        if value.is_empty() {
            return 0;
        }
        let c = self.conn();
        let text = c
            .execute(
                "UPDATE messages SET text = replace(text, ?1, ?2) WHERE instr(text, ?1) > 0",
                params![value, with],
            )
            .unwrap_or(0);
        let cards = c
            .execute(
                "UPDATE messages SET question = replace(question, ?1, ?2) WHERE instr(question, ?1) > 0",
                params![value, with],
            )
            .unwrap_or(0);
        let tasks = c
            .execute(
                "UPDATE agent_tasks SET title = replace(title, ?1, ?2), brief = replace(brief, ?1, ?2), summary = replace(summary, ?1, ?2) WHERE instr(title || brief || COALESCE(summary, ''), ?1) > 0",
                params![value, with],
            )
            .unwrap_or(0);
        text + cards + tasks
    }

    // ---- The work queue: messages that are tasks ----

    /// Everything not finished yet, in the order it came.
    pub fn pending(&self) -> Vec<Message> {
        self.many("SELECT * FROM messages WHERE status IN ('routing', 'queued', 'running') ORDER BY id", [])
    }

    /// What the bot works on at the moment.
    pub fn running_message(&self, bot_id: &str) -> Option<Message> {
        self.one("SELECT * FROM messages WHERE status = 'running' AND bot_id = ? ORDER BY id DESC LIMIT 1", [bot_id])
    }

    pub fn set_status(&self, id: i64, status: &str) {
        self.write("UPDATE messages SET status = ? WHERE id = ?", params![status, id]);
    }

    /// A message leaves "routing" once: it is either done or becomes a task.
    pub fn finish_routing(&self, id: i64) -> bool {
        self.write("UPDATE messages SET status = 'done' WHERE status = 'routing' AND id = ?", [id]) == 1
    }

    pub fn queue_routed(&self, id: i64, instruction: &str) -> bool {
        let context = match instruction.trim() {
            "" => None,
            text => Some(json!({"followUpContext": text}).to_string()),
        };
        self.write("UPDATE messages SET status = 'queued', question = ? WHERE status = 'routing' AND id = ?", params![context, id]) == 1
    }

    pub fn cancel_routing(&self, bot_id: &str) {
        self.write("UPDATE messages SET status = 'done' WHERE status = 'routing' AND bot_id = ?", [bot_id]);
    }

    /// How many tasks a bot has given to others since `since`.
    pub fn peer_messages_since(&self, from_bot: &str, since: i64) -> usize {
        self.number("SELECT COUNT(*) FROM messages WHERE from_bot = ? AND role = 'peer' AND created_at > ?", params![from_bot, since]) as usize
    }

    /// Whether the last run of a routine still waits or works.
    pub fn routine_pending(&self, bot_id: &str, task: &str) -> bool {
        let open = "SELECT COUNT(*) FROM messages WHERE role = 'routine' AND status IN ('queued', 'running') AND bot_id = ? AND text = ?";
        self.number(open, [bot_id, task]) > 0
    }

    // ---- Work handed to a teammate ----

    pub fn add_delegation(&self, from_bot: &str, to_bot: &str, peer_msg: i64, task: &str) -> Delegation {
        let id = self.insert(
            "INSERT INTO delegations (from_bot, to_bot, peer_msg, task, status, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 'queued', ?5, ?5)",
            params![from_bot, to_bot, peer_msg, task, now()],
        );
        self.delegation(id).expect("the delegation just written")
    }

    pub fn delegation(&self, id: i64) -> Option<Delegation> {
        self.one("SELECT * FROM delegations WHERE id = ?", [id])
    }

    pub fn delegation_for(&self, peer_msg: i64) -> Option<Delegation> {
        self.one("SELECT * FROM delegations WHERE peer_msg = ? ORDER BY id DESC LIMIT 1", [peer_msg])
    }

    pub fn set_delegation_card(&self, id: i64, card_msg: i64) {
        self.write("UPDATE delegations SET card_msg = ? WHERE id = ?", [card_msg, id]);
    }

    /// Moves a delegation on. A finished one ("done", "failed", "stopped") never changes again.
    /// Returns whether it changed.
    pub fn set_delegation_status(&self, id: i64, status: &str, summary: Option<&str>) -> bool {
        let at = now();
        let finished = matches!(status, "done" | "failed" | "stopped").then_some(at);
        self.write(
            "UPDATE delegations SET status = ?1, summary = COALESCE(?2, summary), updated_at = ?3, finished_at = COALESCE(?4, finished_at)
             WHERE id = ?5 AND status IN ('queued', 'running') AND status != ?1",
            params![status, summary, at, finished, id],
        ) == 1
    }

    /// The newest delegations, newest first; `from_bot` limits them to one asker.
    pub fn delegations(&self, from_bot: Option<&str>, limit: i64) -> Vec<Delegation> {
        self.many("SELECT * FROM delegations WHERE ?1 IS NULL OR from_bot = ?1 ORDER BY id DESC LIMIT ?2", params![from_bot, limit])
    }

    /// Delegations still queued or running.
    pub fn open_delegations(&self) -> Vec<Delegation> {
        self.many("SELECT * FROM delegations WHERE status IN ('queued', 'running') ORDER BY id", [])
    }

    // ---- Routines ----

    /// The routines of one bot, or of all of them.
    pub fn routines(&self, bot_id: Option<&str>) -> Vec<Routine> {
        self.many("SELECT * FROM routines WHERE bot_id = COALESCE(?, bot_id) ORDER BY created_at", [bot_id])
    }

    pub fn routine(&self, id: &str) -> Option<Routine> {
        self.one("SELECT * FROM routines WHERE id = ?", [id])
    }

    pub fn add_routine(&self, bot_id: &str, name: &str, cron: &str, instruction: &str) -> Routine {
        let routine = Routine {
            id: crate::short_id(),
            bot_id: bot_id.into(),
            enabled: true,
            name: name.into(),
            cron: cron.into(),
            instruction: instruction.into(),
            created_at: now(),
            last_run_at: None,
        };
        self.write(
            "INSERT INTO routines (id, created_at, bot_id, name, cron, instruction, enabled) VALUES (?, ?, ?, ?, ?, ?, 1)",
            params![routine.id, routine.created_at, bot_id, name, cron, instruction],
        );
        routine
    }

    pub fn update_routine(&self, id: &str, name: Option<&str>, cron: Option<&str>, instruction: Option<&str>, enabled: Option<bool>) {
        Changes::default()
            .put("name", name.map(str::to_owned))
            .put("cron", cron.map(str::to_owned))
            .put("instruction", instruction.map(str::to_owned))
            .put("enabled", enabled)
            .save(self, "routines", id);
    }

    pub fn routine_ran(&self, id: &str, at: i64) {
        self.write("UPDATE routines SET last_run_at = ? WHERE id = ?", params![at, id]);
    }

    pub fn delete_routine(&self, id: &str) {
        self.write("DELETE FROM routines WHERE id = ?", [id]);
    }
}

#[cfg(test)]
mod pin_tests {
    use super::Db;

    #[test]
    fn a_message_is_pinned_and_unpinned_only_in_its_own_bot() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let a = db.create_bot("A", "#abcdef", "waddle", "pi", None, false);
        let b = db.create_bot("B", "#abcdef", "waddle", "pi", None, false);
        let m = db.add_message(&a.id, "bot", "Report ready", None, false, None);
        assert!(!m.pinned);
        assert!(db.set_message_pinned(&b.id, m.id, true).is_none());
        assert!(db.set_message_pinned(&a.id, m.id, true).unwrap().pinned);
        assert!(db.message(m.id).unwrap().pinned);
        assert!(!db.set_message_pinned(&a.id, m.id, false).unwrap().pinned);
        assert!(db.set_message_reaction(&b.id, m.id, Some("👍")).is_none());
        assert_eq!(db.set_message_reaction(&a.id, m.id, Some("👍")).unwrap().reaction.as_deref(), Some("👍"));
        assert_eq!(db.set_message_reaction(&a.id, m.id, None).unwrap().reaction, None);
    }
}

#[cfg(test)]
mod pragma_tests {
    use super::*;

    #[test]
    fn opens_with_wal_busy_timeout_and_foreign_keys() {
        let dir = std::env::temp_dir().join(format!("zev-db-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("zev.db")).unwrap();
        {
            let c = db.conn();
            let mode: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
            let busy: i64 = c.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap();
            let fk: i64 = c.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
            assert_eq!(mode.to_lowercase(), "wal");
            assert_eq!(busy, 5000);
            assert_eq!(fk, 1);
            let jobs: i64 = c.query_row("SELECT COUNT(*) FROM jobs", [], |r| r.get(0)).unwrap();
            assert_eq!(jobs, 0);
        }
        assert_eq!(db.media_provider(), "google_flow_mcp");
        assert!(!db.gemini_media() && db.set_media_provider("gemini_api").is_err(), "off until the owner says so");
        db.set_gemini_media(true).unwrap();
        db.set_media_provider("gemini_api").unwrap();
        db.set_gemini_media(false).unwrap();
        assert_eq!(db.media_provider(), "google_flow_mcp", "switching off stops it at once");
        db.set_gemini_media(true).unwrap();
        assert_eq!(db.media_provider(), "gemini_api");
        assert!(db.set_media_provider("dall-e").is_err());
        assert_eq!(db.media_provider(), "gemini_api");
        drop(db);
        // Opening again keeps the data and the schema (migrations are idempotent).
        let again = Db::open(&dir.join("zev.db")).unwrap();
        assert_eq!(again.media_provider(), "gemini_api");
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_history_page_paginates_backwards_and_searches() {
        let dir = std::env::temp_dir().join(format!("zev-hist-test-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("zev.db")).unwrap();
        let bot = db.create_bot("HistBot", "#000", "circle", "pi", None, false);
        let mut ids = Vec::new();
        for i in 1..=25 {
            let text = if i == 4 {
                "Here is my promo video /outputs/promo_v1.mp4".to_string()
            } else {
                format!("Message number {i}")
            };
            let m = db.add_message(&bot.id, if i % 2 == 1 { "user" } else { "bot" }, &text, None, false, None);
            ids.push(m.id);
        }
        // Page 1: before id of msg 18, limit 5 -> messages 13..=17 in chronological order
        let (p1, more1) = db.chat_history_page(&bot.id, Some(ids[17]), 0, 5, None);
        assert!(more1);
        assert_eq!(p1.len(), 5);
        assert_eq!(p1[0].text, "Message number 13");
        assert_eq!(p1[4].text, "Message number 17");

        // Page 2: continue walking backwards using p1[0].id
        let (p2, more2) = db.chat_history_page(&bot.id, Some(p1[0].id), 0, 15, None);
        assert!(!more2);
        assert_eq!(p2.len(), 12);
        assert_eq!(p2[0].text, "Message number 1");
        assert_eq!(p2[11].text, "Message number 12");

        // Keyword search finds msg 4 case-insensitively
        let (hits, more_q) = db.chat_history_page(&bot.id, None, 0, 10, Some("PROMO VIDEO"));
        assert!(!more_q);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].text.contains("promo_v1.mp4"));

        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;

    fn store() -> Db {
        Db::open(std::path::Path::new(":memory:")).unwrap()
    }

    #[test]
    fn a_change_touches_only_what_it_names() {
        let db = store();
        let bot = db.create_bot("Ann", "#123456", "round", "pi", Some("m1"), true);
        let saved = db.bot(&bot.id).unwrap();
        assert_eq!(serde_json::to_value(&saved).unwrap(), serde_json::to_value(&bot).unwrap());
        db.update_bot(&bot.id, BotPatch { model: Some(None), effort: Some(Some("high".into())), unread: Some(true), ..Default::default() });
        db.update_bot(&bot.id, BotPatch::default());
        let after = db.bot(&bot.id).unwrap();
        assert!(after.model.is_none() && after.unread && !after.pinned && after.primary);
        assert_eq!((after.name.as_str(), after.effort.as_deref()), ("Ann", Some("high")));
        db.save_session(&bot, "old model");
        assert!(db.bot(&bot.id).unwrap().session_id.is_none(), "the model changed meanwhile");
        db.save_session(&after, "s1");
        assert_eq!(db.bot(&bot.id).unwrap().session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn the_queue_the_conversation_and_routines() {
        let db = store();
        let bot = db.create_bot("Ann", "#123456", "round", "pi", None, false).id;
        assert_eq!(db.last_id(), 0);
        let first = db.add_message(&bot, "user", "Hi", None, false, Some("routing"));
        let view = serde_json::to_value(&first).unwrap();
        assert!(view["botId"] == bot.as_str() && view["fromBot"].is_null() && view["at"].is_i64() && view.get("status").is_none() && view.get("shown").is_none(), "{view}");
        assert!(db.queue_routed(first.id, " more ") && !db.finish_routing(first.id));
        assert_eq!(db.pending()[0].question.as_ref().unwrap()["followUpContext"], "more");
        db.set_status(first.id, "running");
        assert_eq!(db.running_message(&bot).unwrap().id, first.id);
        let answer = db.add_message(&bot, "bot", "Hello", Some(&json!({"title": "?"})), false, None);
        db.add_message(&bot, "quick_ack", "On it", None, false, None);
        assert_eq!(db.conversation(&bot, 0).iter().map(|m| m.id).collect::<Vec<_>>(), [answer.id]);
        assert_eq!(db.messages(&bot, 2).iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Hello", "On it"]);
        let seen = answer.question.unwrap().to_string();
        assert!(db.answer_choice(answer.id, &seen, &json!({"picked": 1})) && !db.answer_choice(answer.id, &seen, &json!({"picked": 2})));
        let routine = db.add_routine(&bot, "News", "0 8 * * *", "Read");
        db.update_routine(&routine.id, None, Some("0 9 * * *"), None, Some(false));
        db.routine_ran(&routine.id, 7);
        let changed = db.routine(&routine.id).unwrap();
        assert!(!changed.enabled && changed.cron == "0 9 * * *" && changed.name == "News" && changed.last_run_at == Some(7));
        assert!(db.routines(Some("other")).is_empty() && db.routines(None).len() == 1);
        db.delete_bot(&bot);
        assert!(db.routines(None).is_empty() && db.message(first.id).is_none());
    }
}
