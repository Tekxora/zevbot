//! Projects (ADR 0028): the owner's products, each with a board of work items that move
//! research → prototype → approval → building → review → live, and an inbox of errors.
//!
//! A bot can research, prototype and ask for approval on its own, but it can only start building
//! once the owner approves the item, and only the owner marks an item live or an error resolved.
//! A project with a site can be watched: every five minutes the server opens it, files a
//! "site down" error in the inbox when it fails, and closes that error when the site is back.

use crate::{
    AppState,
    db::{Bot, now},
    planner::hand,
};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::sync::Arc;

pub const STAGES: &[&str] = &["inbox", "research", "prototype", "approval", "building", "review", "live", "resolved"];
const KINDS: &[&str] = &["task", "bug", "improvement", "error"];
const DOWN: &str = "Site is not responding";

type Res<T = Json<Value>> = Result<T, (StatusCode, Json<Value>)>;
fn bad(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (StatusCode::BAD_REQUEST, Json(json!({"error": msg.into()})))
}
fn missing(what: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::NOT_FOUND, Json(json!({"error": format!("{what} not found")})))
}
fn clean(s: Option<&str>, max: usize) -> Option<String> {
    s.map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(max).collect())
}

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS projects (
           id TEXT PRIMARY KEY,
           name TEXT NOT NULL,
           repo TEXT,
           site TEXT,
           notes TEXT NOT NULL DEFAULT '',
           bot_id TEXT,
           monitor INTEGER NOT NULL DEFAULT 0,
           up INTEGER,
           checked_at INTEGER,
           created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS work_items (
           id TEXT PRIMARY KEY,
           project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
           title TEXT NOT NULL,
           detail TEXT NOT NULL DEFAULT '',
           kind TEXT NOT NULL,
           stage TEXT NOT NULL,
           approved INTEGER NOT NULL DEFAULT 0,
           link TEXT,
           count INTEGER NOT NULL DEFAULT 1,
           last_seen INTEGER,
           created_by TEXT NOT NULL,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS work_items_project ON work_items(project_id, stage);",
    )?;
    #[cfg(test)]
    for (i, name) in ["Acme", "Beacon"].into_iter().enumerate() {
        c.execute("INSERT OR IGNORE INTO projects (id, name, created_at) VALUES (?1, ?1, ?2)", params![name, i as i64])?;
    }
    Ok(())
}

fn project_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>("id")?,
        "name": r.get::<_, String>("name")?,
        "repo": r.get::<_, Option<String>>("repo")?,
        "site": r.get::<_, Option<String>>("site")?,
        "notes": r.get::<_, String>("notes")?,
        "botId": r.get::<_, Option<String>>("bot_id")?,
        "monitor": r.get::<_, i64>("monitor")? == 1,
        "up": r.get::<_, Option<i64>>("up")?.map(|u| u == 1),
        "checkedAt": r.get::<_, Option<i64>>("checked_at")?,
    }))
}

fn item_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>("id")?,
        "projectId": r.get::<_, String>("project_id")?,
        "title": r.get::<_, String>("title")?,
        "detail": r.get::<_, String>("detail")?,
        "kind": r.get::<_, String>("kind")?,
        "stage": r.get::<_, String>("stage")?,
        "approved": r.get::<_, i64>("approved")? == 1,
        "link": r.get::<_, Option<String>>("link")?,
        "count": r.get::<_, i64>("count")?,
        "lastSeen": r.get::<_, Option<i64>>("last_seen")?,
        "createdBy": r.get::<_, String>("created_by")?,
        "createdAt": r.get::<_, i64>("created_at")?,
        "updatedAt": r.get::<_, i64>("updated_at")?,
    }))
}

fn projects(c: &Connection) -> Vec<Value> {
    let mut s = c.prepare("SELECT * FROM projects ORDER BY created_at, name").unwrap();
    s.query_map([], project_row).unwrap().filter_map(Result::ok).collect()
}

fn project(c: &Connection, id: &str) -> Option<Value> {
    c.query_row("SELECT * FROM projects WHERE id = ?1 OR lower(name) = lower(?1)", [id.trim()], project_row)
        .optional()
        .ok()
        .flatten()
}

fn items(c: &Connection, project: Option<&str>) -> Vec<Value> {
    // Resolved and live items older than 30 days leave the board.
    let mut s = c
        .prepare(
            "SELECT * FROM work_items WHERE (?1 IS NULL OR project_id = ?1)
               AND (stage NOT IN ('live', 'resolved') OR updated_at > ?2)
             ORDER BY updated_at DESC LIMIT 400",
        )
        .unwrap();
    s.query_map(params![project, now() - 30 * 86_400_000], item_row).unwrap().filter_map(Result::ok).collect()
}

fn item(c: &Connection, id: &str) -> Option<Value> {
    c.query_row("SELECT * FROM work_items WHERE id = ?1", [id], item_row).optional().ok().flatten()
}

/// The bot that works on a project: its own, else a bot named like Developer, else ZevBot.
fn worker(app: &AppState, project: &Value) -> Option<Bot> {
    let bots = app.db.bots();
    project["botId"]
        .as_str()
        .and_then(|id| bots.iter().find(|b| b.id == id).cloned())
        .or_else(|| bots.iter().find(|b| b.name.to_lowercase().contains("develop")).cloned())
        .or_else(|| bots.iter().find(|b| b.primary).cloned())
}

fn changed(app: &AppState) {
    app.send(json!({"type": "workspace", "area": "projects"}));
}

// ---------------------------------------------------------------------------------------------
// HTTP

pub async fn overview(State(app): State<AppState>) -> Json<Value> {
    let (list, all) = {
        let c = app.db.conn();
        (projects(&c), items(&c, None))
    };
    let list: Vec<Value> = list
        .into_iter()
        .map(|mut p| {
            let worker = worker(&app, &p).map(|b| json!({"id": b.id, "name": b.name}));
            let open = all.iter().filter(|i| i["projectId"] == p["id"] && !matches!(i["stage"].as_str(), Some("live" | "resolved"))).count();
            let errors = all.iter().filter(|i| i["projectId"] == p["id"] && i["kind"] == "error" && i["stage"] == "inbox").count();
            p["worker"] = worker.unwrap_or(Value::Null);
            p["open"] = json!(open);
            p["errors"] = json!(errors);
            p
        })
        .collect();
    let bots: Vec<Value> = app.db.bots().into_iter().map(|b| json!({"id": b.id, "name": b.name})).collect();
    Json(json!({"projects": list, "items": all, "stages": STAGES, "bots": bots}))
}

fn https(s: Option<&str>) -> Option<String> {
    clean(s, 300).filter(|u| u.starts_with("https://") || u.starts_with("http://"))
}

pub async fn add_project(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let name = clean(v["name"].as_str(), 60).ok_or_else(|| bad("Give the project a name"))?;
    let id = crate::short_id();
    let c = app.db.conn();
    c.execute(
        "INSERT INTO projects (id, name, repo, site, notes, bot_id, monitor, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id,
            name,
            clean(v["repo"].as_str(), 200),
            https(v["site"].as_str()),
            v["notes"].as_str().unwrap_or("").trim(),
            clean(v["botId"].as_str(), 40),
            v["monitor"].as_bool().unwrap_or(false) as i64,
            now()
        ],
    )
    .map_err(|e| bad(e.to_string()))?;
    let p = project(&c, &id);
    drop(c);
    changed(&app);
    Ok((StatusCode::CREATED, Json(p.unwrap_or(Value::Null))))
}

pub async fn update_project(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    let c = app.db.conn();
    project(&c, &id).ok_or_else(|| missing("Project"))?;
    let set = |col: &str, val: &dyn rusqlite::ToSql| c.execute(&format!("UPDATE projects SET {col} = ?1 WHERE id = ?2"), params![val, id]);
    if let Some(n) = clean(v["name"].as_str(), 60) {
        set("name", &n).map_err(|e| bad(e.to_string()))?;
    }
    if v.get("repo").is_some() {
        set("repo", &clean(v["repo"].as_str(), 200)).map_err(|e| bad(e.to_string()))?;
    }
    if v.get("site").is_some() {
        set("site", &https(v["site"].as_str())).map_err(|e| bad(e.to_string()))?;
        set("up", &None::<i64>).map_err(|e| bad(e.to_string()))?;
    }
    if let Some(n) = v["notes"].as_str() {
        set("notes", &n.trim()).map_err(|e| bad(e.to_string()))?;
    }
    if v.get("botId").is_some() {
        set("bot_id", &clean(v["botId"].as_str(), 40)).map_err(|e| bad(e.to_string()))?;
    }
    if let Some(m) = v["monitor"].as_bool() {
        set("monitor", &(m as i64)).map_err(|e| bad(e.to_string()))?;
    }
    let p = project(&c, &id);
    drop(c);
    changed(&app);
    Ok(Json(p.unwrap_or(Value::Null)))
}

pub async fn delete_project(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let n = app.db.conn().execute("DELETE FROM projects WHERE id = ?1", [&id]).unwrap_or(0);
    if n == 0 {
        return Err(missing("Project"));
    }
    changed(&app);
    Ok(Json(json!({"ok": true})))
}

fn create_item(c: &Connection, project_id: &str, by: &str, v: &Value) -> Result<Value, String> {
    let p = project(c, project_id).ok_or("Project not found")?;
    let title = clean(v["title"].as_str(), 160).ok_or("Give the item a short title")?;
    let kind = v["kind"].as_str().filter(|k| KINDS.contains(k)).unwrap_or("task");
    let stage = if kind == "error" { "inbox" } else { "research" };
    let id = crate::short_id();
    c.execute(
        "INSERT INTO work_items (id, project_id, title, detail, kind, stage, link, last_seen, created_by, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?8, ?8)",
        params![id, p["id"].as_str(), title, v["detail"].as_str().unwrap_or("").trim(), kind, stage, https(v["link"].as_str()), now(), by],
    )
    .map_err(|e| e.to_string())?;
    item(c, &id).ok_or_else(|| "The item was not saved".into())
}

pub async fn add_item(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let i = create_item(&app.db.conn(), &id, "owner", &v).map_err(bad)?;
    changed(&app);
    Ok((StatusCode::CREATED, Json(i)))
}

/// Moves or edits an item. The owner may move it anywhere; moving it to building approves it.
/// A bot may not build before approval, and never marks an item live or resolved.
fn edit_item(c: &Connection, id: &str, by: &str, v: &Value) -> Result<Value, String> {
    let old = item(c, id).ok_or("Item not found")?;
    if let Some(stage) = v["stage"].as_str() {
        if !STAGES.contains(&stage) {
            return Err("Unknown stage".into());
        }
        let approved = old["approved"] == true;
        if by != "owner" {
            if matches!(stage, "live" | "resolved") {
                return Err("Only the owner marks an item live or resolved; set it to review".into());
            }
            if stage == "building" && !approved {
                return Err("The owner has not approved this item yet; set it to approval with your prototype".into());
            }
        }
        c.execute("UPDATE work_items SET stage = ?1 WHERE id = ?2", params![stage, id]).map_err(|e| e.to_string())?;
        if by == "owner" && stage == "building" {
            c.execute("UPDATE work_items SET approved = 1 WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
        }
    }
    if let Some(t) = clean(v["title"].as_str(), 160) {
        c.execute("UPDATE work_items SET title = ?1 WHERE id = ?2", params![t, id]).map_err(|e| e.to_string())?;
    }
    if let Some(d) = v["detail"].as_str() {
        c.execute("UPDATE work_items SET detail = ?1 WHERE id = ?2", params![d.trim(), id]).map_err(|e| e.to_string())?;
    }
    if let Some(k) = v["kind"].as_str().filter(|k| KINDS.contains(k)) {
        c.execute("UPDATE work_items SET kind = ?1 WHERE id = ?2", params![k, id]).map_err(|e| e.to_string())?;
    }
    if v.get("link").is_some() {
        c.execute("UPDATE work_items SET link = ?1 WHERE id = ?2", params![https(v["link"].as_str()), id]).map_err(|e| e.to_string())?;
    }
    c.execute("UPDATE work_items SET updated_at = ?1 WHERE id = ?2", params![now(), id]).map_err(|e| e.to_string())?;
    item(c, id).ok_or_else(|| "Item not found".into())
}

pub async fn update_item(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    let i = edit_item(&app.db.conn(), &id, "owner", &v).map_err(bad)?;
    changed(&app);
    Ok(Json(i))
}

pub async fn delete_item(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let n = app.db.conn().execute("DELETE FROM work_items WHERE id = ?1", [&id]).unwrap_or(0);
    if n == 0 {
        return Err(missing("Item"));
    }
    changed(&app);
    Ok(Json(json!({"ok": true})))
}

/// Hands an item to the project's bot for its current stage: research and a prototype first,
/// the build once the owner has approved it.
pub async fn start_item(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let (i, p) = {
        let c = app.db.conn();
        let mut i = item(&c, &id).ok_or_else(|| missing("Item"))?;
        if i["stage"] == "inbox" {
            i = edit_item(&c, &id, "owner", &json!({"stage": "research"})).map_err(bad)?;
        }
        let p = project(&c, i["projectId"].as_str().unwrap_or("")).ok_or_else(|| missing("Project"))?;
        (i, p)
    };
    let bot = worker(&app, &p).ok_or_else(|| bad("No bot can take this yet"))?;
    let text = instruction(&p, &i).ok_or_else(|| bad("This item is not waiting on a bot"))?;
    hand(&app, &bot, &text);
    changed(&app);
    Ok(Json(json!({"ok": true, "bot": bot.name})))
}

fn instruction(p: &Value, i: &Value) -> Option<String> {
    let about = format!(
        "Project {} ({}{}). Item {} [{}]: {}\n{}",
        p["name"].as_str().unwrap_or(""),
        p["repo"].as_str().map(|r| format!("repo {r}")).unwrap_or_else(|| "no repo set".into()),
        p["site"].as_str().map(|s| format!(", site {s}")).unwrap_or_default(),
        i["id"].as_str().unwrap_or(""),
        i["kind"].as_str().unwrap_or(""),
        i["title"].as_str().unwrap_or(""),
        i["detail"].as_str().unwrap_or(""),
    );
    let id = i["id"].as_str().unwrap_or("");
    match i["stage"].as_str()? {
        "research" | "prototype" => Some(format!(
            "{about}\n\nResearch this first: find the cause or the best approach, then make a small prototype or a written proposal (a branch, a draft or a mockup; nothing deployed and nothing merged). Keep the project tool current: stage prototype while you build the prototype, then stage approval with detail (what you found, what you propose, what it touches) and link (the branch, draft or mockup). Stop there: the owner approves before any real build. Reply in two lines with the result."
        )),
        "building" if i["approved"] == true => Some(format!(
            "{about}\n\nThe owner approved this. Build it as proposed on a branch, test it, and set the item to stage review with the link to the change and a short note of what to check. Do not deploy or merge to the main branch; the owner does that after review. Reply in two lines with the result."
        )),
        _ => {
            let _ = id;
            None
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Watching sites

pub fn start(app: Arc<crate::runner::App>) {
    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent("zev-uptime/1")
            .build()
            .unwrap();
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(300));
        loop {
            tick.tick().await;
            let watched: Vec<Value> = projects(&app.db.conn()).into_iter().filter(|p| p["monitor"] == true && p["site"].is_string()).collect();
            for p in watched {
                let site = p["site"].as_str().unwrap_or("").to_string();
                let up = match client.get(&site).send().await {
                    Ok(r) => !r.status().is_server_error() && r.status().as_u16() != 404,
                    Err(_) => false,
                };
                checked(&app, p["id"].as_str().unwrap_or(""), up);
            }
        }
    });
}

/// Records a site check: files or bumps the "not responding" error, or closes it.
fn checked(app: &AppState, project_id: &str, up: bool) {
    let c = app.db.conn();
    let _ = c.execute("UPDATE projects SET up = ?1, checked_at = ?2 WHERE id = ?3", params![up as i64, now(), project_id]);
    let open: Option<String> = c
        .query_row(
            "SELECT id FROM work_items WHERE project_id = ?1 AND kind = 'error' AND title = ?2 AND stage NOT IN ('resolved', 'live')",
            params![project_id, DOWN],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    match (up, open) {
        (false, Some(id)) => {
            let _ = c.execute("UPDATE work_items SET count = count + 1, last_seen = ?1, updated_at = ?1 WHERE id = ?2", params![now(), id]);
        }
        (false, None) => {
            let _ = create_item(&c, project_id, "monitor", &json!({"title": DOWN, "kind": "error", "detail": "The uptime check could not open the site, or it answered with a server error."}));
        }
        (true, Some(id)) => {
            let _ = c.execute(
                "UPDATE work_items SET stage = 'resolved', detail = detail || ?1, updated_at = ?2 WHERE id = ?3",
                params!["\nBack up at the next check.", now(), id],
            );
        }
        (true, None) => return,
    }
    drop(c);
    changed(app);
}

// ---------------------------------------------------------------------------------------------
// The bots' tool

pub fn tool() -> Value {
    let mut props = serde_json::Map::new();
    props.insert("operation".into(), json!({"type":"string","enum":["list","items","add","update"]}));
    props.insert("project".into(), json!({"type":"string"}));
    props.insert("id".into(), json!({"type":"string"}));
    props.insert("title".into(), json!({"type":"string"}));
    props.insert("detail".into(), json!({"type":"string"}));
    props.insert("kind".into(), json!({"type":"string","enum":["task","bug","improvement","error"]}));
    props.insert("stage".into(), json!({"type":"string","enum":["research","prototype","approval","building","review"]}));
    props.insert("link".into(), json!({"type":"string"}));
    json!({"type": "function", "function": {"name": "project", "description": "The owner's projects board. list returns projects (id, name, repo, site). items returns a project's work items (project: name or id). add files an item: project, title, detail, kind (task, bug, improvement or error). update changes an item: id plus stage, detail, link (a branch, draft or mockup URL). Stages: research, prototype, approval, building, review. Always research and prototype first, then set approval with your proposal and stop: you may set building only after the owner approves the item, and only they mark it live or resolved.", "parameters": {"type": "object", "properties": props, "required": ["operation"], "additionalProperties": false}}})
}

pub async fn run(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    let op = v["operation"].as_str().unwrap_or("");
    let out: Result<Value, String> = {
        let c = app.db.conn();
        match op {
            "list" => Ok(json!(projects(&c))),
            "items" => {
                let p = project(&c, v["project"].as_str().unwrap_or("")).ok_or("Project not found")?;
                Ok(json!(items(&c, p["id"].as_str())))
            }
            "add" => create_item(&c, v["project"].as_str().unwrap_or(""), &bot.id, v),
            "update" => {
                let mut patch = json!({});
                for k in ["stage", "detail", "link", "title"] {
                    if !v[k].is_null() {
                        patch[k] = v[k].clone();
                    }
                }
                edit_item(&c, v["id"].as_str().ok_or("Give the item id")?, &bot.id, &patch)
            }
            _ => Err("Unknown project operation".into()),
        }
    };
    let out = out?;
    if matches!(op, "add" | "update") {
        changed(app);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> AppState {
        let dir = std::env::temp_dir().join(format!("zev-projects-test-{}", crate::short_id()));
        crate::ai::tests::app(&dir)
    }

    #[tokio::test]
    async fn a_bot_cannot_build_before_approval_or_mark_live() {
        let app = app();
        let dev = app.db.create_bot("Developer", "#111111", "waddle", "pi", None, false);
        let made = run(&app, &dev, &json!({"operation":"add","project":"acme","title":"Faster checkout","kind":"improvement"})).await.unwrap();
        let id = made["id"].as_str().unwrap().to_string();
        assert_eq!(made["stage"], "research");
        run(&app, &dev, &json!({"operation":"update","id":id,"stage":"approval","link":"https://example.com/branch"})).await.unwrap();
        assert!(run(&app, &dev, &json!({"operation":"update","id":id,"stage":"building"})).await.is_err());
        edit_item(&app.db.conn(), &id, "owner", &json!({"stage":"building"})).unwrap();
        run(&app, &dev, &json!({"operation":"update","id":id,"stage":"review"})).await.unwrap();
        run(&app, &dev, &json!({"operation":"update","id":id,"stage":"building"})).await.unwrap();
        assert!(run(&app, &dev, &json!({"operation":"update","id":id,"stage":"live"})).await.is_err());
        let p = project(&app.db.conn(), "Acme").unwrap();
        assert!(instruction(&p, &item(&app.db.conn(), &id).unwrap()).unwrap().contains("approved"));
    }

    #[test]
    fn a_down_site_files_one_error_and_closes_it_when_back() {
        let app = app();
        let pid = project(&app.db.conn(), "Beacon").unwrap()["id"].as_str().unwrap().to_string();
        checked(&app, &pid, false);
        checked(&app, &pid, false);
        let errs: Vec<Value> = items(&app.db.conn(), Some(&pid)).into_iter().filter(|i| i["kind"] == "error").collect();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0]["count"], 2);
        checked(&app, &pid, true);
        assert_eq!(item(&app.db.conn(), errs[0]["id"].as_str().unwrap()).unwrap()["stage"], "resolved");
    }
}
