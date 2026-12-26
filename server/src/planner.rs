//! Social planner and social stats (ADR 0028, 0029): the owner's brands, each brand's social
//! profiles, posts scheduled for them, and the daily figures of every profile.
//!
//! A post the owner makes is scheduled at once. A post a bot makes waits for the owner's yes
//! ("approval") before it is scheduled, because every post is public. When a scheduled post's time
//! comes, a profile linked to Facebook, Instagram, YouTube, LinkedIn or TikTok is published by the
//! server through that platform's API; every other profile is handed to the social bot, which
//! publishes it with its own browser and reports the links (or why it failed) with the `planner` tool.
//!
//! Stats come the same way: read through the API for linked profiles, and by the social bot for
//! the rest, on the owner's "Update now" or, when they turn it on, every morning at 06:00.

use crate::{
    AppState,
    db::{Bot, now},
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::{Local, NaiveDateTime, TimeZone, Timelike};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::sync::Arc;

pub const PLATFORMS: &[&str] = &["youtube", "instagram", "facebook", "x", "tiktok", "linkedin"];
const STATUSES: &[&str] = &["draft", "approval", "scheduled", "publishing", "published", "failed"];
/// A post handed to the bot that has not reported back by then is marked failed.
const PUBLISH_TIMEOUT_MS: i64 = 45 * 60 * 1000;

type Res<T = Json<Value>> = Result<T, (StatusCode, Json<Value>)>;
fn bad(msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (StatusCode::BAD_REQUEST, Json(json!({"error": msg.into()})))
}
fn missing(what: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::NOT_FOUND, Json(json!({"error": format!("{what} not found")})))
}

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS brands (
           id TEXT PRIMARY KEY,
           name TEXT NOT NULL,
           color TEXT NOT NULL,
           created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS social_profiles (
           id TEXT PRIMARY KEY,
           brand_id TEXT NOT NULL REFERENCES brands(id) ON DELETE CASCADE,
           platform TEXT NOT NULL,
           handle TEXT NOT NULL,
           url TEXT,
           created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS posts (
           id TEXT PRIMARY KEY,
           brand_id TEXT NOT NULL REFERENCES brands(id) ON DELETE CASCADE,
           title TEXT NOT NULL,
           caption TEXT NOT NULL DEFAULT '',
           media TEXT NOT NULL DEFAULT '[]',
           targets TEXT NOT NULL DEFAULT '[]',
           scheduled_at INTEGER NOT NULL,
           status TEXT NOT NULL,
           created_by TEXT NOT NULL,
           error TEXT,
           handed_at INTEGER,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS posts_when ON posts(scheduled_at);
         CREATE TABLE IF NOT EXISTS social_stats (
           profile_id TEXT NOT NULL REFERENCES social_profiles(id) ON DELETE CASCADE,
           day TEXT NOT NULL,
           followers INTEGER,
           views INTEGER,
           reach INTEGER,
           engagement INTEGER,
           posts INTEGER,
           recorded_at INTEGER NOT NULL,
           PRIMARY KEY (profile_id, day)
         );
         CREATE TABLE IF NOT EXISTS social_top (
           profile_id TEXT NOT NULL REFERENCES social_profiles(id) ON DELETE CASCADE,
           url TEXT NOT NULL,
           title TEXT NOT NULL,
           views INTEGER,
           likes INTEGER,
           comments INTEGER,
           published_at TEXT,
           updated_at INTEGER NOT NULL,
           PRIMARY KEY (profile_id, url)
         );",
    )?;
    // A profile linked to an API account (ADR 0029): `meta:<facebook|instagram>:<id>`.
    let has_api: bool = c
        .prepare("SELECT 1 FROM pragma_table_info('social_profiles') WHERE name = 'api'")?
        .exists([])?;
    if !has_api {
        c.execute_batch("ALTER TABLE social_profiles ADD COLUMN api TEXT")?;
    }
    // Phase 2: publishing proof & external post id columns on posts (backwards-compatible).
    for (col, ddl) in [
        ("proof_url", "ALTER TABLE posts ADD COLUMN proof_url TEXT"),
        ("proof_screenshot_path", "ALTER TABLE posts ADD COLUMN proof_screenshot_path TEXT"),
        ("published_via", "ALTER TABLE posts ADD COLUMN published_via TEXT"),
        ("external_post_id", "ALTER TABLE posts ADD COLUMN external_post_id TEXT"),
        ("platform_settings", "ALTER TABLE posts ADD COLUMN platform_settings TEXT NOT NULL DEFAULT '{}'"),
    ] {
        let exists: bool = c
            .prepare("SELECT 1 FROM pragma_table_info('posts') WHERE name = ?1")?
            .exists([col])?;
        if !exists {
            c.execute_batch(ddl)?;
        }
    }
    // Phase 2: per-post engagement & hold-rate stats.
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS post_stats (
           id TEXT PRIMARY KEY,
           post_id TEXT REFERENCES posts(id) ON DELETE CASCADE,
           reel_id TEXT,
           profile_id TEXT REFERENCES social_profiles(id) ON DELETE SET NULL,
           views INTEGER,
           likes INTEGER,
           comments INTEGER,
           shares INTEGER,
           saves INTEGER,
           hold_rate_3s REAL,
           avg_watch_sec REAL,
           source TEXT NOT NULL DEFAULT 'api',
           fetched_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS post_stats_post ON post_stats(post_id, fetched_at DESC);
         CREATE INDEX IF NOT EXISTS post_stats_reel ON post_stats(reel_id, fetched_at DESC);",
    )?;
    #[cfg(test)]
    test_brands(c)?;
    Ok(())
}

/// Brands the tests work with. A real installation starts with none.
#[cfg(test)]
fn test_brands(c: &Connection) -> rusqlite::Result<()> {
    if pref(c, "test_brands").is_none() {
        for (i, (name, color)) in [("Acme", "#4f7cff"), ("Beacon", "#16a394"), ("Cedar Clothing", "#c2410c")].into_iter().enumerate() {
            c.execute("INSERT INTO brands (id, name, color, created_at) VALUES (?1, ?2, ?3, ?4)", params![crate::short_id(), name, color, now() + i as i64])?;
        }
        set_pref(c, "test_brands", "1");
    }
    Ok(())
}

pub fn pref(c: &Connection, key: &str) -> Option<String> {
    c.query_row("SELECT value FROM preferences WHERE key = ?1", [key], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
}

pub fn set_pref(c: &Connection, key: &str, value: &str) {
    let _ = c.execute(
        "INSERT INTO preferences (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    );
}

fn clean(s: Option<&str>, max: usize) -> Option<String> {
    s.map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(max).collect())
}

fn valid_color(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------------------------
// Reading

fn brands(c: &Connection) -> Vec<Value> {
    let mut s = c.prepare("SELECT id, name, color FROM brands ORDER BY created_at, name").unwrap();
    let mut list: Vec<Value> = s
        .query_map([], |r| Ok(json!({"id": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?, "color": r.get::<_, String>(2)?, "profiles": []})))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    let mut p = c
        .prepare("SELECT id, brand_id, platform, handle, url, api FROM social_profiles ORDER BY created_at")
        .unwrap();
    let profiles: Vec<(String, Value)> = p
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(1)?,
                json!({"id": r.get::<_, String>(0)?, "platform": r.get::<_, String>(2)?, "handle": r.get::<_, String>(3)?, "url": r.get::<_, Option<String>>(4)?, "api": r.get::<_, Option<String>>(5)?.is_some()}),
            ))
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    for b in &mut list {
        let id = b["id"].as_str().unwrap_or("").to_string();
        b["profiles"] = Value::Array(profiles.iter().filter(|(bid, _)| *bid == id).map(|(_, p)| p.clone()).collect());
    }
    list
}

fn post_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let parse = |s: String| serde_json::from_str::<Value>(&s).unwrap_or(json!([]));
    Ok(json!({
        "id": r.get::<_, String>("id")?,
        "brandId": r.get::<_, String>("brand_id")?,
        "title": r.get::<_, String>("title")?,
        "caption": r.get::<_, String>("caption")?,
        "media": parse(r.get("media")?),
        "targets": parse(r.get("targets")?),
        "at": r.get::<_, i64>("scheduled_at")?,
        "status": r.get::<_, String>("status")?,
        "createdBy": r.get::<_, String>("created_by")?,
        "error": r.get::<_, Option<String>>("error")?,
        "proofUrl": r.get::<_, Option<String>>("proof_url").unwrap_or(None),
        "proofScreenshotPath": r.get::<_, Option<String>>("proof_screenshot_path").unwrap_or(None),
        "publishedVia": r.get::<_, Option<String>>("published_via").unwrap_or(None),
        "externalPostId": r.get::<_, Option<String>>("external_post_id").unwrap_or(None),
        "platformSettings": r
            .get::<_, Option<String>>("platform_settings")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({})),
        "createdAt": r.get::<_, i64>("created_at")?,
        "updatedAt": r.get::<_, i64>("updated_at")?,
    }))
}

pub fn latest_stats_for(c: &Connection, post_id: Option<&str>, reel_id: Option<&str>) -> Option<Value> {
    let map_row = |r: &rusqlite::Row| -> rusqlite::Result<Value> {
        Ok(json!({
            "id": r.get::<_, String>("id")?,
            "postId": r.get::<_, Option<String>>("post_id")?,
            "reelId": r.get::<_, Option<String>>("reel_id")?,
            "profileId": r.get::<_, Option<String>>("profile_id")?,
            "views": r.get::<_, Option<i64>>("views")?,
            "likes": r.get::<_, Option<i64>>("likes")?,
            "comments": r.get::<_, Option<i64>>("comments")?,
            "shares": r.get::<_, Option<i64>>("shares")?,
            "saves": r.get::<_, Option<i64>>("saves")?,
            "holdRate3s": r.get::<_, Option<f64>>("hold_rate_3s")?,
            "avgWatchSec": r.get::<_, Option<f64>>("avg_watch_sec")?,
            "source": r.get::<_, String>("source")?,
            "fetchedAt": r.get::<_, i64>("fetched_at")?,
        }))
    };
    if let Some(pid) = post_id {
        if let Ok(Some(v)) = c
            .query_row("SELECT * FROM post_stats WHERE post_id = ?1 ORDER BY fetched_at DESC LIMIT 1", [pid], map_row)
            .optional()
        {
            return Some(v);
        }
    }
    if let Some(rid) = reel_id {
        if let Ok(Some(v)) = c
            .query_row("SELECT * FROM post_stats WHERE reel_id = ?1 ORDER BY fetched_at DESC LIMIT 1", [rid], map_row)
            .optional()
        {
            return Some(v);
        }
    }
    None
}

fn posts(c: &Connection, from: i64, to: i64, brand: Option<&str>) -> Vec<Value> {
    let mut s = c
        .prepare(
            "SELECT * FROM posts WHERE scheduled_at >= ?1 AND scheduled_at < ?2 AND (?3 IS NULL OR brand_id = ?3)
             ORDER BY scheduled_at LIMIT 500",
        )
        .unwrap();
    let mut list: Vec<Value> = s.query_map(params![from, to, brand], post_row).unwrap().filter_map(Result::ok).collect();
    for p in &mut list {
        if let Some(pid) = p["id"].as_str() {
            if let Some(st) = latest_stats_for(c, Some(pid), None) {
                p["stats"] = st;
            }
        }
    }
    list
}

fn post(c: &Connection, id: &str) -> Option<Value> {
    c.query_row("SELECT * FROM posts WHERE id = ?1", [id], post_row).optional().ok().flatten()
}

fn profile(c: &Connection, id: &str) -> Option<(String, String, String)> {
    c.query_row(
        "SELECT brand_id, platform, handle FROM social_profiles WHERE id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .ok()
    .flatten()
}

/// The API account a profile posts through, if any.
fn api_of(c: &Connection, id: &str) -> Option<String> {
    c.query_row("SELECT api FROM social_profiles WHERE id = ?1", [id], |r| r.get(0)).optional().ok().flatten().flatten()
}

/// Every profile linked to an API account, for the Apps screen.
pub fn api_profiles(c: &Connection) -> Vec<Value> {
    let mut s = c
        .prepare("SELECT p.id, p.brand_id, b.name, p.api FROM social_profiles p JOIN brands b ON b.id = p.brand_id WHERE p.api IS NOT NULL")
        .unwrap();
    s.query_map([], |r| {
        Ok(json!({"profileId": r.get::<_, String>(0)?, "brandId": r.get::<_, String>(1)?, "brand": r.get::<_, String>(2)?, "api": r.get::<_, String>(3)?}))
    })
    .unwrap()
    .filter_map(Result::ok)
    .collect()
}

/// Links an API account to a brand: the brand's profile on that platform with the same name, or
/// one it had already linked to the account, takes the link; otherwise a new profile is added.
pub fn link_api_profile(app: &AppState, brand: &str, platform: &str, handle: &str, url: &str, api: &str) -> Result<String, String> {
    let c = app.db.conn();
    if brand_id(&c, brand).as_deref() != Some(brand) {
        return Err("Brand not found".into());
    }
    let bare = |h: &str| h.trim().trim_start_matches('@').to_lowercase();
    let mut s = c.prepare("SELECT id, handle, api FROM social_profiles WHERE brand_id = ?1 AND platform = ?2").map_err(|e| e.to_string())?;
    let existing: Vec<(String, String, Option<String>)> =
        s.query_map(params![brand, platform], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|e| e.to_string())?.filter_map(Result::ok).collect();
    drop(s);
    let found = existing
        .iter()
        .find(|(_, _, a)| a.as_deref() == Some(api))
        .or_else(|| existing.iter().find(|(_, h, a)| a.is_none() && bare(h) == bare(handle)));
    let id = match found {
        Some((id, _, _)) => {
            c.execute("UPDATE social_profiles SET api = ?1, url = COALESCE(url, ?2) WHERE id = ?3", params![api, url, id]).map_err(|e| e.to_string())?;
            id.clone()
        }
        None => {
            let id = crate::short_id();
            c.execute(
                "INSERT INTO social_profiles (id, brand_id, platform, handle, url, api, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, brand, platform, handle, url, api, now()],
            )
            .map_err(|e| e.to_string())?;
            id
        }
    };
    drop(c);
    changed(app, "planner");
    Ok(id)
}

fn brand_id(c: &Connection, name_or_id: &str) -> Option<String> {
    c.query_row(
        "SELECT id FROM brands WHERE id = ?1 OR lower(name) = lower(?1)",
        [name_or_id.trim()],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// Who publishes and reads stats: the bot the owner picked, else one named like Social, else ZevBot.
pub fn social_bot(app: &AppState) -> Option<Bot> {
    let chosen = pref(&app.db.conn(), "planner_bot");
    let bots = app.db.bots();
    chosen
        .and_then(|id| bots.iter().find(|b| b.id == id).cloned())
        .or_else(|| bots.iter().find(|b| b.name.to_lowercase().contains("social")).cloned())
        .or_else(|| bots.iter().find(|b| b.primary).cloned())
}

fn settings(app: &AppState) -> Value {
    let c = app.db.conn();
    json!({
        "statsDaily": pref(&c, "stats_daily").as_deref() == Some("on"),
        "bot": pref(&c, "planner_bot"),
        "statsAskedAt": pref(&c, "stats_asked_at").and_then(|v| v.parse::<i64>().ok()),
    })
}

// ---------------------------------------------------------------------------------------------
// HTTP: /api/planner

#[derive(serde::Deserialize)]
pub struct Range {
    from: Option<i64>,
    to: Option<i64>,
    brand: Option<String>,
}

pub async fn overview(State(app): State<AppState>, Query(q): Query<Range>) -> Json<Value> {
    let from = q.from.unwrap_or_else(|| now() - 45 * 86_400_000);
    let to = q.to.unwrap_or_else(|| now() + 120 * 86_400_000);
    let (brand_list, post_list) = {
        let c = app.db.conn();
        (brands(&c), posts(&c, from, to, q.brand.as_deref()))
    };
    let bot = social_bot(&app).map(|b| json!({"id": b.id, "name": b.name}));
    Json(json!({"brands": brand_list, "posts": post_list, "settings": settings(&app), "bot": bot, "platforms": PLATFORMS, "zone": crate::cron::zone()}))
}

fn changed(app: &AppState, what: &str) {
    app.send(json!({"type": "workspace", "area": what}));
}

pub async fn add_brand(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let name = clean(v["name"].as_str(), 60).ok_or_else(|| bad("Give the brand a name"))?;
    let color = v["color"].as_str().filter(|c| valid_color(c)).unwrap_or("#4f7cff");
    let id = crate::short_id();
    app.db
        .conn()
        .execute("INSERT INTO brands (id, name, color, created_at) VALUES (?1, ?2, ?3, ?4)", params![id, name, color, now()])
        .map_err(|e| bad(e.to_string()))?;
    let _ = crate::studio::starter_styles(&app.db.conn(), &id);
    changed(&app, "planner");
    Ok((StatusCode::CREATED, Json(json!({"id": id, "name": name, "color": color, "profiles": []}))))
}

pub async fn update_brand(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    let c = app.db.conn();
    if let Some(name) = clean(v["name"].as_str(), 60) {
        c.execute("UPDATE brands SET name = ?1 WHERE id = ?2", params![name, id]).map_err(|e| bad(e.to_string()))?;
    }
    if let Some(color) = v["color"].as_str().filter(|c| valid_color(c)) {
        c.execute("UPDATE brands SET color = ?1 WHERE id = ?2", params![color, id]).map_err(|e| bad(e.to_string()))?;
    }
    drop(c);
    changed(&app, "planner");
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_brand(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let n = app.db.conn().execute("DELETE FROM brands WHERE id = ?1", [&id]).unwrap_or(0);
    if n == 0 {
        return Err(missing("Brand"));
    }
    changed(&app, "planner");
    Ok(Json(json!({"ok": true})))
}

pub async fn add_profile(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let brand = v["brandId"].as_str().ok_or_else(|| bad("Pick a brand"))?;
    let platform = v["platform"].as_str().filter(|p| PLATFORMS.contains(p)).ok_or_else(|| bad("Pick a platform"))?;
    let handle = clean(v["handle"].as_str(), 80).ok_or_else(|| bad("Give the account name"))?;
    let url = clean(v["url"].as_str(), 300).filter(|u| u.starts_with("https://"));
    let id = crate::short_id();
    let c = app.db.conn();
    if brand_id(&c, brand).as_deref() != Some(brand) {
        return Err(missing("Brand"));
    }
    c.execute(
        "INSERT INTO social_profiles (id, brand_id, platform, handle, url, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, brand, platform, handle, url, now()],
    )
    .map_err(|e| bad(e.to_string()))?;
    drop(c);
    changed(&app, "planner");
    Ok((StatusCode::CREATED, Json(json!({"id": id, "platform": platform, "handle": handle, "url": url}))))
}

pub async fn delete_profile(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let n = app.db.conn().execute("DELETE FROM social_profiles WHERE id = ?1", [&id]).unwrap_or(0);
    if n == 0 {
        return Err(missing("Profile"));
    }
    changed(&app, "planner");
    Ok(Json(json!({"ok": true})))
}

/// The profiles a post goes to, each with its own caption (empty: the post's caption).
fn targets_from(c: &Connection, brand: &str, v: &Value) -> Result<Vec<Value>, String> {
    let list = v.as_array().ok_or("Pick at least one profile")?;
    let mut out = vec![];
    for t in list {
        let (id, caption) = match t {
            Value::String(id) => (id.as_str(), ""),
            _ => (t["profileId"].as_str().unwrap_or(""), t["caption"].as_str().unwrap_or("")),
        };
        let (b, platform, handle) = profile(c, id).ok_or("A profile in this post no longer exists")?;
        if b != brand {
            return Err("Every profile must belong to the post's brand".into());
        }
        if out.iter().any(|o: &Value| o["profileId"] == id) {
            continue;
        }
        out.push(json!({"profileId": id, "platform": platform, "handle": handle, "caption": caption.trim().chars().take(5000).collect::<String>(), "url": null}));
    }
    if out.is_empty() {
        return Err("Pick at least one profile".into());
    }
    Ok(out)
}

fn media_from(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|m| clean(m.as_str(), 400)).take(10).collect())
        .unwrap_or_default()
}

pub fn platform_settings_from(v: &Value) -> Value {
    let raw = v.get("platformSettings").or_else(|| v.get("platform_settings"));
    let Some(obj) = raw.and_then(Value::as_object) else {
        return json!({});
    };
    let mut out = serde_json::Map::new();
    for (k, val) in obj {
        let key = k.trim().to_ascii_lowercase();
        if PLATFORMS.contains(&key.as_str()) && val.is_object() {
            out.insert(key, val.clone());
        }
    }
    Value::Object(out)
}

fn merge_platform_settings(base: &Value, patch: &Value) -> Value {
    let mut out = base.as_object().cloned().unwrap_or_default();
    if let Some(p_obj) = patch.as_object() {
        for (k, val) in p_obj {
            let key = k.trim().to_ascii_lowercase();
            if !PLATFORMS.contains(&key.as_str()) {
                continue;
            }
            if let Some(val_obj) = val.as_object() {
                let mut cur = out.get(&key).and_then(Value::as_object).cloned().unwrap_or_default();
                for (fk, fv) in val_obj {
                    if fv.is_null() {
                        cur.remove(fk);
                    } else {
                        cur.insert(fk.clone(), fv.clone());
                    }
                }
                out.insert(key, Value::Object(cur));
            }
        }
    }
    Value::Object(out)
}

/// Creates a post. `by` is "owner" or a bot's id; a bot's post waits for the owner's yes.
pub fn create_post_for(c: &Connection, by: &str, v: &Value) -> Result<Value, String> {
    create_post(c, by, v)
}

fn create_post(c: &Connection, by: &str, v: &Value) -> Result<Value, String> {
    let brand = v["brandId"].as_str().and_then(|b| brand_id(c, b)).ok_or("Pick a brand")?;
    let title = clean(v["title"].as_str(), 120).ok_or("Give the post a short title")?;
    let caption: String = v["caption"].as_str().unwrap_or("").trim().chars().take(5000).collect();
    let at = v["at"].as_i64().ok_or("Pick a date and time")?;
    let targets = targets_from(c, &brand, &v["targets"])?;
    let wanted = v["status"].as_str().unwrap_or("scheduled");
    let status = match (by, wanted) {
        (_, "draft") => "draft",
        ("owner", _) => "scheduled",
        _ => "approval",
    };
    if status == "scheduled" && at < now() - 60_000 {
        return Err("That time has passed: pick a time from now on".into());
    }
    let id = crate::short_id();
    let ps = platform_settings_from(v);
    c.execute(
        "INSERT INTO posts (id, brand_id, title, caption, media, targets, scheduled_at, status, created_by, platform_settings, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
        params![id, brand, title, caption, json!(media_from(&v["media"])).to_string(), json!(targets).to_string(), at, status, by, ps.to_string(), now()],
    )
    .map_err(|e| e.to_string())?;
    post(c, &id).ok_or_else(|| "The post was not saved".into())
}

pub async fn add_post(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let p = create_post(&app.db.conn(), "owner", &v).map_err(bad)?;
    changed(&app, "planner");
    Ok((StatusCode::CREATED, Json(p)))
}

/// Edits a post. The owner can move it between draft and scheduled, approve a bot's post, and
/// retry a failed one; a post being published or already published keeps its status.
fn edit_post(c: &Connection, id: &str, by: &str, v: &Value) -> Result<Value, String> {
    let old = post(c, id).ok_or("Post not found")?;
    let status = old["status"].as_str().unwrap_or("");
    if matches!(status, "publishing" | "published") && v.as_object().is_some_and(|o| o.keys().any(|k| k != "status")) {
        return Err("This post is already going out and can't be changed".into());
    }
    let brand = old["brandId"].as_str().unwrap_or("").to_string();
    if let Some(t) = clean(v["title"].as_str(), 120) {
        c.execute("UPDATE posts SET title = ?1 WHERE id = ?2", params![t, id]).map_err(|e| e.to_string())?;
    }
    if let Some(cap) = v["caption"].as_str() {
        let cap: String = cap.trim().chars().take(5000).collect();
        c.execute("UPDATE posts SET caption = ?1 WHERE id = ?2", params![cap, id]).map_err(|e| e.to_string())?;
    }
    if v.get("targets").is_some() {
        let mut t = targets_from(c, &brand, &v["targets"])?;
        // Preserve already-published target proofs so editing/retrying a partially published post never double-posts.
        if let Some(old_targets) = old["targets"].as_array() {
            for target in &mut t {
                let pid = target["profileId"].as_str().unwrap_or("");
                if let Some(prev) = old_targets
                    .iter()
                    .find(|ot| ot["profileId"].as_str() == Some(pid) && ot["url"].as_str().is_some())
                {
                    target["url"] = prev["url"].clone();
                    if prev.get("via").is_some() {
                        target["via"] = prev["via"].clone();
                    }
                    if prev.get("externalId").is_some() {
                        target["externalId"] = prev["externalId"].clone();
                    }
                    target["error"] = Value::Null;
                }
            }
        }
        c.execute("UPDATE posts SET targets = ?1 WHERE id = ?2", params![json!(t).to_string(), id]).map_err(|e| e.to_string())?;
    }
    if v.get("media").is_some() {
        c.execute("UPDATE posts SET media = ?1 WHERE id = ?2", params![json!(media_from(&v["media"])).to_string(), id]).map_err(|e| e.to_string())?;
    }
    if let Some(at) = v["at"].as_i64() {
        c.execute("UPDATE posts SET scheduled_at = ?1 WHERE id = ?2", params![at, id]).map_err(|e| e.to_string())?;
    }
    if v.get("platformSettings").is_some() || v.get("platform_settings").is_some() {
        let merged = merge_platform_settings(&old["platformSettings"], &platform_settings_from(v));
        c.execute("UPDATE posts SET platform_settings = ?1 WHERE id = ?2", params![merged.to_string(), id]).map_err(|e| e.to_string())?;
    }
    if let Some(next) = v["status"].as_str() {
        if !STATUSES.contains(&next) {
            return Err("Unknown status".into());
        }
        let allowed = match (by, status, next) {
            (_, a, b) if a == b => true,
            ("owner", "draft" | "approval" | "failed" | "scheduled", "scheduled" | "draft") => true,
            (_, "draft" | "approval", "draft" | "approval") => true,
            _ => false,
        };
        if !allowed {
            return Err(format!("A {status} post can't be set to {next}"));
        }
        if next == "scheduled" {
            let at = c.query_row("SELECT scheduled_at FROM posts WHERE id = ?1", [id], |r| r.get::<_, i64>(0)).unwrap_or(0);
            if at < now() - 60_000 {
                return Err("That time has passed: pick a new time first".into());
            }
        }
        if next == "scheduled" {
            if let Some(cur) = post(c, id) {
                if let Some(mut targets) = cur["targets"].as_array().cloned() {
                    let mut dirty = false;
                    for t in &mut targets {
                        if t["url"].as_str().is_none() && t.get("error").is_some_and(|e| !e.is_null()) {
                            t["error"] = Value::Null;
                            dirty = true;
                        }
                    }
                    if dirty {
                        c.execute("UPDATE posts SET targets = ?1 WHERE id = ?2", params![json!(targets).to_string(), id]).map_err(|e| e.to_string())?;
                    }
                }
            }
        }
        c.execute("UPDATE posts SET status = ?1, error = NULL WHERE id = ?2", params![next, id]).map_err(|e| e.to_string())?;
    } else if by != "owner" && status == "scheduled" {
        // A bot changed an approved post: it needs the owner's yes again.
        c.execute("UPDATE posts SET status = 'approval' WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
    }
    c.execute("UPDATE posts SET updated_at = ?1 WHERE id = ?2", params![now(), id]).map_err(|e| e.to_string())?;
    post(c, id).ok_or_else(|| "Post not found".into())
}

pub async fn update_post(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    let p = edit_post(&app.db.conn(), &id, "owner", &v).map_err(bad)?;
    changed(&app, "planner");
    Ok(Json(p))
}

pub async fn delete_post(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let c = app.db.conn();
    let p = post(&c, &id).ok_or_else(|| missing("Post"))?;
    if p["status"] == "publishing" {
        return Err(bad("This post is being published right now"));
    }
    c.execute("DELETE FROM posts WHERE id = ?1", [&id]).map_err(|e| bad(e.to_string()))?;
    drop(c);
    changed(&app, "planner");
    Ok(Json(json!({"ok": true})))
}

fn extract_youtube_id(url: &str) -> Option<String> {
    if let Some(pos) = url.find("v=") {
        let id: String = url[pos + 2..].chars().take_while(|c| *c != '&' && *c != '#').collect();
        if !id.is_empty() {
            return Some(id);
        }
    }
    for prefix in ["youtu.be/", "/shorts/"] {
        if let Some(pos) = url.find(prefix) {
            let id: String = url[pos + prefix.len()..].chars().take_while(|c| *c != '?' && *c != '/' && *c != '#').collect();
            if !id.is_empty() {
                return Some(id);
            }
        }
    }
    None
}

pub async fn update_remote_inner(app: &AppState, id: &str, v: &Value) -> Result<Value, String> {
    let old = {
        let c = app.db.conn();
        post(&c, id).ok_or("Post not found")?
    };
    let target_filter = v["targetProfileId"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let new_title = clean(v["title"].as_str(), 120);
    let new_caption = v["caption"].as_str().map(|s| s.trim().chars().take(5000).collect::<String>());
    let patch_ps = platform_settings_from(v);
    let merged_ps = merge_platform_settings(&old["platformSettings"], &patch_ps);

    let targets = old["targets"].as_array().cloned().unwrap_or_default();
    let mut updated = vec![];
    for t in &targets {
        let pid = t["profileId"].as_str().unwrap_or("");
        if let Some(filter) = target_filter {
            if pid != filter {
                continue;
            }
        }
        let api = {
            let c = app.db.conn();
            api_of(&c, pid)
        };
        let Some(api) = api else {
            continue;
        };
        if api.starts_with("youtube:") {
            let vid = t["externalId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| t["url"].as_str().and_then(extract_youtube_id))
                .or_else(|| old["externalPostId"].as_str().filter(|s| !s.is_empty()).map(String::from))
                .or_else(|| old["proofUrl"].as_str().and_then(extract_youtube_id));
            let Some(vid) = vid else {
                return Err("This YouTube post does not have a published video id yet".into());
            };
            let res = crate::youtube::update_video(
                app,
                &api,
                &vid,
                new_title.as_deref().or_else(|| old["title"].as_str()),
                new_caption.as_deref().or_else(|| old["caption"].as_str()),
                &merged_ps["youtube"],
            )
            .await?;
            updated.push(res);
        } else if api.starts_with("meta:facebook:") {
            let fb_id = t["externalId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| old["externalPostId"].as_str().filter(|s| !s.is_empty()).map(String::from));
            if let Some(fb_id) = fb_id {
                let res = crate::meta::update_facebook_post(
                    app,
                    &api,
                    &fb_id,
                    new_caption.as_deref(),
                    &merged_ps["facebook"],
                )
                .await?;
                updated.push(res);
            }
        }
    }
    if updated.is_empty() {
        return Err("No linked published YouTube or Facebook target was found on this post to update live".into());
    }
    let saved = {
        let c = app.db.conn();
        if let Some(t) = &new_title {
            let _ = c.execute("UPDATE posts SET title = ?1 WHERE id = ?2", params![t, id]);
        }
        if let Some(cap) = &new_caption {
            let _ = c.execute("UPDATE posts SET caption = ?1 WHERE id = ?2", params![cap, id]);
        }
        c.execute(
            "UPDATE posts SET platform_settings = ?1, updated_at = ?2 WHERE id = ?3",
            params![merged_ps.to_string(), now(), id],
        )
        .map_err(|e| e.to_string())?;
        post(&c, id).ok_or("Post not found after update")?
    };
    changed(app, "planner");
    Ok(json!({ "ok": true, "updated": updated, "post": saved }))
}

pub async fn update_remote_post(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    let out = update_remote_inner(&app, &id, &v).await.map_err(bad)?;
    Ok(Json(out))
}

pub async fn update_settings(State(app): State<AppState>, Json(v): Json<Value>) -> Res {
    if let Some(id) = v["bot"].as_str() {
        app.db.bot(id).ok_or_else(|| missing("Bot"))?;
    }
    {
        let c = app.db.conn();
        if let Some(on) = v["statsDaily"].as_bool() {
            set_pref(&c, "stats_daily", if on { "on" } else { "off" });
        }
        if let Some(id) = v["bot"].as_str() {
            set_pref(&c, "planner_bot", id);
        }
    }
    changed(&app, "planner");
    Ok(Json(settings(&app)))
}

#[derive(serde::Deserialize)]
pub struct Upload {
    name: String,
}

const UPLOAD_MAX: u64 = 1024 * 1024 * 1024;

/// A picture or video the owner adds to a post: kept in the social bot's /outputs, so both the
/// API and the bot's browser can use it. Answers with the path to put in the post's media.
pub async fn upload_media(State(app): State<AppState>, Query(q): Query<Upload>, body: axum::body::Body) -> Res<(StatusCode, Json<Value>)> {
    use tokio::io::AsyncWriteExt;
    use tokio_stream::StreamExt;
    let bot = social_bot(&app).ok_or_else(|| bad("Add a bot first: it keeps the post's files"))?;
    let name: String = q.name.rsplit(['/', '\\']).next().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    let (stem, ext) = name.rsplit_once('.').unwrap_or(("", ""));
    let ext = ext.to_ascii_lowercase();
    if !matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif" | "mp4" | "mov" | "m4v" | "webm") {
        return Err(bad("Add a picture (JPG, PNG, WebP) or a video (MP4, MOV)"));
    }
    let stem: String = stem.chars().take(60).collect();
    let file = format!("planner/{}-{}.{ext}", crate::short_id(), if stem.is_empty() { "media" } else { &stem });
    let temp_dir = app.cfg.data_dir.join("planner-uploads");
    std::fs::create_dir_all(&temp_dir).map_err(|_| bad("Cannot save the file"))?;
    let temp = temp_dir.join(crate::short_id());
    let mut out = tokio::fs::File::create(&temp).await.map_err(|_| bad("Cannot save the file"))?;
    let mut stream = body.into_data_stream();
    let mut size = 0u64;
    let mut failed = None;
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            failed = Some("The upload stopped; try again");
            break;
        };
        size += chunk.len() as u64;
        if size > UPLOAD_MAX {
            failed = Some("Files can be up to 1 GB");
            break;
        }
        if out.write_all(&chunk).await.is_err() {
            failed = Some("Cannot save the file");
            break;
        }
    }
    let _ = out.flush().await;
    drop(out);
    if failed.is_none() && size == 0 {
        failed = Some("The file is empty");
    }
    let saved = match failed {
        Some(e) => Err(e.to_string()),
        None => crate::broker_files::copy_into_scratch(&app, &bot.id, &file, &temp),
    };
    let _ = std::fs::remove_file(&temp);
    saved.map_err(bad)?;
    Ok((StatusCode::CREATED, Json(json!({"path": format!("/outputs/{file}"), "size": size}))))
}

// ---------------------------------------------------------------------------------------------
// Stats: /api/stats

#[derive(serde::Deserialize)]
pub struct StatsQuery {
    brand: Option<String>,
    days: Option<i64>,
}

fn day_key(t: chrono::DateTime<Local>) -> String {
    t.format("%Y-%m-%d").to_string()
}

pub async fn stats(State(app): State<AppState>, Query(q): Query<StatsQuery>) -> Json<Value> {
    let days = q.days.unwrap_or(28).clamp(1, 365);
    let since = day_key(Local::now() - chrono::Duration::days(days - 1));
    let before = day_key(Local::now() - chrono::Duration::days(2 * days - 1));
    let c = app.db.conn();
    let all = brands(&c);
    let chosen: Vec<&Value> = all.iter().filter(|b| q.brand.as_deref().is_none_or(|id| b["id"] == id)).collect();
    let mut profiles = vec![];
    for b in &chosen {
        for p in b["profiles"].as_array().into_iter().flatten() {
            let pid = p["id"].as_str().unwrap_or("");
            let mut s = c
                .prepare("SELECT day, followers, views, reach, engagement, posts FROM social_stats WHERE profile_id = ?1 AND day >= ?2 ORDER BY day")
                .unwrap();
            let series: Vec<Value> = s
                .query_map(params![pid, before], |r| {
                    Ok(json!({"day": r.get::<_, String>(0)?, "followers": r.get::<_, Option<i64>>(1)?, "views": r.get::<_, Option<i64>>(2)?, "reach": r.get::<_, Option<i64>>(3)?, "engagement": r.get::<_, Option<i64>>(4)?, "posts": r.get::<_, Option<i64>>(5)?}))
                })
                .unwrap()
                .filter_map(Result::ok)
                .collect();
            let (now_part, prev_part): (Vec<&Value>, Vec<&Value>) = series.iter().partition(|r| r["day"].as_str().unwrap_or("") >= since.as_str());
            let sum = |rows: &[&Value], k: &str| rows.iter().filter_map(|r| r[k].as_i64()).sum::<i64>();
            let followers = now_part.iter().rev().find_map(|r| r["followers"].as_i64());
            let followers_before = now_part.iter().find_map(|r| r["followers"].as_i64()).or_else(|| prev_part.iter().rev().find_map(|r| r["followers"].as_i64()));
            let mut t = c
                .prepare("SELECT url, title, views, likes, comments, published_at FROM social_top WHERE profile_id = ?1 ORDER BY COALESCE(views, 0) DESC LIMIT 5")
                .unwrap();
            let top: Vec<Value> = t
                .query_map([pid], |r| {
                    Ok(json!({"url": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?, "views": r.get::<_, Option<i64>>(2)?, "likes": r.get::<_, Option<i64>>(3)?, "comments": r.get::<_, Option<i64>>(4)?, "publishedAt": r.get::<_, Option<String>>(5)?}))
                })
                .unwrap()
                .filter_map(Result::ok)
                .collect();
            let updated: Option<i64> = c
                .query_row("SELECT MAX(recorded_at) FROM social_stats WHERE profile_id = ?1", [pid], |r| r.get(0))
                .ok()
                .flatten();
            profiles.push(json!({
                "id": pid,
                "brandId": b["id"],
                "brand": b["name"],
                "platform": p["platform"],
                "handle": p["handle"],
                "url": p["url"],
                "followers": followers,
                "followersChange": followers.zip(followers_before).map(|(a, b)| a - b),
                "views": sum(&now_part, "views"),
                "viewsBefore": sum(&prev_part, "views"),
                "reach": sum(&now_part, "reach"),
                "engagement": sum(&now_part, "engagement"),
                "engagementBefore": sum(&prev_part, "engagement"),
                "posts": sum(&now_part, "posts"),
                "series": now_part,
                "top": top,
                "updatedAt": updated,
            }));
        }
    }
    drop(c);
    Json(json!({"days": days, "since": since, "brands": all, "profiles": profiles, "settings": settings(&app), "bot": social_bot(&app).map(|b| json!({"id": b.id, "name": b.name}))}))
}

/// Reads every API-linked profile's figures now and asks the social bot for the rest.
pub async fn refresh_stats(State(app): State<AppState>) -> Res {
    if brands(&app.db.conn()).iter().all(|b| b["profiles"].as_array().is_none_or(|p| p.is_empty())) {
        return Err(bad("Add a social profile to a brand first"));
    }
    let done = api_stats(&app).await;
    let text = stats_instruction(&app, &done);
    let bot = social_bot(&app);
    if text.is_some() && bot.is_none() && done.is_empty() {
        return Err(bad("No bot can read the stats yet"));
    }
    if let (Some(bot), Some(text)) = (&bot, &text) {
        hand(&app, bot, text);
    }
    set_pref(&app.db.conn(), "stats_asked_at", &now().to_string());
    changed(&app, "stats");
    Ok(Json(json!({"ok": true, "bot": text.and(bot).map(|b| b.name), "api": done.len()})))
}

/// Reads and records the figures of the profiles linked to an API account; returns those read.
async fn api_stats(app: &AppState) -> Vec<String> {
    let linked: Vec<(String, String)> = api_profiles(&app.db.conn())
        .iter()
        .filter_map(|p| Some((p["profileId"].as_str()?.to_string(), p["api"].as_str()?.to_string())))
        .collect();
    let day = day_key(Local::now());
    let mut done = vec![];
    for (id, api) in &linked {
        let res = if api.starts_with("youtube:") {
            crate::youtube::channel_stats(app, api).await
        } else if api.starts_with("linkedin:") {
            crate::linkedin::stats(app, api).await
        } else if api.starts_with("tiktok:") {
            crate::tiktok::stats(app, api).await
        } else {
            crate::meta::stats(app, api, &day).await
        };
        let Ok(mut figures) = res else { continue };
        figures["profile"] = json!(id);
        figures["day"] = json!(day);
        if record_stats(&app.db.conn(), &figures).is_ok() {
            done.push(id.clone());
        }
    }
    // Also refresh per-post stats for recently published API posts that carry an external_post_id.
    let recent: Vec<(String, Option<String>, String)> = {
        let c = app.db.conn();
        let mut s = c
            .prepare(
                "SELECT id, published_via, external_post_id FROM posts
                 WHERE status = 'published' AND external_post_id IS NOT NULL
                 ORDER BY updated_at DESC LIMIT 25",
            )
            .unwrap();
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .filter_map(Result::ok)
            .collect()
    };
    for (post_id, _via, ext_id) in recent {
        for (prof_id, api) in &linked {
            let fetched = if api.starts_with("youtube:") && !ext_id.contains('_') {
                crate::youtube::video_stats(app, &ext_id).await.ok()
            } else if api.starts_with("meta:") {
                crate::meta::post_insights(app, api, &ext_id).await.ok()
            } else if api.starts_with("linkedin:") {
                crate::linkedin::post_stats(app, &ext_id).await.ok()
            } else if api.starts_with("tiktok:") {
                crate::tiktok::video_stats(app, &ext_id).await.ok()
            } else {
                None
            };
            if let Some(mut v) = fetched {
                if v.as_object().is_some_and(|m| m.values().any(|x| !x.is_null())) {
                    v["postId"] = json!(post_id);
                    v["profileId"] = json!(prof_id);
                    v["source"] = json!("api");
                    let _ = record_post_stats_inner(&app.db.conn(), &v);
                    break;
                }
            }
        }
    }
    done
}

fn stats_instruction(app: &AppState, skip: &[String]) -> Option<String> {
    let list: Vec<String> = brands(&app.db.conn())
        .iter()
        .flat_map(|b| {
            let name = b["name"].as_str().unwrap_or("").to_string();
            b["profiles"].as_array().cloned().unwrap_or_default().into_iter().filter(|p| !skip.iter().any(|s| p["id"] == s.as_str())).map(move |p| {
                format!(
                    "- {} {} {} (profile {}){}",
                    name,
                    p["platform"].as_str().unwrap_or(""),
                    p["handle"].as_str().unwrap_or(""),
                    p["id"].as_str().unwrap_or(""),
                    p["url"].as_str().map(|u| format!(", {u}")).unwrap_or_default()
                )
            })
        })
        .collect();
    if list.is_empty() {
        return None;
    }
    Some(format!(
        "Social stats update: open each profile below in your browser (its analytics or insights page, signed in), read today's figures and record them with the planner tool, operation stats_record, one call per profile: profile, day (today, {}), followers, views, reach, engagement (likes + comments + shares + saves) and posts published today, plus top with up to 5 recent posts (url, title, views, likes, comments). Leave out a figure the platform does not show; never guess one. Read only: do not post, like, follow or change anything. When done, reply in one line: which profiles were updated and anything unusual (a big rise or drop).\n{}",
        day_key(Local::now()),
        list.join("\n")
    ))
}

/// Hands work to a bot as a scheduled job: it runs in the bot's queue and only its result shows.
pub fn hand(app: &AppState, bot: &Bot, text: &str) {
    if app.db.routine_pending(&bot.id, text) {
        return;
    }
    let msg = app.db.add_message(&bot.id, "routine", text, None, false, Some("queued"));
    app.push_message(&msg);
    app.enqueue(msg);
}

// ---------------------------------------------------------------------------------------------
// Scheduler: posts whose time has come go to the social bot; the daily stats run at 06:00.

pub fn start(app: Arc<crate::runner::App>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(20));
        loop {
            tick.tick().await;
            publish_due(&app);
            daily_stats(&app);
        }
    });
}

fn publish_due(app: &AppState) {
    let due: Vec<Value> = {
        let c = app.db.conn();
        let mut s = c.prepare("SELECT * FROM posts WHERE status = 'scheduled' AND scheduled_at <= ?1 ORDER BY scheduled_at LIMIT 10").unwrap();
        s.query_map([now()], post_row).unwrap().filter_map(Result::ok).collect()
    };
    let late: usize = {
        let c = app.db.conn();
        let timed_out: Vec<Value> = {
            let mut s = c
                .prepare("SELECT * FROM posts WHERE status = 'publishing' AND handed_at < ?1")
                .unwrap();
            s.query_map([now() - PUBLISH_TIMEOUT_MS], post_row)
                .unwrap()
                .filter_map(Result::ok)
                .collect()
        };
        let count = timed_out.len();
        for p in timed_out {
            let id = p["id"].as_str().unwrap_or("");
            let mut targets = p["targets"].as_array().cloned().unwrap_or_default();
            for t in &mut targets {
                if t["url"].as_str().is_none() && t["error"].as_str().is_none() {
                    t["error"] = json!("The bot did not report back within 45 minutes. Check the profiles before retrying.");
                }
            }
            finish(&c, id, &targets);
        }
        count
    };
    if due.is_empty() {
        if late > 0 {
            changed(app, "planner");
        }
        return;
    }
    let bot = social_bot(app);
    for p in due {
        let id = p["id"].as_str().unwrap_or("");
        let api = has_api(&app.db.conn(), &p);
        if !api && bot.is_none() {
            continue;
        }
        let claimed = app
            .db
            .conn()
            .execute(
                "UPDATE posts SET status = 'publishing', handed_at = ?1, updated_at = ?1 WHERE id = ?2 AND status = 'scheduled'",
                params![now(), id],
            )
            .unwrap_or(0);
        if claimed != 1 {
            continue;
        }
        if api {
            let job = crate::queue::enqueue(&app.db.conn(), "publish_post", &json!({"postId": id}), 3, None);
            if cfg!(test) {
                if let Ok(job) = job {
                    let (app, jid) = (app.clone(), job.id.clone());
                    tokio::spawn(async move {
                        let claimed_job = { crate::queue::claim(&app.db.conn(), now()).ok().flatten() };
                        if let Some(claimed_job) = claimed_job {
                            let res = execute_publish_job(&app, &claimed_job).await;
                            let c = app.db.conn();
                            match res {
                                Ok(v) => { let _ = crate::queue::complete(&c, &claimed_job.id, &v); }
                                Err(e) => { let _ = crate::queue::fail(&c, &claimed_job.id, &e, now()); }
                            }
                        } else {
                            let _ = jid;
                        }
                    });
                }
            }
        } else if let Some(bot) = &bot {
            hand(app, bot, &publish_instruction(&p));
        }
    }
    changed(app, "planner");
}

fn waiting(p: &Value) -> impl Iterator<Item = &Value> {
    p["targets"].as_array().into_iter().flatten().filter(|t| t["url"].as_str().is_none())
}

/// Returns true when the post or target explicitly requests browser-only publishing
/// (platformSettings.<platform>.publishVia == "browser" or target.publishVia == "browser").
fn target_prefers_browser(p: &Value, t: &Value) -> bool {
    let platform = t["platform"].as_str().unwrap_or("");
    let via = p
        .get("platformSettings")
        .and_then(|s| s.get(platform))
        .and_then(|s| s.get("publishVia"))
        .and_then(Value::as_str)
        .or_else(|| t.get("publishVia").and_then(Value::as_str));
    via.is_some_and(|v| v.trim().eq_ignore_ascii_case("browser"))
}

fn has_api(c: &Connection, p: &Value) -> bool {
    waiting(p).any(|t| !target_prefers_browser(p, t) && api_of(c, t["profileId"].as_str().unwrap_or("")).is_some())
}

/// Publishes a claimed post: API-linked profiles here, the rest (and any the API could not reach)
/// by the social bot. A profile that already has its link is never published again.
/// Executes a durable `publish_post` job from `queue.rs`. Idempotent: targets that already
/// have a URL are skipped so a post is never published twice.
/// Returns true for non-retryable permanent publishing errors (auth/token/permission/validation),
/// so we do not waste retries on errors that require user intervention.
pub(crate) fn is_permanent_publish_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    [
        "400",
        "401",
        "403",
        "404",
        "422",
        "unauthorized",
        "forbidden",
        "invalid token",
        "token expired",
        "expired token",
        "access token",
        "invalid_grant",
        "oauth",
        "permission",
        "not connected",
        "account disconnected",
        "validation",
        "unsupported media",
        "invalid parameter",
        "post not found",
        "no bot can publish",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

pub async fn execute_publish_job(app: &AppState, job: &crate::queue::Job) -> Result<Value, String> {
    let post_id = job.payload["postId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{}Missing postId in publish_post job", crate::queue::PERMANENT_PREFIX))?;
    let Some(p) = post(&app.db.conn(), post_id) else {
        return Err(format!("{}Post {post_id} not found", crate::queue::PERMANENT_PREFIX));
    };
    if p["status"] == "published" {
        return Ok(json!({ "ok": true, "postId": post_id, "alreadyPublished": true }));
    }
    let bot = social_bot(app);
    let can_retry = job.attempts < job.max_attempts;
    publish_post(app, p, bot, can_retry).await?;
    Ok(json!({ "ok": true, "postId": post_id }))
}

async fn publish_post(app: &AppState, p: Value, bot: Option<Bot>, can_retry: bool) -> Result<(), String> {
    let id = p["id"].as_str().unwrap_or("").to_string();
    let title = p["title"].as_str().unwrap_or("").to_string();
    let caption = p["caption"].as_str().unwrap_or("").to_string();
    let media: Vec<String> = p["media"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    let ps = p.get("platformSettings").cloned().unwrap_or_else(|| json!({}));
    let bots: Vec<String> = bot.iter().map(|b| b.id.clone()).collect();
    let mut targets = p["targets"].as_array().cloned().unwrap_or_default();
    let mut browser = vec![];
    for (i, t) in targets.iter_mut().enumerate() {
        if t["url"].as_str().is_some() {
            continue;
        }
        if target_prefers_browser(&p, t) {
            t["via"] = json!("browser");
            t["note"] = json!("Browser-only publishing (publishVia=browser)");
            browser.push(i);
            continue;
        }
        let api = api_of(&app.db.conn(), t["profileId"].as_str().unwrap_or(""));
        let Some(api) = api else {
            browser.push(i);
            continue;
        };
        let own = t["caption"].as_str().filter(|c| !c.is_empty()).unwrap_or(&caption).to_string();
        if api.starts_with("youtube:") {
            match crate::youtube::publish_with_settings(app, &api, &title, &own, &media, &ps["youtube"]).await {
                crate::youtube::Outcome::Posted { url, external_id } => {
                    t["url"] = json!(url);
                    t["via"] = json!("api");
                    t["externalId"] = json!(external_id);
                    t["error"] = Value::Null;
                }
                crate::youtube::Outcome::Browser(why) => {
                    t["via"] = json!("browser");
                    t["note"] = json!(why);
                    browser.push(i);
                }
                crate::youtube::Outcome::Failed(why) => {
                    t["via"] = json!("api");
                    t["error"] = json!(why);
                }
            }
        } else if api.starts_with("linkedin:") {
            match crate::linkedin::publish_with_settings(app, &api, &title, &own, &media, &ps["linkedin"]).await {
                crate::linkedin::Outcome::Posted { url, external_id } => {
                    t["url"] = json!(url);
                    t["via"] = json!("api");
                    t["externalId"] = json!(external_id);
                    t["error"] = Value::Null;
                }
                crate::linkedin::Outcome::Browser(why) => {
                    t["via"] = json!("browser");
                    t["note"] = json!(why);
                    browser.push(i);
                }
                crate::linkedin::Outcome::Failed(why) => {
                    t["via"] = json!("api");
                    t["error"] = json!(why);
                }
            }
        } else if api.starts_with("tiktok:") {
            match crate::tiktok::publish_with_settings(app, &api, &title, &own, &media, &ps["tiktok"]).await {
                crate::tiktok::Outcome::Posted { url, external_id } => {
                    t["url"] = json!(url);
                    t["via"] = json!("api");
                    t["externalId"] = json!(external_id);
                    t["error"] = Value::Null;
                }
                crate::tiktok::Outcome::Browser(why) => {
                    t["via"] = json!("browser");
                    t["note"] = json!(why);
                    browser.push(i);
                }
                crate::tiktok::Outcome::Failed(why) => {
                    t["via"] = json!("api");
                    t["error"] = json!(why);
                }
            }
        } else {
            let meta_key = if api.starts_with("meta:instagram:") { "instagram" } else { "facebook" };
            let (outcome, ext_id) = crate::meta::publish_with_settings(app, &bots, &api, &own, &media, &ps[meta_key]).await;
            match outcome {
                crate::meta::Outcome::Posted(url) => {
                    t["url"] = json!(url);
                    t["via"] = json!("api");
                    if let Some(eid) = ext_id {
                        t["externalId"] = json!(eid);
                    }
                    t["error"] = Value::Null;
                }
                crate::meta::Outcome::Browser(why) => {
                    t["via"] = json!("browser");
                    t["note"] = json!(why);
                    browser.push(i);
                }
                crate::meta::Outcome::Failed(why) => {
                    t["via"] = json!("api");
                    t["error"] = json!(why);
                }
            }
        }
    }
    let c = app.db.conn();
    let _ = c.execute(
        "UPDATE posts SET targets = ?1, updated_at = ?2 WHERE id = ?3 AND status = 'publishing'",
        params![json!(targets).to_string(), now(), id],
    );
    if !browser.is_empty() {
        if let Some(bot) = &bot {
            let mut rest = p.clone();
            rest["targets"] = json!(browser.iter().map(|i| targets[*i].clone()).collect::<Vec<_>>());
            drop(c);
            hand(app, bot, &publish_instruction(&rest));
            changed(app, "planner");
            return Ok(());
        }
        for i in &browser {
            targets[*i]["error"] = json!("No bot can publish this profile with the browser");
        }
    }
    let failed_targets: Vec<&Value> = targets
        .iter()
        .filter(|t| t["url"].as_str().is_none() && t["error"].as_str().is_some())
        .collect();
    if !failed_targets.is_empty() {
        let summary: String = failed_targets
            .iter()
            .map(|t| {
                format!(
                    "{} {}: {}",
                    t["platform"].as_str().unwrap_or(""),
                    t["handle"].as_str().unwrap_or(""),
                    t["error"].as_str().unwrap_or("not published")
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
            .chars()
            .take(600)
            .collect();
        let all_permanent = failed_targets
            .iter()
            .all(|t| is_permanent_publish_error(t["error"].as_str().unwrap_or("")));
        if can_retry && !all_permanent {
            // Keep status as 'publishing' with partial progress saved so the queue retries only failed targets.
            let _ = c.execute(
                "UPDATE posts SET error = ?1, targets = ?2, updated_at = ?3 WHERE id = ?4 AND status = 'publishing'",
                params![format!("Retrying after transient error: {summary}"), json!(targets).to_string(), now(), id],
            );
            drop(c);
            changed(app, "planner");
            return Err(summary);
        }
        finish(&c, &id, &targets);
        drop(c);
        changed(app, "planner");
        return Err(if all_permanent {
            format!("{}{summary}", crate::queue::PERMANENT_PREFIX)
        } else {
            summary
        });
    }
    finish(&c, &id, &targets);
    drop(c);
    changed(app, "planner");
    Ok(())
}

/// Sets a post published, or failed with the reason of each profile that could not be published.
/// (A profile the bot reported published without a link still counts as published.)
fn finish(c: &Connection, id: &str, targets: &[Value]) {
    let missing: Vec<String> = targets
        .iter()
        .filter(|t| t["url"].as_str().is_none() && t["error"].as_str().is_some())
        .map(|t| {
            format!(
                "{} {}: {}",
                t["platform"].as_str().unwrap_or(""),
                t["handle"].as_str().unwrap_or(""),
                t["error"].as_str().unwrap_or("not published")
            )
        })
        .collect();
    let (status, error) = if missing.is_empty() { ("published", None) } else { ("failed", Some(missing.join("; ").chars().take(600).collect::<String>())) };
    let first_url = targets.iter().find_map(|t| t["url"].as_str()).map(String::from);
    let first_via = targets.iter().find_map(|t| t["via"].as_str()).unwrap_or("browser").to_string();
    let first_ext = targets.iter().find_map(|t| t["externalId"].as_str()).map(String::from);
    let t_now = now();
    let _ = c.execute(
        "UPDATE posts
         SET status = ?1, error = ?2, targets = ?3,
             proof_url = COALESCE(proof_url, ?4),
             published_via = COALESCE(published_via, ?5),
             external_post_id = COALESCE(external_post_id, ?6),
             updated_at = ?7
         WHERE id = ?8 AND status = 'publishing'",
        params![status, error, json!(targets).to_string(), first_url, first_via, first_ext, t_now, id],
    );
    if status == "published" {
        let _ = c.execute(
            "UPDATE content_reels SET status = 'published', updated_at = ?1 WHERE planner_post_id = ?2",
            params![t_now, id],
        );
    }
}

fn publish_instruction(p: &Value) -> String {
    let caption = p["caption"].as_str().unwrap_or("");
    let lines: Vec<String> = waiting(p)
        .map(|t| {
            let own = t["caption"].as_str().filter(|c| !c.is_empty()).unwrap_or(caption);
            format!(
                "- {} {} (profile {})\n  Caption: {}",
                t["platform"].as_str().unwrap_or(""),
                t["handle"].as_str().unwrap_or(""),
                t["profileId"].as_str().unwrap_or(""),
                own.replace('\n', "\n  ")
            )
        })
        .collect();
    let media: Vec<&str> = p["media"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let settings_note = p.get("platformSettings")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty())
        .map(|m| format!("\nPlatform settings to apply: {}", Value::Object(m.clone())))
        .unwrap_or_default();
    let has_first_comment = waiting(p).any(|t| {
        let plat = t["platform"].as_str().unwrap_or("");
        p.get("platformSettings")
            .and_then(|s| s.get(plat))
            .and_then(|s| s.get("firstComment"))
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|c| !c.is_empty())
    });
    let comment_note = if has_first_comment {
        "\nIf platformSettings includes a firstComment for a target, post that first comment after publishing."
    } else {
        ""
    };
    format!(
        "Scheduled post {id}: the owner approved it and its time has come. Publish it now with your browser, signed in to each account below, exactly as written: no other text, no other accounts. Media: {media}.\n{lines}{settings_note}{comment_note}\nThen call the planner tool once: operation published with id {id} and links (profile id to the post's public URL), or operation failed with id {id}, reason, and links for any profile that did publish. Reply in one line with the result.",
        id = p["id"].as_str().unwrap_or(""),
        media = if media.is_empty() { "none".into() } else { media.join(", ") },
        lines = lines.join("\n"),
    )
}

fn daily_stats(app: &AppState) {
    let t = Local::now();
    if t.hour() != 6 || t.minute() > 1 {
        return;
    }
    let today = day_key(t);
    {
        let c = app.db.conn();
        if pref(&c, "stats_daily").as_deref() != Some("on") || pref(&c, "stats_daily_ran").as_deref() == Some(today.as_str()) {
            return;
        }
        set_pref(&c, "stats_daily_ran", &today);
        set_pref(&c, "stats_asked_at", &now().to_string());
    }
    let app = app.clone();
    tokio::spawn(async move {
        let done = api_stats(&app).await;
        if let (Some(bot), Some(text)) = (social_bot(&app), stats_instruction(&app, &done)) {
            hand(&app, &bot, &text);
        }
        changed(&app, "stats");
    });
}

// ---------------------------------------------------------------------------------------------
// The bots' tool

pub fn tool() -> Value {
    let mut props = serde_json::Map::new();
    props.insert("operation".into(), json!({"type":"string","enum":["brands","list","create","update","update_published","update_remote","delete","published","failed","stats_record","stats_read","brand_add","brand_update","brand_delete","profile_add","profile_delete"]}));
    props.insert("platformSettings".into(), json!({"type":"object","description":"Per-platform advanced settings keyed by platform name: youtube ({publishVia: browser|api, privacyStatus: public|unlisted|private, firstComment, tags, thumbnail, containsSyntheticMedia: bool, defaultLanguage, defaultAudioLanguage, categoryId, selfDeclaredMadeForKids: bool, license: youtube|creativeCommon, embeddable: bool, publicStatsViewable: bool, notifySubscribers: bool, publishAt, playlistId}), instagram ({mediaType: REELS|FEED|STORIES, coverUrl, thumbOffset, shareToFeed: bool, audioName, locationId, collaborators, altText, firstComment}), facebook ({title, thumbnail, published: bool, scheduledPublishTime, firstComment}), tiktok ({privacyLevel, isAigc: bool, disableComment: bool, disableDuet: bool, disableStitch: bool, videoCoverTimestampMs, brandContentToggle: bool, brandOrganicToggle: bool, autoAddMusic: bool}), linkedin ({visibility: PUBLIC|CONNECTIONS, feedDistribution: MAIN_FEED|NONE, title, altText, disableReshare: bool, firstComment}), x ({replySettings, altText, replyToTweetId})."}));
    props.insert("targetProfileId".into(), json!({"type":"string","description":"Optional profile id when calling update_published to target one published platform."}));
    props.insert("name".into(), json!({"type":"string","description":"Brand name for brand_add or brand_update."}));
    props.insert("color".into(), json!({"type":"string","description":"#rrggbb"}));
    props.insert("platform".into(), json!({"type":"string","enum":PLATFORMS}));
    props.insert("handle".into(), json!({"type":"string","description":"Account name, e.g. @dawnbot."}));
    props.insert("url".into(), json!({"type":"string","description":"https link to the account."}));
    props.insert("id".into(), json!({"type":"string"}));
    props.insert("brand".into(), json!({"type":"string","description":"Brand name or id."}));
    props.insert("title".into(), json!({"type":"string"}));
    props.insert("caption".into(), json!({"type":"string"}));
    props.insert("profiles".into(), json!({"type":"array","items":{"type":"string"}}));
    props.insert("captions".into(), json!({"type":"object","additionalProperties":{"type":"string"}}));
    props.insert("at".into(), json!({"type":"string","description":"YYYY-MM-DD HH:MM local time."}));
    props.insert("media".into(), json!({"type":"array","items":{"type":"string"}}));
    props.insert("from".into(), json!({"type":"string"}));
    props.insert("to".into(), json!({"type":"string"}));
    props.insert("links".into(), json!({"type":"object","additionalProperties":{"type":"string"}}));
    props.insert("reason".into(), json!({"type":"string"}));
    props.insert("profile".into(), json!({"type":"string"}));
    props.insert("day".into(), json!({"type":"string"}));
    props.insert("followers".into(), json!({"type":"integer","minimum":0}));
    props.insert("views".into(), json!({"type":"integer","minimum":0}));
    props.insert("reach".into(), json!({"type":"integer","minimum":0}));
    props.insert("engagement".into(), json!({"type":"integer","minimum":0}));
    props.insert("posts".into(), json!({"type":"integer","minimum":0}));
    props.insert("top".into(), json!({"type":"array","maxItems":5,"items":{"type":"object","properties":{"url":{"type":"string"},"title":{"type":"string"},"views":{"type":"integer"},"likes":{"type":"integer"},"comments":{"type":"integer"},"published_at":{"type":"string"}},"required":["url","title"],"additionalProperties":false}}));
    props.insert("days".into(), json!({"type":"integer","minimum":1,"maximum":365}));
    json!({"type": "function", "function": {"name": "planner", "description": "The owner's social media planner and stats. brands lists brands with their profiles (ids). brand_add adds a brand (name, optional color); brand_update renames or recolours one (brand, name, color); brand_delete removes a brand with its accounts and posts (brand). profile_add adds an account to a brand (brand, platform, handle, url); profile_delete removes one (profile). Do these yourself when the owner asks: they need nothing from them. list shows posts (from/to as YYYY-MM-DD, optional brand). create adds a post: brand, title, caption, profiles (profile ids; captions as {profile id: caption} for a different text per platform), at (local time YYYY-MM-DD HH:MM, in the server's zone), media (relative /outputs or workspace paths). Your posts wait for the owner's approval in the planner before they are scheduled; tell them in one line that it is waiting. update changes your post (id plus fields); a changed post needs their approval again. published reports a post you published: id and links {profile id: public URL}. failed reports one you could not publish: id and reason. stats_record saves one profile's figures for a day: profile, day (YYYY-MM-DD), followers, views, reach, engagement, posts, top (up to 5 recent posts: url, title, views, likes, comments, published_at); only figures the platform shows, never guesses. stats_read returns the dashboard figures: optional brand and days (7, 28 or 90). Never publish a post that is not handed to you as scheduled. Profiles linked to Facebook or Instagram in Apps are published and read by the server through the API, so you are handed only the other profiles.", "parameters": {"type": "object", "properties": props, "required": ["operation"], "additionalProperties": false}}})
}

/// Local "YYYY-MM-DD HH:MM" (or a date alone) to epoch milliseconds.
pub fn parse_local_ms(s: &str) -> Option<i64> {
    local_ms(s)
}

fn local_ms(s: &str) -> Option<i64> {
    let s = s.trim().replace('T', " ");
    let t = NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M")
        .or_else(|_| NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S"))
        .or_else(|_| chrono::NaiveDate::parse_from_str(&s, "%Y-%m-%d").map(|d| d.and_hms_opt(0, 0, 0).unwrap()))
        .ok()?;
    Local.from_local_datetime(&t).earliest().map(|t| t.timestamp_millis())
}

fn local_text(ms: i64) -> String {
    Local.timestamp_millis_opt(ms).single().map(|t| t.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

fn for_bot(p: &Value) -> Value {
    let mut p = p.clone();
    if let Some(at) = p["at"].as_i64() {
        p["at"] = json!(local_text(at));
    }
    p
}

/// Brand and account changes, done exactly as the planner page does them.
async fn run_brands(app: &AppState, op: &str, v: &Value) -> Result<Value, String> {
    use axum::http::Method;
    let brand = || -> Result<String, String> {
        let key = v["brand"].as_str().or(v["id"].as_str()).ok_or("Give the brand name or id")?;
        brand_id(&app.db.conn(), key).ok_or_else(|| "Brand not found: use brands for the names".into())
    };
    let (method, path, body) = match op {
        "brand_add" => (Method::POST, "/planner/brands".to_string(), json!({"name": v["name"], "color": v["color"]})),
        "brand_update" => (Method::PATCH, format!("/planner/brands/{}", brand()?), json!({"name": v["name"], "color": v["color"]})),
        "brand_delete" => (Method::DELETE, format!("/planner/brands/{}", brand()?), json!({})),
        "profile_add" => (
            Method::POST,
            "/planner/profiles".to_string(),
            json!({"brandId": brand()?, "platform": v["platform"], "handle": v["handle"], "url": v["url"]}),
        ),
        _ => {
            let id = v["profile"].as_str().or(v["id"].as_str()).filter(|id| profile(&app.db.conn(), id).is_some()).ok_or("Profile not found: use brands for the ids")?;
            (Method::DELETE, format!("/planner/profiles/{id}"), json!({}))
        }
    };
    crate::app_actions::call(app, &method, &path, Some(&body)).await
}

pub async fn run(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    let op = v["operation"].as_str().unwrap_or("");
    if matches!(op, "brand_add" | "brand_update" | "brand_delete" | "profile_add" | "profile_delete") {
        return run_brands(app, op, v).await;
    }
    if matches!(op, "update_published" | "update_remote") {
        let id = v["id"].as_str().ok_or("Give the post id")?;
        return update_remote_inner(app, id, v).await;
    }
    let result: Result<Value, String> = {
        let c = app.db.conn();
        match op {
            "brands" => Ok(json!(brands(&c))),
            "list" => {
                let from = v["from"].as_str().and_then(local_ms).unwrap_or_else(|| now() - 7 * 86_400_000);
                let to = v["to"].as_str().and_then(local_ms).map(|t| t + 86_400_000).unwrap_or_else(|| now() + 60 * 86_400_000);
                let brand = v["brand"].as_str().and_then(|b| brand_id(&c, b));
                Ok(json!(posts(&c, from, to, brand.as_deref()).iter().map(for_bot).collect::<Vec<_>>()))
            }
            "create" => {
                let at = v["at"].as_str().and_then(local_ms).ok_or("Give at as YYYY-MM-DD HH:MM")?;
                let captions = v["captions"].as_object();
                let targets: Vec<Value> = v["profiles"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|id| json!({"profileId": id, "caption": captions.and_then(|m| m.get(id)).and_then(Value::as_str).unwrap_or("")}))
                    .collect();
                let input = json!({"brandId": v["brand"], "title": v["title"], "caption": v["caption"], "at": at, "targets": targets, "media": v["media"], "platformSettings": v["platformSettings"], "status": "approval"});
                create_post(&c, &bot.id, &input).map(|p| json!({"post": for_bot(&p), "note": "Saved. It waits for the owner's approval in the planner; it is not scheduled until they approve it."}))
            }
            "update" => {
                let id = v["id"].as_str().ok_or("Give the post id")?;
                let mut input = json!({});
                for k in ["title", "caption", "media", "platformSettings"] {
                    if !v[k].is_null() {
                        input[k] = v[k].clone();
                    }
                }
                if let Some(at) = v["at"].as_str() {
                    input["at"] = json!(local_ms(at).ok_or("Give at as YYYY-MM-DD HH:MM")?);
                }
                if let Some(ids) = v["profiles"].as_array() {
                    let captions = v["captions"].as_object();
                    input["targets"] = json!(ids.iter().filter_map(Value::as_str).map(|id| json!({"profileId": id, "caption": captions.and_then(|m| m.get(id)).and_then(Value::as_str).unwrap_or("")})).collect::<Vec<_>>());
                }
                edit_post(&c, id, &bot.id, &input).map(|p| for_bot(&p))
            }
            "delete" => {
                let id = v["id"].as_str().ok_or("Give the post id")?;
                let p = post(&c, id).ok_or("Post not found")?;
                if p["status"] == "publishing" {
                    return Err("This post is being published right now".into());
                }
                c.execute("DELETE FROM posts WHERE id=?1", params![id]).map_err(|_| "Could not delete post")?;
                Ok(json!({"ok": true, "deleted": id}))
            }
            "published" | "failed" => {
                let id = v["id"].as_str().ok_or("Give the post id")?;
                let p = post(&c, id).ok_or("Post not found")?;
                if p["status"] != "publishing" {
                    return Err("Only a post handed to you for publishing can be reported".into());
                }
                let links = v["links"].as_object().cloned().unwrap_or_default();
                let mut targets = p["targets"].as_array().cloned().unwrap_or_default();
                for t in &mut targets {
                    if t["url"].as_str().is_some() {
                        continue;
                    }
                    let key = t["profileId"].as_str().unwrap_or("").to_string();
                    let platform = t["platform"].as_str().unwrap_or("").to_string();
                    if let Some(url) = links
                        .get(&key)
                        .or_else(|| links.get(&platform))
                        .and_then(Value::as_str)
                        .filter(|u| u.starts_with("https://"))
                    {
                        t["url"] = json!(url);
                        t["via"] = json!("browser");
                        t["error"] = Value::Null;
                    } else if op == "published" && t["via"].as_str() != Some("api") {
                        t["error"] = Value::Null;
                    }
                }
                if op == "failed" {
                    let reason = clean(v["reason"].as_str(), 400)
                        .unwrap_or_else(|| "The bot could not publish it".into());
                    let only_profile = v["profileId"].as_str().or_else(|| v["profile"].as_str());
                    let only_platform = v["platform"].as_str();
                    for t in &mut targets {
                        // Never mark an already-published target as failed.
                        if t["url"].as_str().is_some() {
                            continue;
                        }
                        if let Some(pid) = only_profile {
                            if t["profileId"].as_str() != Some(pid) {
                                continue;
                            }
                        } else if let Some(plat) = only_platform {
                            if t["platform"].as_str() != Some(plat) {
                                continue;
                            }
                        }
                        if t["error"].as_str().is_none() {
                            t["error"] = json!(reason);
                        }
                    }
                }
                finish(&c, id, &targets);
                Ok(json!({"ok": true}))
            }
            "stats_record" => record_stats(&c, v),
            "stats_read" => Ok(Value::Null),
            _ => Err("Unknown planner operation".into()),
        }
    };
    let result = result?;
    if op == "stats_read" {
        let brand = v["brand"].as_str().and_then(|b| brand_id(&app.db.conn(), b));
        let Json(view) = stats(State(app.clone()), Query(StatsQuery { brand, days: v["days"].as_i64() })).await;
        return Ok(view);
    }
    if !matches!(op, "brands" | "list") {
        changed(app, if op == "stats_record" { "stats" } else { "planner" });
    }
    Ok(result)
}

fn record_stats(c: &Connection, v: &Value) -> Result<Value, String> {
    let pid = v["profile"].as_str().ok_or("Give the profile id")?;
    profile(c, pid).ok_or("Profile not found: use brands for the ids")?;
    let day = v["day"].as_str().unwrap_or("").trim().to_string();
    if chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d").is_err() {
        return Err("Give day as YYYY-MM-DD".into());
    }
    let n = |k: &str| v[k].as_i64().filter(|x| *x >= 0);
    c.execute(
        "INSERT INTO social_stats (profile_id, day, followers, views, reach, engagement, posts, recorded_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(profile_id, day) DO UPDATE SET
           followers = COALESCE(excluded.followers, followers), views = COALESCE(excluded.views, views), reach = COALESCE(excluded.reach, reach),
           engagement = COALESCE(excluded.engagement, engagement), posts = COALESCE(excluded.posts, posts), recorded_at = excluded.recorded_at",
        params![pid, day, n("followers"), n("views"), n("reach"), n("engagement"), n("posts"), now()],
    )
    .map_err(|e| e.to_string())?;
    for t in v["top"].as_array().into_iter().flatten().take(5) {
        let (Some(url), Some(title)) = (clean(t["url"].as_str(), 400).filter(|u| u.starts_with("https://")), clean(t["title"].as_str(), 200)) else {
            continue;
        };
        c.execute(
            "INSERT INTO social_top (profile_id, url, title, views, likes, comments, published_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(profile_id, url) DO UPDATE SET title = excluded.title, views = excluded.views, likes = excluded.likes,
               comments = excluded.comments, published_at = COALESCE(excluded.published_at, published_at), updated_at = excluded.updated_at",
            params![pid, url, title, t["views"].as_i64(), t["likes"].as_i64(), t["comments"].as_i64(), clean(t["published_at"].as_str(), 40), now()],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(json!({"ok": true}))
}


// ---------------------------------------------------------------------------------------------
// Phase 2: Publishing proof & per-post stats (HTTP + bot tools)

pub fn record_publish_proof_inner(c: &Connection, post_id: &str, v: &Value) -> Result<Value, String> {
    let existing = post(c, post_id).ok_or("Post not found")?;
    let proof_url = clean(v["proofUrl"].as_str().or_else(|| v["url"].as_str()), 500)
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"));
    let proof_shot = clean(v["proofScreenshotPath"].as_str().or_else(|| v["screenshot"].as_str()), 500);
    let via = match v["publishedVia"].as_str().or_else(|| v["via"].as_str()).unwrap_or("browser") {
        "api" => "api",
        "pc" => "pc",
        _ => "browser",
    };
    let ext_id = clean(v["externalPostId"].as_str().or_else(|| v["externalId"].as_str()), 160);
    let t = now();
    c.execute(
        "UPDATE posts
         SET proof_url = COALESCE(?1, proof_url),
             proof_screenshot_path = COALESCE(?2, proof_screenshot_path),
             published_via = ?3,
             external_post_id = COALESCE(?4, external_post_id),
             status = CASE WHEN status IN ('publishing', 'scheduled', 'failed') THEN 'published' ELSE status END,
             error = NULL,
             updated_at = ?5
         WHERE id = ?6",
        params![proof_url, proof_shot, via, ext_id, t, post_id],
    )
    .map_err(|e| e.to_string())?;
    let _ = c.execute(
        "UPDATE content_reels SET status = 'published', updated_at = ?1 WHERE planner_post_id = ?2",
        params![t, post_id],
    );
    let updated = post(c, post_id).unwrap_or(existing);
    Ok(json!({ "ok": true, "post": updated }))
}

pub fn record_post_stats_inner(c: &Connection, v: &Value) -> Result<Value, String> {
    let post_id = clean(v["postId"].as_str(), 40);
    let reel_id = clean(v["reelId"].as_str(), 40);
    if post_id.is_none() && reel_id.is_none() {
        return Err("Provide postId or reelId".into());
    }
    let profile_id = clean(v["profileId"].as_str(), 40);
    let n = |k: &str| v[k].as_i64().filter(|x| *x >= 0);
    let f = |k: &str| v[k].as_f64().filter(|x| *x >= 0.0);
    let source = match v["source"].as_str().unwrap_or("browser") {
        "api" => "api",
        "pc" => "pc",
        _ => "browser",
    };
    let id = crate::short_id();
    let t = now();
    c.execute(
        "INSERT INTO post_stats (id, post_id, reel_id, profile_id, views, likes, comments, shares, saves, hold_rate_3s, avg_watch_sec, source, fetched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            id,
            post_id,
            reel_id,
            profile_id,
            n("views"),
            n("likes"),
            n("comments"),
            n("shares"),
            n("saves"),
            f("holdRate3s"),
            f("avgWatchSec"),
            source,
            t
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "id": id,
        "postId": post_id,
        "reelId": reel_id,
        "fetchedAt": t,
    }))
}

pub async fn set_post_proof(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    let out = record_publish_proof_inner(&app.db.conn(), &id, &v).map_err(bad)?;
    changed(&app, "planner");
    app.send(json!({ "type": "workspace", "area": "content" }));
    Ok(Json(out))
}

pub async fn add_post_stats(State(app): State<AppState>, Path(id): Path<String>, Json(mut v): Json<Value>) -> Res {
    v["postId"] = json!(id);
    let out = record_post_stats_inner(&app.db.conn(), &v).map_err(bad)?;
    changed(&app, "stats");
    changed(&app, "planner");
    Ok(Json(out))
}

pub async fn stats_posts(State(app): State<AppState>, Query(q): Query<StatsQuery>) -> Json<Value> {
    let c = app.db.conn();
    let brand = q.brand.as_deref().and_then(|b| brand_id(&c, b));
    let mut s = c
        .prepare(
            "SELECT p.id, p.brand_id, p.title, p.scheduled_at, p.status, p.published_via, p.proof_url, p.proof_screenshot_path, p.external_post_id,
                    ps.views, ps.likes, ps.comments, ps.shares, ps.saves, ps.hold_rate_3s, ps.avg_watch_sec, ps.source, ps.fetched_at
             FROM posts p
             LEFT JOIN post_stats ps ON ps.id = (
                 SELECT id FROM post_stats WHERE post_id = p.id ORDER BY fetched_at DESC LIMIT 1
             )
             WHERE p.status = 'published' AND (?1 IS NULL OR p.brand_id = ?1)
             ORDER BY p.scheduled_at DESC LIMIT 100",
        )
        .unwrap();
    let items: Vec<Value> = s
        .query_map([brand], |r| {
            Ok(json!({
                "postId": r.get::<_, String>(0)?,
                "brandId": r.get::<_, String>(1)?,
                "title": r.get::<_, String>(2)?,
                "at": r.get::<_, i64>(3)?,
                "status": r.get::<_, String>(4)?,
                "publishedVia": r.get::<_, Option<String>>(5)?,
                "proofUrl": r.get::<_, Option<String>>(6)?,
                "proofScreenshotPath": r.get::<_, Option<String>>(7)?,
                "externalPostId": r.get::<_, Option<String>>(8)?,
                "views": r.get::<_, Option<i64>>(9)?,
                "likes": r.get::<_, Option<i64>>(10)?,
                "comments": r.get::<_, Option<i64>>(11)?,
                "shares": r.get::<_, Option<i64>>(12)?,
                "saves": r.get::<_, Option<i64>>(13)?,
                "holdRate3s": r.get::<_, Option<f64>>(14)?,
                "avgWatchSec": r.get::<_, Option<f64>>(15)?,
                "source": r.get::<_, Option<String>>(16)?,
                "fetchedAt": r.get::<_, Option<i64>>(17)?,
            }))
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    Json(json!({ "posts": items }))
}

pub fn phase2_tools() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "record_publish_proof",
                "description": "Record publishing proof for a planner post published via browser, PC, or API (proofUrl, proofScreenshotPath, publishedVia: api|browser|pc, externalPostId).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "postId": { "type": "string" },
                        "proofUrl": { "type": "string" },
                        "proofScreenshotPath": { "type": "string" },
                        "publishedVia": { "type": "string", "enum": ["api", "browser", "pc"] },
                        "externalPostId": { "type": "string" }
                    },
                    "required": ["postId"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "record_post_stats",
                "description": "Record per-post or per-reel performance metrics (views, likes, comments, shares, saves, holdRate3s, avgWatchSec) collected from browser analytics or API.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "postId": { "type": "string" },
                        "reelId": { "type": "string" },
                        "profileId": { "type": "string" },
                        "views": { "type": "integer", "minimum": 0 },
                        "likes": { "type": "integer", "minimum": 0 },
                        "comments": { "type": "integer", "minimum": 0 },
                        "shares": { "type": "integer", "minimum": 0 },
                        "saves": { "type": "integer", "minimum": 0 },
                        "holdRate3s": { "type": "number", "minimum": 0, "maximum": 100 },
                        "avgWatchSec": { "type": "number", "minimum": 0 },
                        "source": { "type": "string", "enum": ["api", "browser", "pc"] }
                    },
                    "additionalProperties": false
                }
            }
        }),
    ]
}

pub async fn run_phase2_tool(app: &AppState, name: &str, v: &Value) -> Result<Value, String> {
    let out = match name {
        "record_publish_proof" => {
            let pid = v["postId"].as_str().ok_or("Give postId")?;
            let res = record_publish_proof_inner(&app.db.conn(), pid, v)?;
            changed(app, "planner");
            app.send(json!({ "type": "workspace", "area": "content" }));
            res
        }
        "record_post_stats" => {
            let res = record_post_stats_inner(&app.db.conn(), v)?;
            changed(app, "stats");
            changed(app, "planner");
            app.send(json!({ "type": "workspace", "area": "content" }));
            res
        }
        _ => return Err(format!("Unknown Phase 2 tool {name}")),
    };
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> AppState {
        let dir = std::env::temp_dir().join(format!("zev-planner-test-{}", crate::short_id()));
        crate::ai::tests::app(&dir)
    }

    fn profile_of(app: &AppState, brand: &str, platform: &str) -> String {
        let c = app.db.conn();
        let b = brand_id(&c, brand).unwrap();
        let id = crate::short_id();
        c.execute(
            "INSERT INTO social_profiles (id, brand_id, platform, handle, url, created_at) VALUES (?1, ?2, ?3, 'acct', NULL, 0)",
            params![id, b, platform],
        )
        .unwrap();
        id
    }

    #[tokio::test]
    async fn a_bot_post_waits_for_the_owner_then_goes_to_the_social_bot() {
        let app = app();
        let social = app.db.create_bot("Social", "#111111", "waddle", "pi", None, false);
        let ig = profile_of(&app, "Acme", "instagram");
        let at = local_text(now() + 3_600_000);
        let made = run(&app, &social, &json!({"operation":"create","brand":"acme","title":"Reel","caption":"Hello","profiles":[ig],"at":at})).await.unwrap();
        let id = made["post"]["id"].as_str().unwrap().to_string();
        assert_eq!(made["post"]["status"], "approval");
        // A bot can't schedule its own post.
        assert!(edit_post(&app.db.conn(), &id, &social.id, &json!({"status":"scheduled"})).is_err());
        // The owner approves, and once its time has come it is handed over exactly once.
        edit_post(&app.db.conn(), &id, "owner", &json!({"status":"scheduled"})).unwrap();
        app.db.conn().execute("UPDATE posts SET scheduled_at = ?1 WHERE id = ?2", params![now() - 1000, id]).unwrap();
        publish_due(&app);
        publish_due(&app);
        assert_eq!(post(&app.db.conn(), &id).unwrap()["status"], "publishing");
        let handed: Vec<_> = app.db.messages(&social.id, 50).into_iter().filter(|m| m.role == "routine").collect();
        assert_eq!(handed.len(), 1);
        assert!(handed[0].text.contains(&id) && handed[0].text.contains("Hello"));
        run(&app, &social, &json!({"operation":"published","id":id,"links":{"instagram":"https://instagram.com/p/x"}})).await.unwrap();
        let done = post(&app.db.conn(), &id).unwrap();
        assert_eq!(done["status"], "published");
        assert_eq!(done["targets"][0]["url"], "https://instagram.com/p/x");
        // A published post can't be reported again or edited.
        assert!(run(&app, &social, &json!({"operation":"failed","id":id})).await.is_err());
    }

    #[tokio::test]
    async fn stats_sum_the_period_and_keep_the_latest_followers() {
        let app = app();
        let social = app.db.create_bot("Social", "#111111", "waddle", "pi", None, false);
        let yt = profile_of(&app, "Acme", "youtube");
        let today = day_key(Local::now());
        let yesterday = day_key(Local::now() - chrono::Duration::days(1));
        for (day, f, views) in [(&yesterday, 100, 50), (&today, 110, 70)] {
            run(&app, &social, &json!({"operation":"stats_record","profile":yt,"day":day,"followers":f,"views":views,"top":[{"url":"https://youtube.com/watch?v=a","title":"A","views":40}]})).await.unwrap();
        }
        let view = run(&app, &social, &json!({"operation":"stats_read","days":7})).await.unwrap();
        let p = &view["profiles"][0];
        assert_eq!(p["views"], 120);
        assert_eq!(p["followers"], 110);
        assert_eq!(p["followersChange"], 10);
        assert_eq!(p["top"][0]["title"], "A");
        assert!(run(&app, &social, &json!({"operation":"stats_record","profile":yt,"day":"today"})).await.is_err());
    }

    #[tokio::test]
    async fn linked_profiles_publish_through_the_api_and_the_rest_go_to_the_bot() {
        let app = app();
        let social = app.db.create_bot("Social", "#111111", "waddle", "pi", None, false);
        crate::meta::tests::connect_for_test(&app.cfg.data_dir);
        let calls = crate::meta::tests::mock(None).await;
        let brand = brand_id(&app.db.conn(), "Acme").unwrap();
        // A manual Facebook profile with the Page's name takes the link; Instagram is added.
        let fb = profile_of(&app, "Acme", "facebook");
        app.db.conn().execute("UPDATE social_profiles SET handle = 'Acme' WHERE id = ?1", [&fb]).unwrap();
        assert_eq!(link_api_profile(&app, &brand, "facebook", "Acme", "https://www.facebook.com/111", "meta:facebook:111").unwrap(), fb);
        let ig = link_api_profile(&app, &brand, "instagram", "@acme", "https://www.instagram.com/acme/", "meta:instagram:ig1").unwrap();
        assert_eq!(link_api_profile(&app, &brand, "instagram", "@acme", "https://www.instagram.com/acme/", "meta:instagram:ig1").unwrap(), ig);
        let yt = profile_of(&app, "Acme", "youtube");
        assert_eq!(api_profiles(&app.db.conn()).len(), 2);

        let p = create_post(&app.db.conn(), "owner", &json!({"brandId": brand, "title": "Launch", "caption": "Hello", "at": now() + 60_000,
            "targets": [fb, ig, yt], "media": ["https://cdn.test/a.jpg"]})).unwrap();
        let id = p["id"].as_str().unwrap().to_string();
        app.db.conn().execute("UPDATE posts SET scheduled_at = ?1 WHERE id = ?2", params![now() - 1000, id]).unwrap();
        publish_due(&app);
        for _ in 0..200 {
            if !app.db.messages(&social.id, 50).iter().all(|m| m.role != "routine") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let handed: Vec<_> = app.db.messages(&social.id, 50).into_iter().filter(|m| m.role == "routine").collect();
        assert_eq!(handed.len(), 1);
        assert!(handed[0].text.contains(&yt) && !handed[0].text.contains(&ig) && !handed[0].text.contains(&fb));
        let mid = post(&app.db.conn(), &id).unwrap();
        assert_eq!(mid["status"], "publishing");
        assert_eq!(mid["targets"][0]["url"], "https://www.facebook.com/111/posts/222");
        assert_eq!(mid["targets"][1]["url"], "https://www.instagram.com/p/ABC/");
        // The bot reports its one profile; the API links stay as they are.
        run(&app, &social, &json!({"operation":"published","id":id,"links":{"youtube":"https://youtube.com/watch?v=z"}})).await.unwrap();
        let done = post(&app.db.conn(), &id).unwrap();
        assert_eq!(done["status"], "published");
        assert_eq!(done["targets"][0]["url"], "https://www.facebook.com/111/posts/222");
        assert_eq!(calls.lock().unwrap().iter().filter(|(p, _)| p.ends_with("/media_publish")).count(), 1);

        // Stats for linked profiles come from the API; only YouTube is left for the bot.
        let done = api_stats(&app).await;
        assert_eq!(done, vec![ig.clone()]);
        let text = stats_instruction(&app, &done).unwrap();
        assert!(text.contains(&yt) && text.contains(&fb) && !text.contains(&ig));
    }

    #[test]
    fn records_publish_proof_and_per_post_stats() {
        let app = app();
        let ig = profile_of(&app, "Acme", "instagram");
        let brand = brand_id(&app.db.conn(), "Acme").unwrap();
        let p = create_post(&app.db.conn(), "owner", &json!({
            "brandId": brand,
            "title": "Proof Test Reel",
            "caption": "Watch this",
            "at": now() + 60_000,
            "targets": [ig]
        })).unwrap();
        let pid = p["id"].as_str().unwrap().to_string();

        record_publish_proof_inner(&app.db.conn(), &pid, &json!({
            "proofUrl": "https://www.instagram.com/reel/XYZ/",
            "proofScreenshotPath": "/outputs/proof-xyz.png",
            "publishedVia": "browser",
            "externalPostId": "ig_xyz_123"
        })).unwrap();

        let after = post(&app.db.conn(), &pid).unwrap();
        assert_eq!(after["status"], "published");
        assert_eq!(after["publishedVia"], "browser");
        assert_eq!(after["proofUrl"], "https://www.instagram.com/reel/XYZ/");
        assert_eq!(after["proofScreenshotPath"], "/outputs/proof-xyz.png");
        assert_eq!(after["externalPostId"], "ig_xyz_123");

        record_post_stats_inner(&app.db.conn(), &json!({
            "postId": pid,
            "views": 14500,
            "likes": 620,
            "comments": 41,
            "shares": 88,
            "saves": 130,
            "holdRate3s": 68.5,
            "avgWatchSec": 19.2,
            "source": "browser"
        })).unwrap();

        let st = latest_stats_for(&app.db.conn(), Some(&pid), None).unwrap();
        assert_eq!(st["views"], 14500);
        assert_eq!(st["holdRate3s"], 68.5);
        assert_eq!(st["avgWatchSec"], 19.2);
    }

    #[tokio::test]
    async fn linkedin_and_tiktok_profiles_can_take_an_api_link() {
        let app = app();
        let brand = brand_id(&app.db.conn(), "Acme").unwrap();
        let li = link_api_profile(&app, &brand, "linkedin", "owner", "https://www.linkedin.com/in/owner/", "linkedin:person:abc123").unwrap();
        let tt = link_api_profile(&app, &brand, "tiktok", "@creator", "https://www.tiktok.com/@creator", "tiktok:user:oid-1").unwrap();
        assert_eq!(link_api_profile(&app, &brand, "linkedin", "owner", "https://www.linkedin.com/in/owner/", "linkedin:person:abc123").unwrap(), li);
        let linked = api_profiles(&app.db.conn());
        assert!(linked.iter().any(|p| p["api"] == "linkedin:person:abc123" && p["profileId"] == li));
        assert!(linked.iter().any(|p| p["api"] == "tiktok:user:oid-1" && p["profileId"] == tt));
        let profiles = brands(&app.db.conn()).into_iter().find(|b| b["id"] == brand).unwrap()["profiles"].as_array().cloned().unwrap();
        assert!(profiles.iter().any(|p| p["id"] == li && p["api"] == true));
        assert!(profiles.iter().any(|p| p["id"] == tt && p["api"] == true));
    }

    #[test]
    fn platform_settings_roundtrip_merge_and_backward_compat() {
        let app = app();
        let pid = profile_of(&app, "Acme", "youtube");
        let c = app.db.conn();
        let brand = brands(&c)[0]["id"].as_str().unwrap().to_string();

        // Backward compat: creating post without platformSettings defaults to {}
        let p0 = create_post(
            &c,
            "owner",
            &json!({
                "brandId": brand,
                "title": "Plain post",
                "caption": "Hello",
                "at": now() + 3600_000,
                "targets": [{"profileId": pid}]
            }),
        )
        .unwrap();
        assert_eq!(p0["platformSettings"], json!({}));

        // Creating post with multi-platform settings
        let p1 = create_post(
            &c,
            "owner",
            &json!({
                "brandId": brand,
                "title": "Advanced post",
                "caption": "Hello world",
                "at": now() + 3600_000,
                "targets": [{"profileId": pid}],
                "platformSettings": {
                    "youtube": { "privacyStatus": "unlisted", "containsSyntheticMedia": false, "tags": ["rust", "ai"] },
                    "instagram": { "mediaType": "REELS", "shareToFeed": false, "firstComment": "Link in bio!" },
                    "facebook": { "title": "FB Video", "published": false },
                    "tiktok": { "privacyLevel": "SELF_ONLY", "isAigc": false, "disableDuet": true },
                    "linkedin": { "visibility": "CONNECTIONS", "feedDistribution": "NONE", "disableReshare": true },
                    "x": { "replySettings": "following", "altText": "Demo" }
                }
            }),
        )
        .unwrap();
        assert_eq!(p1["platformSettings"]["youtube"]["privacyStatus"], "unlisted");
        assert_eq!(p1["platformSettings"]["youtube"]["containsSyntheticMedia"], false);
        assert_eq!(p1["platformSettings"]["tiktok"]["isAigc"], false);
        assert_eq!(p1["platformSettings"]["linkedin"]["visibility"], "CONNECTIONS");

        // Editing merges settings instead of wiping sibling platforms
        let p2 = edit_post(
            &c,
            p1["id"].as_str().unwrap(),
            "owner",
            &json!({
                "platformSettings": {
                    "youtube": { "privacyStatus": "public" }
                }
            }),
        )
        .unwrap();
        assert_eq!(p2["platformSettings"]["youtube"]["privacyStatus"], "public");
        assert_eq!(p2["platformSettings"]["youtube"]["containsSyntheticMedia"], false);
        assert_eq!(p2["platformSettings"]["instagram"]["firstComment"], "Link in bio!");
    }

    #[test]
    fn all_platform_payload_builders_map_advanced_settings() {
        // Instagram
        let ig_params = crate::meta::build_instagram_single_params(
            "https://cdn.test/reel.mp4",
            true,
            "My Reel",
            &json!({
                "mediaType": "REELS",
                "shareToFeed": false,
                "thumbOffset": 2500,
                "audioName": "Original Audio",
                "locationId": "loc_123",
                "collaborators": ["@alice", "bob"]
            }),
            Some("https://cdn.test/cover.jpg"),
        );
        assert!(ig_params.iter().any(|(k, v)| k == "share_to_feed" && v == "false"));
        assert!(ig_params.iter().any(|(k, v)| k == "cover_url" && v == "https://cdn.test/cover.jpg"));
        assert!(ig_params.iter().any(|(k, v)| k == "audio_name" && v == "Original Audio"));
        assert!(ig_params.iter().any(|(k, v)| k == "location_id" && v == "loc_123"));
        assert!(ig_params.iter().any(|(k, v)| k == "collaborators" && v.contains("alice") && v.contains("bob")));

        // Facebook
        let fb_params = crate::meta::build_facebook_extra_params(
            &json!({
                "title": "Launch Trailer",
                "published": false,
                "scheduledPublishTime": "1800000000"
            }),
            true,
            Some("https://cdn.test/fb_thumb.jpg"),
        );
        assert!(fb_params.iter().any(|(k, v)| k == "title" && v == "Launch Trailer"));
        assert!(fb_params.iter().any(|(k, v)| k == "thumb" && v == "https://cdn.test/fb_thumb.jpg"));
        assert!(fb_params.iter().any(|(k, v)| k == "published" && v == "false"));
        assert!(fb_params.iter().any(|(k, v)| k == "scheduled_publish_time" && v == "1800000000"));

        // TikTok
        let tt_info = crate::tiktok::build_post_info(
            "Clip",
            "Caption",
            false,
            "PUBLIC_TO_EVERYONE",
            &["PUBLIC_TO_EVERYONE".into(), "SELF_ONLY".into()],
            &json!({
                "privacyLevel": "SELF_ONLY",
                "isAigc": false,
                "disableComment": true,
                "disableDuet": true,
                "disableStitch": false,
                "videoCoverTimestampMs": 1500,
                "brandContentToggle": false,
                "brandOrganicToggle": true
            }),
        );
        assert_eq!(tt_info["privacy_level"], "SELF_ONLY");
        assert_eq!(tt_info["is_aigc"], false);
        assert_eq!(tt_info["disable_comment"], true);
        assert_eq!(tt_info["disable_duet"], true);
        assert_eq!(tt_info["disable_stitch"], false);
        assert_eq!(tt_info["video_cover_timestamp_ms"], 1500);
        assert_eq!(tt_info["brand_organic_toggle"], true);

        // LinkedIn
        let li_body = crate::linkedin::build_post_body_with_settings(
            "urn:li:person:abc",
            "Post body",
            Some("urn:li:image:99"),
            None,
            &json!({
                "visibility": "CONNECTIONS",
                "feedDistribution": "NONE",
                "title": "Media Title",
                "altText": "Chart alt text",
                "disableReshare": true
            }),
        );
        assert_eq!(li_body["visibility"], "CONNECTIONS");
        assert_eq!(li_body["distribution"]["feedDistribution"], "NONE");
        assert_eq!(li_body["isReshareDisabledByAuthor"], true);
        assert_eq!(li_body["content"]["media"]["title"], "Media Title");
        assert_eq!(li_body["content"]["media"]["altText"], "Chart alt text");
    }

    #[test]
    fn publish_via_browser_overrides_api_link_and_routes_to_browser() {
        let app = app();
        let brand = brand_id(&app.db.conn(), "Acme").unwrap();
        let yt_pid = link_api_profile(
            &app,
            &brand,
            "youtube",
            "@Acme",
            "https://www.youtube.com/@Acme",
            "youtube:channel:UCacme123",
        )
        .unwrap();
        let c = app.db.conn();
        let p = create_post(
            &c,
            "owner",
            &json!({
                "brandId": brand,
                "title": "Acme Video",
                "caption": "Hello YouTube",
                "at": now() + 60_000,
                "targets": [{"profileId": yt_pid}],
                "platformSettings": {
                    "youtube": { "publishVia": "browser", "firstComment": "Start free at https://acme.example" }
                }
            }),
        )
        .unwrap();
        // Even though profile has a YouTube API link, publishVia=browser forces browser-only routing.
        assert!(!has_api(&c, &p), "publishVia=browser must bypass API routing");
        let instr = publish_instruction(&p);
        assert!(instr.contains("firstComment"), "instruction should mention firstComment");
    }

    #[tokio::test]
    async fn mixed_post_partial_failure_preserves_published_targets_and_retry_skips_them() {
        let app = app();
        let bot = app.db.create_bot("Social Manager", "#112233", "waddle", "pi", None, false);
        let brand = brand_id(&app.db.conn(), "Acme").unwrap();
        let ig_pid = profile_of(&app, "Acme", "instagram");
        let yt_pid = profile_of(&app, "Acme", "youtube");
        let post_id = {
            let c = app.db.conn();
            let p = create_post(
                &c,
                "owner",
                &json!({
                    "brandId": brand,
                    "title": "Mixed Post",
                    "caption": "Mixed caption",
                    "at": now() + 3600_000,
                    "targets": [{"profileId": ig_pid}, {"profileId": yt_pid}],
                    "status": "scheduled"
                }),
            )
            .unwrap();
            let id = p["id"].as_str().unwrap().to_string();
            // Simulate Meta API already published Instagram, and YouTube handed to browser.
            let mut targets = p["targets"].as_array().cloned().unwrap();
            targets[0]["url"] = json!("https://www.instagram.com/p/already-live/");
            targets[0]["via"] = json!("api");
            targets[0]["externalId"] = json!("ig-999");
            targets[0]["error"] = Value::Null;
            c.execute(
                "UPDATE posts SET status = 'publishing', targets = ?1 WHERE id = ?2",
                params![json!(targets).to_string(), id],
            )
            .unwrap();
            id
        };

        // Bot reports YouTube failed.
        run(
            &app,
            &bot,
            &json!({"operation": "failed", "id": post_id, "reason": "YouTube Studio upload timeout"}),
        )
        .await
        .unwrap();

        let after_fail = post(&app.db.conn(), &post_id).unwrap();
        assert_eq!(after_fail["status"], "failed");
        assert_eq!(after_fail["proofUrl"], "https://www.instagram.com/p/already-live/");
        let t_ig = after_fail["targets"].as_array().unwrap().iter().find(|t| t["profileId"] == ig_pid).unwrap();
        let t_yt = after_fail["targets"].as_array().unwrap().iter().find(|t| t["profileId"] == yt_pid).unwrap();
        assert_eq!(t_ig["url"], "https://www.instagram.com/p/already-live/", "IG must stay published");
        assert!(t_ig["error"].is_null(), "IG must NOT be marked failed");
        assert!(t_yt["url"].is_null());
        assert_eq!(t_yt["error"], "YouTube Studio upload timeout");

        // Owner retries the post, even resending the full targets list.
        let retried = edit_post(
            &app.db.conn(),
            &post_id,
            "owner",
            &json!({
                "status": "scheduled",
                "at": now() + 3600_000,
                "targets": [{"profileId": ig_pid}, {"profileId": yt_pid}]
            }),
        )
        .unwrap();
        assert_eq!(retried["status"], "scheduled");
        // Waiting targets must contain ONLY YouTube so Instagram is never double-posted.
        let remaining: Vec<String> = waiting(&retried)
            .filter_map(|t| t["profileId"].as_str().map(String::from))
            .collect();
        assert_eq!(remaining, vec![yt_pid.clone()]);
        let t_yt_retry = retried["targets"].as_array().unwrap().iter().find(|t| t["profileId"] == yt_pid).unwrap();
        assert!(t_yt_retry["error"].is_null(), "stale error should clear on retry");

        // Simulate retry handing YouTube to bot and bot succeeding.
        app.db
            .conn()
            .execute("UPDATE posts SET status = 'publishing' WHERE id = ?1", params![post_id])
            .unwrap();
        run(
            &app,
            &bot,
            &json!({"operation": "published", "id": post_id, "links": { yt_pid.clone(): "https://www.youtube.com/watch?v=done123" }}),
        )
        .await
        .unwrap();

        let done = post(&app.db.conn(), &post_id).unwrap();
        assert_eq!(done["status"], "published");
        assert!(done["error"].is_null());
        assert_eq!(waiting(&done).count(), 0);
    }
}
