//! The owner's bookmarks in the bots' browser: one list for every bot and profile. The owner adds
//! them beside the address bar; a bot adds one when they ask for it.
use crate::{AppState, Res, bad, db::{Bot, now}, not_found, runner::App};
use axum::{Json, extract::{Path, State}, http::StatusCode};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

const MOST: i64 = 500;

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS browser_bookmarks (
           id TEXT PRIMARY KEY,
           title TEXT NOT NULL,
           url TEXT NOT NULL UNIQUE,
           bot_id TEXT,
           created_at INTEGER NOT NULL
         );",
    )
}

fn all(c: &Connection) -> Vec<Value> {
    let Ok(mut s) = c.prepare("SELECT id, title, url, bot_id FROM browser_bookmarks ORDER BY title COLLATE NOCASE") else { return Vec::new() };
    s.query_map([], |r| Ok(json!({"id": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?, "botId": r.get::<_, Option<String>>(3)?})))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// Adds a page, or gives a page already there its new title.
fn add(c: &Connection, url: &str, title: &str, bot: Option<&str>) -> Result<Value, String> {
    let url = reqwest::Url::parse(url.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some() && u.username().is_empty() && u.password().is_none() && u.as_str().len() <= 2000)
        .ok_or("Give the page's full address, starting with https://")?;
    let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
    let title = if title.is_empty() { url.host_str().unwrap_or("Page").trim_start_matches("www.").to_string() } else { title };
    let known: Option<String> = c.query_row("SELECT id FROM browser_bookmarks WHERE url = ?1", [url.as_str()], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
    if known.is_none() && c.query_row("SELECT count(*) FROM browser_bookmarks", [], |r| r.get::<_, i64>(0)).unwrap_or(0) >= MOST {
        return Err("There are already 500 bookmarks. Remove some first.".into());
    }
    c.execute(
        "INSERT INTO browser_bookmarks (id, title, url, bot_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(url) DO UPDATE SET title = excluded.title",
        params![known.unwrap_or_else(crate::short_id), title, url.as_str(), bot, now()],
    )
    .map_err(|e| e.to_string())?;
    c.query_row("SELECT id, title, url FROM browser_bookmarks WHERE url = ?1", [url.as_str()], |r| {
        Ok(json!({"id": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?}))
    })
    .map_err(|e| e.to_string())
}

fn changed(app: &App) {
    app.send(json!({"type": "workspace", "area": "bookmarks"}));
}

pub async fn list(State(app): State<AppState>) -> Json<Value> {
    Json(json!({"bookmarks": all(&app.db.conn())}))
}

pub async fn create(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let made = add(&app.db.conn(), v["url"].as_str().unwrap_or(""), v["title"].as_str().unwrap_or(""), None).map_err(bad)?;
    changed(&app);
    Ok((StatusCode::CREATED, Json(made)))
}

pub async fn remove(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let gone = app.db.conn().execute("DELETE FROM browser_bookmarks WHERE id = ?1", [&id]).unwrap_or(0);
    if gone == 0 {
        return Err(not_found("Bookmark"));
    }
    changed(&app);
    Ok(Json(json!({"ok": true})))
}

pub fn tool() -> Value {
    json!({"type": "function", "function": {
        "name": "bookmark",
        "description": "The owner's bookmarks in the browser, one list for all bots. add saves a page (url and a short title) when they ask to bookmark or save something for later; list shows them, for when they name a page they saved; remove takes one out (id), only when they ask.",
        "parameters": {"type": "object", "properties": {
            "operation": {"type": "string", "enum": ["add", "list", "remove"]},
            "url": {"type": "string"}, "title": {"type": "string"}, "id": {"type": "string"}
        }, "required": ["operation"], "additionalProperties": false}
    }})
}

pub fn run(app: &App, bot: &Bot, v: &Value) -> Result<Value, String> {
    let c = app.db.conn();
    let out = match v["operation"].as_str() {
        Some("list") => return Ok(json!({"bookmarks": all(&c)})),
        Some("add") => json!({"saved": add(&c, v["url"].as_str().unwrap_or(""), v["title"].as_str().unwrap_or(""), Some(&bot.id))?}),
        Some("remove") => {
            let id = v["id"].as_str().ok_or("Give the bookmark's id")?;
            if c.execute("DELETE FROM browser_bookmarks WHERE id = ?1", [id]).map_err(|e| e.to_string())? == 0 {
                return Err("There is no such bookmark".into());
            }
            json!({"removed": id})
        }
        _ => return Err("Use add, list or remove".into()),
    };
    drop(c);
    changed(app);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_kept_once_and_only_a_web_address_is_taken() {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        let first = add(&c, "https://example.com/a", "  The   page ", None).unwrap();
        assert_eq!(first["title"], "The page");
        let again = add(&c, "https://example.com/a", "New name", Some("b")).unwrap();
        assert_eq!((again["id"].clone(), again["title"].as_str()), (first["id"].clone(), Some("New name")));
        assert_eq!(add(&c, "https://www.example.org", "", None).unwrap()["title"], "example.org");
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "example.com", "https://me:secret@example.com/", ""] {
            assert!(add(&c, bad, "x", None).is_err(), "{bad}");
        }
        assert_eq!(all(&c).len(), 2);
    }
}
