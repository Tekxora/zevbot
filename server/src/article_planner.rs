//! Article Planner: 30-day SEO calendar, drafts, scheduling, and safe auto-publishing
//! through the existing scoped Content APIs of the connected websites (see `sites`).
//! Never performs raw database writes on any website; deleting an entry only removes the
//! local planner record, never a published post on the remote website.

use crate::{
    AppState, ApiError, Res, bad,
    content::{enforce_external_nofollow, lint_for_site, publish_to_site, site_post, site_posts},
    db::{Bot, now},
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};
use std::sync::Arc;

pub const STATUSES: &[&str] = &["draft", "scheduled", "publishing", "published", "failed"];
const MAX_RETRIES: i64 = 3;
const STUCK_PUBLISHING_MS: i64 = 10 * 60 * 1000;

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS article_planner_posts (
            id TEXT PRIMARY KEY,
            site TEXT NOT NULL,
            title TEXT NOT NULL,
            slug TEXT NOT NULL DEFAULT '',
            excerpt TEXT NOT NULL DEFAULT '',
            content_html TEXT NOT NULL DEFAULT '',
            meta_title TEXT NOT NULL DEFAULT '',
            meta_description TEXT NOT NULL DEFAULT '',
            primary_keyword TEXT NOT NULL DEFAULT '',
            featured_image_url TEXT NOT NULL DEFAULT '',
            featured_alt TEXT NOT NULL DEFAULT '',
            category TEXT NOT NULL DEFAULT '',
            tags_json TEXT NOT NULL DEFAULT '[]',
            author TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'draft',
            scheduled_at INTEGER,
            published_at INTEGER,
            remote_post_id TEXT,
            remote_url TEXT,
            last_error TEXT,
            retry_count INTEGER NOT NULL DEFAULT 0,
            next_retry_at INTEGER,
            created_by_bot TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_article_planner_sched
            ON article_planner_posts(status, scheduled_at);
        CREATE INDEX IF NOT EXISTS idx_article_planner_site
            ON article_planner_posts(site, scheduled_at);",
    )?;
    // 1 when the article lives on the website, which then also publishes it on time itself.
    let _ = c.execute("ALTER TABLE article_planner_posts ADD COLUMN on_site INTEGER NOT NULL DEFAULT 0", []);
    c.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_article_planner_remote
            ON article_planner_posts(site, remote_post_id) WHERE on_site = 1;",
    )
}

/// Whether this website's Content API keeps drafts and schedules. Others only take finished
/// posts, so ZevBot's own timer publishes theirs.
fn schedules(site: &Value) -> bool {
    site.as_str().and_then(crate::sites::find).is_some_and(|s| s.scheduling && !s.token.is_empty())
}
fn scheduling_sites() -> Vec<crate::sites::Site> {
    crate::sites::all().into_iter().filter(|s| s.scheduling && !s.token.is_empty()).collect()
}
/// How often the website's articles are read again without anyone looking.
const SYNC_EVERY: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// A list this fresh is shown as it is.
const SYNC_FRESH_MS: i64 = 45 * 1000;

/// One talk with the website at a time: a list read before an edit must not undo that edit.
fn site_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(Default::default)
}
/// When the websites were last read, and what went wrong if one did not answer.
fn site_state() -> &'static std::sync::Mutex<(i64, Option<String>)> {
    static STATE: std::sync::OnceLock<std::sync::Mutex<(i64, Option<String>)>> = std::sync::OnceLock::new();
    STATE.get_or_init(Default::default)
}

/// The connected websites changed: what the old ones answered no longer counts.
pub fn sites_changed() {
    *site_state().lock().unwrap() = (0, None);
}

fn iso_ms(v: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|t| t.timestamp_millis())
}
fn iso(ms: i64) -> Option<String> {
    DateTime::from_timestamp_millis(ms).map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// Stores a website post as a planner row. The row is found by the post's id, else a row planned
/// here with the same slug is taken over, so one article never shows (or publishes) twice.
fn mirror(c: &Connection, site: &str, post: &Value) -> Result<String, String> {
    let remote = post["id"].as_str().map(str::to_string).or_else(|| post["id"].as_i64().map(|n| n.to_string())).ok_or("The site sent a post without an id")?;
    let text = |k: &str| post[k].as_str().unwrap_or("").trim().to_string();
    let title = text("title");
    if title.is_empty() {
        return Err("The site sent a post without a title".into());
    }
    let status = match post["status"].as_str() {
        Some("published") => "published",
        Some("scheduled") => "scheduled",
        _ => "draft",
    };
    let slug = text("slug");
    let found: Option<String> = c
        .query_row(
            "SELECT id FROM article_planner_posts WHERE site=?1 AND remote_post_id=?2
             UNION ALL
             SELECT id FROM article_planner_posts WHERE site=?1 AND remote_post_id IS NULL AND slug=?3 AND ?3<>''
             LIMIT 1",
            params![site, remote, slug],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let id = match found {
        Some(id) => id,
        None => {
            let id = crate::short_id();
            c.execute(
                "INSERT INTO article_planner_posts (id, site, title, created_at, updated_at) VALUES (?1,?2,?3,?4,?4)",
                params![id, site, title, iso_ms(&post["createdAt"]).unwrap_or_else(now)],
            )
            .map_err(|e| e.to_string())?;
            id
        }
    };
    let keyword = post["seo"]["focusKeyword"].as_str().or(post["focusKeyword"].as_str()).map(str::trim);
    c.execute(
        "UPDATE article_planner_posts SET on_site=1, remote_post_id=?2, title=?3, slug=?4, excerpt=?5,
            content_html=COALESCE(?6, content_html), meta_title=?7, meta_description=?8,
            primary_keyword=COALESCE(?9, primary_keyword), featured_image_url=?10, featured_alt=?11,
            category=?12, tags_json=?13, author=?14, status=?15, scheduled_at=?16, published_at=?17,
            remote_url=?18, last_error=NULL, retry_count=0, next_retry_at=NULL, updated_at=?19
         WHERE id=?1",
        params![
            id, remote, title, slug, text("excerpt"), post["body"].as_str().or(post["html"].as_str()),
            text("seoTitle"), text("seoDescription"), keyword, text("coverImage"), text("coverAlt"),
            text("category"), parse_tags_json(post), text("authorName"), status,
            iso_ms(&post["scheduledAt"]), iso_ms(&post["publishedAt"]), post["url"].as_str().filter(|_| status == "published"),
            iso_ms(&post["updatedAt"]).unwrap_or_else(now),
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(id)
}

/// Takes over the website's whole list: new and changed posts are stored, and rows of posts that
/// are gone there are dropped here. Rows only planned here stay.
fn mirror_all(c: &Connection, site: &str, posts: &[Value]) -> Result<(), String> {
    c.execute_batch("BEGIN IMMEDIATE").map_err(|e| e.to_string())?;
    let done = (|| {
        let mut keep = std::collections::HashSet::new();
        for post in posts {
            keep.insert(mirror(c, site, post)?);
        }
        let mut stmt = c.prepare("SELECT id FROM article_planner_posts WHERE site=?1 AND on_site=1").map_err(|e| e.to_string())?;
        let ids: Vec<String> = stmt.query_map([site], |r| r.get(0)).map_err(|e| e.to_string())?.filter_map(Result::ok).collect();
        for id in ids.iter().filter(|id| !keep.contains(*id)) {
            c.execute("DELETE FROM article_planner_posts WHERE id=?1", [id]).map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    c.execute_batch(if done.is_ok() { "COMMIT" } else { "ROLLBACK" }).map_err(|e| e.to_string())?;
    done
}

/// Reads the websites' articles into the planner. The caller holds `site_lock`.
async fn sync_locked(app: &AppState) -> Result<(), String> {
    let mut problems = vec![];
    for site in scheduling_sites() {
        if let Err(e) = sync_site(app, &site.id).await {
            problems.push(e);
        }
    }
    let result = if problems.is_empty() { Ok(()) } else { Err(problems.join("; ")) };
    *site_state().lock().unwrap() = (now(), result.clone().err());
    result
}

async fn sync_site(app: &AppState, site: &str) -> Result<(), String> {
    let posts = site_posts(app, site).await?;
    mirror_all(&app.db.conn(), site, &posts)
}

/// The websites' articles, read again unless that was just done.
pub async fn sync(app: &AppState, force: bool) -> Result<(), String> {
    let _one = site_lock().lock().await;
    if !force && now() - site_state().lock().unwrap().0 < SYNC_FRESH_MS {
        return Ok(());
    }
    sync_locked(app).await
}

fn on_site(row: &Value) -> bool {
    row["onSite"] == true
}

/// Why an article may not go live yet, by the same bar as publishing.
fn not_ready(row: &Value) -> Option<String> {
    let html = row["contentHtml"].as_str().unwrap_or("").trim();
    if html.is_empty() {
        return Some("the article has no text yet".into());
    }
    if row["featuredImageUrl"].as_str().unwrap_or("").trim().is_empty() {
        return Some("it needs a featured image".into());
    }
    let report = lint_for_site(html, row["primaryKeyword"].as_str().unwrap_or(""), row["site"].as_str());
    (report["pass"] != true).then(|| {
        let hard: Vec<&str> = report["hard"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        format!("the quality check failed: {}", hard.join("; "))
    })
}

/// The Content API's fields for a planner row.
fn payload(row: &Value) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    for (ours, theirs) in [
        ("title", "title"), ("slug", "slug"), ("excerpt", "excerpt"), ("contentHtml", "html"),
        ("featuredImageUrl", "featuredImage"), ("featuredAlt", "featuredAlt"), ("author", "author"),
        ("category", "category"), ("metaTitle", "metaTitle"), ("metaDescription", "metaDescription"),
        ("primaryKeyword", "focusKeyword"),
    ] {
        if let Some(v) = row[ours].as_str().map(str::trim).filter(|v| !v.is_empty()) {
            out.insert(theirs.into(), json!(v));
        }
    }
    if row["tags"].as_array().is_some_and(|t| !t.is_empty()) {
        out.insert("tags".into(), row["tags"].clone());
    }
    out
}

/// Gives a finished, scheduled article to the website, which publishes it on time even when ZevBot
/// is off. An article that is not ready, or a website that does not answer, keeps it here with
/// the reason, and ZevBot's own timer stays in charge of it.
async fn hand_over(app: &AppState, id: &str) -> Result<Value, String> {
    let _one = site_lock().lock().await;
    let load = || fetch_one(&app.db.conn(), id, true)?.ok_or_else(|| "Article not found".to_string());
    let mut row = load()?;
    if !schedules(&row["site"]) || row["status"] != "scheduled" || on_site(&row) {
        return Ok(row);
    }
    let site = row["site"].as_str().unwrap_or("").to_string();
    let keep_here = |why: String| {
        let _ = app.db.conn().execute("UPDATE article_planner_posts SET last_error=?1 WHERE id=?2", params![why, id]);
    };
    if let Some(why) = not_ready(&row) {
        keep_here(format!("Not on the website yet: {why}"));
        return load();
    }
    if row["author"].as_str().unwrap_or("").trim().is_empty() {
        row["author"] = json!(default_author(&site));
    }
    if row["featuredAlt"].as_str().unwrap_or("").trim().is_empty() {
        row["featuredAlt"] = row["title"].clone();
    }
    let Some(at) = row["scheduledAt"].as_i64().filter(|at| *at > now()).and_then(iso) else { return Ok(row) };
    let mut post = payload(&row);
    post.insert("status".into(), json!("scheduled"));
    post.insert("scheduledAt".into(), json!(at));
    if let Err(e) = publish_to_site(app, &site, row["remotePostId"].as_str(), &Value::Object(post)).await {
        keep_here(format!("Not on the website yet: {e}"));
        return load();
    }
    // The website's own list says what it kept; the row is found again by its slug.
    if let Err(e) = sync_site(app, &site).await {
        keep_here(format!("Scheduled, but the website could not be read back: {e}"));
    }
    load()
}

/// The fields of an edit that differ from what the website has.
fn edits(row: &Value, v: &Value) -> Result<serde_json::Map<String, Value>, String> {
    let mut next = row.clone();
    for (key, names) in [
        ("title", &["title"][..]), ("slug", &["slug"]), ("excerpt", &["excerpt"]),
        ("contentHtml", &["contentHtml", "content_html", "html"]), ("metaTitle", &["metaTitle", "meta_title"]),
        ("metaDescription", &["metaDescription", "meta_description"]),
        ("primaryKeyword", &["primaryKeyword", "primary_keyword", "focusKeyword", "keyword"]),
        ("featuredImageUrl", &["featuredImageUrl", "featured_image_url", "featuredImage"]),
        ("featuredAlt", &["featuredAlt", "featured_alt"]), ("category", &["category"]), ("author", &["author"]),
    ] {
        if let Some(text) = names.iter().find_map(|n| v[*n].as_str()) {
            next[key] = json!(text.trim());
        }
    }
    if next["title"] == "" || next["contentHtml"] == "" {
        return Err("The article needs its title and text".into());
    }
    if next["contentHtml"] != row["contentHtml"] {
        next["contentHtml"] = json!(enforce_external_nofollow(next["contentHtml"].as_str().unwrap_or(""), row["site"].as_str().unwrap_or("")));
    }
    if v.get("tags").is_some() {
        next["tags"] = serde_json::from_str(&parse_tags_json(v)).unwrap_or_else(|_| json!([]));
    }
    let (before, mut out) = (payload(row), payload(&next));
    out.retain(|k, v| before.get(k) != Some(v));
    let status = match v["status"].as_str() {
        Some(s) => normalize_status(Some(s))?,
        None => row["status"].as_str().unwrap_or("draft"),
    };
    if !["draft", "scheduled", "published"].contains(&status) {
        return Err("Choose draft, scheduled or published".into());
    }
    let given = ["scheduledAt", "scheduled_at", "at"].iter().any(|k| v.get(*k).is_some());
    let at = if given { parse_scheduled_at(v)? } else { row["scheduledAt"].as_i64() };
    if status == "scheduled" {
        let at = at.filter(|at| *at > now()).ok_or("Give a schedule time in the future")?;
        // The form keeps minutes only, so the same minute is no change.
        if row["status"] != "scheduled" || row["scheduledAt"].as_i64().is_none_or(|b| b / 60_000 != at / 60_000) {
            out.insert("status".into(), json!(status));
            out.insert("scheduledAt".into(), json!(iso(at)));
        }
    } else if row["status"] != status {
        out.insert("status".into(), json!(status));
    }
    if (out.contains_key("html") && status != "draft") || (row["status"] == "draft" && status != "draft") {
        next["site"] = row["site"].clone();
        if let Some(why) = not_ready(&next) {
            return Err(format!("Not saved: {why}"));
        }
    }
    Ok(out)
}

/// Changes an article that lives on the website: there first, then here.
async fn edit_on_site(app: &AppState, row: &Value, v: &Value) -> Result<Value, String> {
    if v["site"].as_str().is_some_and(|s| normalize_site(Some(s)).ok().as_deref() != row["site"].as_str()) {
        return Err("An article that is already on a website cannot move to another one".into());
    }
    let _one = site_lock().lock().await;
    let (id, site) = (row["id"].as_str().unwrap_or(""), row["site"].as_str().unwrap_or(""));
    let remote = row["remotePostId"].as_str().ok_or("The article has no id on the website")?;
    let load = || fetch_one(&app.db.conn(), id, true)?.ok_or_else(|| "Article not found".to_string());
    let post = site_post(app, site, remote).await?;
    mirror(&app.db.conn(), site, &post)?;
    let change = edits(&load()?, v)?;
    if !change.is_empty() {
        publish_to_site(app, site, Some(remote), &Value::Object(change)).await?;
        let post = site_post(app, site, remote).await?;
        mirror(&app.db.conn(), site, &post)?;
    }
    load()
}

/// Creates (`id` None) or changes an article, on the website too when it belongs there.
async fn save_article(app: &AppState, id: Option<&str>, v: &Value, bot: Option<&str>) -> Result<Value, String> {
    let existing = match id {
        Some(id) => Some(fetch_one(&app.db.conn(), id, false)?.ok_or("Article not found")?),
        None => None,
    };
    let saved = match &existing {
        Some(row) if on_site(row) => edit_on_site(app, row, v).await,
        Some(row) => update_record(&app.db.conn(), row["id"].as_str().unwrap_or(""), v),
        None => create_record(&app.db.conn(), v, bot),
    };
    let saved = match saved {
        Ok(row) if !on_site(&row) => hand_over(app, row["id"].as_str().unwrap_or("")).await,
        other => other,
    };
    changed(app);
    saved
}

/// An article with its text; the list the website sends has none, so it is read when opened.
async fn full_article(app: &AppState, id: &str) -> Result<Option<Value>, String> {
    let Some(row) = fetch_one(&app.db.conn(), id, true)? else { return Ok(None) };
    if on_site(&row) && let (Some(site), Some(remote)) = (row["site"].as_str(), row["remotePostId"].as_str()) {
        let _one = site_lock().lock().await;
        let post = site_post(app, site, remote).await?;
        mirror(&app.db.conn(), site, &post)?;
        return fetch_one(&app.db.conn(), id, true);
    }
    Ok(Some(row))
}

/// Removes an entry that exists only here.
fn delete_article(c: &Connection, id: &str) -> Result<(), String> {
    let row = fetch_one(c, id, false)?.ok_or("Article not found")?;
    if on_site(&row) {
        return Err("This article is on the website. Set it to Draft to unschedule it, or delete it in the website's own admin.".into());
    }
    c.execute("DELETE FROM article_planner_posts WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
    Ok(())
}

fn changed(app: &AppState) {
    app.send(json!({"type": "workspace", "area": "articles"}));
}

fn normalize_site(raw: Option<&str>) -> Result<String, String> {
    crate::sites::find(raw.unwrap_or("")).map(|s| s.id).ok_or_else(|| format!("Choose a connected website: {}", crate::sites::listed()))
}

fn default_author(site: &str) -> String {
    crate::sites::find(site).map(|s| s.author).unwrap_or_else(|| "Editorial Team".into())
}

fn normalize_status(raw: Option<&str>) -> Result<&'static str, String> {
    match raw.unwrap_or("draft").trim().to_ascii_lowercase().as_str() {
        "draft" => Ok("draft"),
        "scheduled" => Ok("scheduled"),
        "publishing" => Ok("publishing"),
        "published" => Ok("published"),
        "failed" => Ok("failed"),
        _ => Err("Invalid status (draft, scheduled, publishing, published, failed)".into()),
    }
}

fn clean_str(v: Option<&str>, max: usize) -> String {
    v.unwrap_or("").trim().chars().take(max).collect()
}

fn parse_tags_json(v: &Value) -> String {
    let tags = v.get("tags").or_else(|| v.get("tagsJson")).or_else(|| v.get("tags_json"));
    match tags {
        Some(Value::Array(arr)) => {
            let list: Vec<String> = arr
                .iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .take(30)
                .collect();
            serde_json::to_string(&list).unwrap_or_else(|_| "[]".into())
        }
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.starts_with('[') && serde_json::from_str::<Vec<String>>(t).is_ok() {
                t.to_string()
            } else {
                let list: Vec<String> = t
                    .split(',')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .take(30)
                    .collect();
                serde_json::to_string(&list).unwrap_or_else(|_| "[]".into())
            }
        }
        _ => "[]".into(),
    }
}

/// Parses epoch ms, RFC3339/ISO-8601, or local `YYYY-MM-DD HH:MM` / `YYYY-MM-DDTHH:MM`.
pub fn parse_scheduled_at(v: &Value) -> Result<Option<i64>, String> {
    let raw = v
        .get("scheduledAt")
        .or_else(|| v.get("scheduled_at"))
        .or_else(|| v.get("at"));
    let Some(val) = raw else { return Ok(None) };
    if val.is_null() {
        return Ok(None);
    }
    if let Some(n) = val.as_i64() {
        if n <= 0 {
            return Ok(None);
        }
        return Ok(Some(if n < 10_000_000_000 { n * 1000 } else { n }));
    }
    if let Some(s) = val.as_str() {
        let t = s.trim();
        if t.is_empty() {
            return Ok(None);
        }
        if let Ok(n) = t.parse::<i64>() {
            return Ok(Some(if n < 10_000_000_000 { n * 1000 } else { n }));
        }
        if let Ok(dt) = DateTime::parse_from_rfc3339(t) {
            return Ok(Some(dt.timestamp_millis()));
        }
        for fmt in [
            "%Y-%m-%d %H:%M",
            "%Y-%m-%d %H:%M:%S",
            "%Y-%m-%dT%H:%M",
            "%Y-%m-%dT%H:%M:%S",
        ] {
            if let Ok(naive) = NaiveDateTime::parse_from_str(t, fmt)
                && let Some(local_dt) = Local.from_local_datetime(&naive).earliest()
            {
                return Ok(Some(local_dt.timestamp_millis()));
            }
        }
        return Err("Invalid scheduledAt format. Use epoch ms, ISO-8601, or YYYY-MM-DD HH:MM".into());
    }
    Err("Invalid scheduledAt value".into())
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(120).collect::<String>().trim_matches('-').to_string()
}

fn row_to_json(r: &Row<'_>, include_html: bool) -> rusqlite::Result<Value> {
    let tags_raw: String = r.get("tags_json")?;
    let tags: Value = serde_json::from_str(&tags_raw).unwrap_or_else(|_| json!([]));
    let content_html: String = r.get("content_html")?;
    let word_count = content_html
        .split_whitespace()
        .filter(|w| !w.starts_with('<') && w.chars().any(char::is_alphanumeric))
        .count();
    let mut obj = json!({
        "id": r.get::<_, String>("id")?,
        "site": r.get::<_, String>("site")?,
        "title": r.get::<_, String>("title")?,
        "slug": r.get::<_, String>("slug")?,
        "excerpt": r.get::<_, String>("excerpt")?,
        "metaTitle": r.get::<_, String>("meta_title")?,
        "metaDescription": r.get::<_, String>("meta_description")?,
        "primaryKeyword": r.get::<_, String>("primary_keyword")?,
        "featuredImageUrl": r.get::<_, String>("featured_image_url")?,
        "featuredAlt": r.get::<_, String>("featured_alt")?,
        "category": r.get::<_, String>("category")?,
        "tags": tags,
        "author": r.get::<_, String>("author")?,
        "status": r.get::<_, String>("status")?,
        "scheduledAt": r.get::<_, Option<i64>>("scheduled_at")?,
        "publishedAt": r.get::<_, Option<i64>>("published_at")?,
        "remotePostId": r.get::<_, Option<String>>("remote_post_id")?,
        "remoteUrl": r.get::<_, Option<String>>("remote_url")?,
        "lastError": r.get::<_, Option<String>>("last_error")?,
        "retryCount": r.get::<_, i64>("retry_count")?,
        "nextRetryAt": r.get::<_, Option<i64>>("next_retry_at")?,
        "createdByBot": r.get::<_, Option<String>>("created_by_bot")?,
        "createdAt": r.get::<_, i64>("created_at")?,
        "updatedAt": r.get::<_, i64>("updated_at")?,
        "wordCount": word_count,
        "onSite": r.get::<_, i64>("on_site")? == 1,
        "hasContent": !content_html.trim().is_empty(),
    });
    if include_html {
        obj["contentHtml"] = json!(content_html);
    }
    Ok(obj)
}

fn fetch_one(c: &Connection, id: &str, include_html: bool) -> Result<Option<Value>, String> {
    c.query_row(
        "SELECT * FROM article_planner_posts WHERE id = ?1",
        [id],
        |r| row_to_json(r, include_html),
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn list_rows(
    c: &Connection,
    site: Option<&str>,
    status: Option<&str>,
    from: Option<i64>,
    to: Option<i64>,
    include_html: bool,
) -> Result<Value, String> {
    let mut sql = String::from("SELECT * FROM article_planner_posts WHERE 1=1");
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(s) = site.filter(|s| !s.trim().is_empty() && *s != "all") {
        // Articles of a website that is no longer connected can still be listed.
        let norm = normalize_site(Some(s)).unwrap_or_else(|_| s.trim().to_lowercase());
        sql.push_str(" AND site = ?");
        args.push(norm.into());
    }
    if let Some(st) = status.filter(|s| !s.trim().is_empty() && *s != "all") {
        let norm = normalize_status(Some(st))?;
        sql.push_str(" AND status = ?");
        args.push(norm.to_string().into());
    }
    if let Some(f) = from {
        sql.push_str(" AND (scheduled_at IS NULL OR scheduled_at >= ?)");
        args.push(f.into());
    }
    if let Some(t) = to {
        sql.push_str(" AND (scheduled_at IS NULL OR scheduled_at <= ?)");
        args.push(t.into());
    }
    sql.push_str(" ORDER BY CASE WHEN scheduled_at IS NULL THEN 1 ELSE 0 END, scheduled_at ASC, updated_at DESC LIMIT 200");
    let mut stmt = c.prepare(&sql).map_err(|e| e.to_string())?;
    let posts: Vec<Value> = stmt
        .query_map(rusqlite::params_from_iter(args), |r| row_to_json(r, include_html))
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .collect();

    let mut counts = json!({"total": 0, "draft": 0, "scheduled": 0, "publishing": 0, "published": 0, "failed": 0});
    let mut cs = c
        .prepare("SELECT status, COUNT(*) FROM article_planner_posts GROUP BY status")
        .map_err(|e| e.to_string())?;
    let mut total: i64 = 0;
    for row in cs.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).map_err(|e| e.to_string())?.flatten() {
        total += row.1;
        counts[row.0] = json!(row.1);
    }
    counts["total"] = json!(total);
    Ok(json!({"posts": posts, "counts": counts, "sites": crate::sites::views(), "statuses": STATUSES, "zone": crate::cron::zone()}))
}

fn create_record(c: &Connection, v: &Value, created_by_bot: Option<&str>) -> Result<Value, String> {
    let site = normalize_site(v["site"].as_str())?;
    let title = clean_str(v["title"].as_str(), 191);
    if title.is_empty() {
        return Err("Give the article a title".into());
    }
    let slug_raw = clean_str(v["slug"].as_str(), 191);
    let slug = if slug_raw.is_empty() { slugify(&title) } else { slugify(&slug_raw) };
    let excerpt = clean_str(v["excerpt"].as_str(), 320);
    let content_html = v
        .get("contentHtml")
        .or_else(|| v.get("content_html"))
        .or_else(|| v.get("html"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let content_html = if content_html.is_empty() {
        content_html
    } else {
        enforce_external_nofollow(&content_html, &site)
    };
    let meta_title = clean_str(v.get("metaTitle").or_else(|| v.get("meta_title")).and_then(Value::as_str), 191);
    let meta_description = clean_str(v.get("metaDescription").or_else(|| v.get("meta_description")).and_then(Value::as_str), 320);
    let primary_keyword = clean_str(
        v.get("primaryKeyword")
            .or_else(|| v.get("primary_keyword"))
            .or_else(|| v.get("focusKeyword"))
            .or_else(|| v.get("keyword"))
            .and_then(Value::as_str),
        191,
    );
    let featured_image_url = clean_str(
        v.get("featuredImageUrl")
            .or_else(|| v.get("featured_image_url"))
            .or_else(|| v.get("featuredImage"))
            .and_then(Value::as_str),
        2048,
    );
    let featured_alt = clean_str(
        v.get("featuredAlt").or_else(|| v.get("featured_alt")).and_then(Value::as_str),
        320,
    );
    let category = clean_str(v["category"].as_str(), 120);
    let tags_json = parse_tags_json(v);
    let author = clean_str(v["author"].as_str(), 120);
    let scheduled_at = parse_scheduled_at(v)?;
    let requested_status = v["status"].as_str();
    let status = match requested_status {
        Some(s) => normalize_status(Some(s))?,
        None => if scheduled_at.is_some() { "scheduled" } else { "draft" },
    };
    if status == "scheduled" && scheduled_at.is_none() {
        return Err("Scheduled articles require scheduledAt".into());
    }
    let id = crate::short_id();
    let ts = now();
    c.execute(
        "INSERT INTO article_planner_posts (
            id, site, title, slug, excerpt, content_html, meta_title, meta_description,
            primary_keyword, featured_image_url, featured_alt, category, tags_json, author,
            status, scheduled_at, created_by_bot, created_at, updated_at
        ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)",
        params![
            id, site, title, slug, excerpt, content_html, meta_title, meta_description,
            primary_keyword, featured_image_url, featured_alt, category, tags_json, author,
            status, scheduled_at, created_by_bot, ts, ts
        ],
    )
    .map_err(|e| e.to_string())?;
    fetch_one(c, &id, true)?.ok_or_else(|| "Article not found after create".into())
}

fn update_record(c: &Connection, id: &str, v: &Value) -> Result<Value, String> {
    let existing = fetch_one(c, id, true)?.ok_or_else(|| "Article not found".to_string())?;
    let site = if v.get("site").is_some() {
        normalize_site(v["site"].as_str())?
    } else {
        existing["site"].as_str().unwrap_or("").to_string()
    };
    let title = if v.get("title").is_some() {
        let t = clean_str(v["title"].as_str(), 191);
        if t.is_empty() { return Err("Title cannot be empty".into()); }
        t
    } else {
        existing["title"].as_str().unwrap_or("").to_string()
    };
    let slug = if v.get("slug").is_some() {
        slugify(&clean_str(v["slug"].as_str(), 191))
    } else {
        existing["slug"].as_str().unwrap_or("").to_string()
    };
    let excerpt = if v.get("excerpt").is_some() {
        clean_str(v["excerpt"].as_str(), 320)
    } else {
        existing["excerpt"].as_str().unwrap_or("").to_string()
    };
    let content_html = if let Some(raw_html) = v
        .get("contentHtml")
        .or_else(|| v.get("content_html"))
        .or_else(|| v.get("html"))
        .and_then(Value::as_str)
    {
        if raw_html.trim().is_empty() {
            String::new()
        } else {
            enforce_external_nofollow(raw_html, &site)
        }
    } else {
        existing["contentHtml"].as_str().unwrap_or("").to_string()
    };
    let meta_title = if v.get("metaTitle").or_else(|| v.get("meta_title")).is_some() {
        clean_str(v.get("metaTitle").or_else(|| v.get("meta_title")).and_then(Value::as_str), 191)
    } else {
        existing["metaTitle"].as_str().unwrap_or("").to_string()
    };
    let meta_description = if v.get("metaDescription").or_else(|| v.get("meta_description")).is_some() {
        clean_str(v.get("metaDescription").or_else(|| v.get("meta_description")).and_then(Value::as_str), 320)
    } else {
        existing["metaDescription"].as_str().unwrap_or("").to_string()
    };
    let primary_keyword = if v
        .get("primaryKeyword")
        .or_else(|| v.get("primary_keyword"))
        .or_else(|| v.get("focusKeyword"))
        .or_else(|| v.get("keyword"))
        .is_some()
    {
        clean_str(
            v.get("primaryKeyword")
                .or_else(|| v.get("primary_keyword"))
                .or_else(|| v.get("focusKeyword"))
                .or_else(|| v.get("keyword"))
                .and_then(Value::as_str),
            191,
        )
    } else {
        existing["primaryKeyword"].as_str().unwrap_or("").to_string()
    };
    let featured_image_url = if v
        .get("featuredImageUrl")
        .or_else(|| v.get("featured_image_url"))
        .or_else(|| v.get("featuredImage"))
        .is_some()
    {
        clean_str(
            v.get("featuredImageUrl")
                .or_else(|| v.get("featured_image_url"))
                .or_else(|| v.get("featuredImage"))
                .and_then(Value::as_str),
            2048,
        )
    } else {
        existing["featuredImageUrl"].as_str().unwrap_or("").to_string()
    };
    let featured_alt = if v.get("featuredAlt").or_else(|| v.get("featured_alt")).is_some() {
        clean_str(v.get("featuredAlt").or_else(|| v.get("featured_alt")).and_then(Value::as_str), 320)
    } else {
        existing["featuredAlt"].as_str().unwrap_or("").to_string()
    };
    let category = if v.get("category").is_some() {
        clean_str(v["category"].as_str(), 120)
    } else {
        existing["category"].as_str().unwrap_or("").to_string()
    };
    let tags_json = if v.get("tags").or_else(|| v.get("tagsJson")).or_else(|| v.get("tags_json")).is_some() {
        parse_tags_json(v)
    } else {
        serde_json::to_string(&existing["tags"]).unwrap_or_else(|_| "[]".into())
    };
    let author = if v.get("author").is_some() {
        clean_str(v["author"].as_str(), 120)
    } else {
        existing["author"].as_str().unwrap_or("").to_string()
    };
    let scheduled_at = if v.get("scheduledAt").or_else(|| v.get("scheduled_at")).or_else(|| v.get("at")).is_some() {
        parse_scheduled_at(v)?
    } else {
        existing["scheduledAt"].as_i64()
    };
    let status = if v.get("status").is_some() {
        normalize_status(v["status"].as_str())?
    } else {
        normalize_status(existing["status"].as_str())?
    };
    if status == "scheduled" && scheduled_at.is_none() {
        return Err("Scheduled articles require scheduledAt".into());
    }
    let reset_retry = status == "scheduled" || status == "draft";
    let ts = now();
    c.execute(
        "UPDATE article_planner_posts SET
            site=?1, title=?2, slug=?3, excerpt=?4, content_html=?5,
            meta_title=?6, meta_description=?7, primary_keyword=?8,
            featured_image_url=?9, featured_alt=?10, category=?11,
            tags_json=?12, author=?13, status=?14, scheduled_at=?15,
            last_error=CASE WHEN ?16 THEN NULL ELSE last_error END,
            retry_count=CASE WHEN ?16 THEN 0 ELSE retry_count END,
            next_retry_at=CASE WHEN ?16 THEN NULL ELSE next_retry_at END,
            updated_at=?17
         WHERE id=?18",
        params![
            site, title, slug, excerpt, content_html,
            meta_title, meta_description, primary_keyword,
            featured_image_url, featured_alt, category,
            tags_json, author, status, scheduled_at,
            reset_retry, ts, id
        ],
    )
    .map_err(|e| e.to_string())?;
    fetch_one(c, id, true)?.ok_or_else(|| "Article not found after update".into())
}

fn is_transient_error(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    e.contains("did not answer")
        || e.contains("timeout")
        || e.contains("timed out")
        || e.contains("answered 500")
        || e.contains("answered 502")
        || e.contains("answered 503")
        || e.contains("answered 504")
        || e.contains("answered 429")
}

/// Publishes one article planner row via the safe Content API (NO approval card, NO raw DB writes).
pub async fn publish_article(app: &AppState, id: &str) -> Result<Value, String> {
    // An article that did reach the website although the answer got lost is not posted again.
    if !fetch_one(&app.db.conn(), id, false)?.is_some_and(|r| on_site(&r) || !schedules(&r["site"])) {
        let _ = sync(app, true).await;
    }
    let first = fetch_one(&app.db.conn(), id, false)?.ok_or("Article not found")?;
    if on_site(&first) {
        let done = match first["status"].as_str() {
            Some("published") => Ok(first),
            _ => edit_on_site(app, &first, &json!({"status": "published"})).await,
        };
        changed(app);
        return done.map(|article| json!({"published": true, "article": article}));
    }
    let row = {
        let c = app.db.conn();
        fetch_one(&c, id, true)?.ok_or_else(|| "Article not found".to_string())?
    };
    let site = match normalize_site(row["site"].as_str()) {
        Ok(site) => site,
        Err(e) => {
            mark_failed(app, id, &e);
            return Err(e);
        }
    };
    let site = site.as_str();
    let title = row["title"].as_str().unwrap_or("").trim();
    let html_raw = row["contentHtml"].as_str().unwrap_or("").trim();
    if title.is_empty() || html_raw.is_empty() {
        let err = "Article needs both title and contentHtml before publishing".to_string();
        mark_failed(app, id, &err);
        return Err(err);
    }
    let sanitized_html = enforce_external_nofollow(html_raw, site);
    let keyword = row["primaryKeyword"].as_str().unwrap_or("");
    let report = lint_for_site(&sanitized_html, keyword, Some(site));
    if report["pass"] != true {
        let hard = report["hard"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "))
            .unwrap_or_else(|| "Lint failed".into());
        let err = format!("SEO quality lint failed: {hard}");
        mark_failed(app, id, &err);
        return Err(err);
    }
    let featured_img = row["featuredImageUrl"].as_str().unwrap_or("").trim();
    let featured_alt = row["featuredAlt"].as_str().unwrap_or("").trim();
    if featured_img.is_empty() {
        let err = "Publishing requires featuredImageUrl".to_string();
        mark_failed(app, id, &err);
        return Err(err);
    }
    let alt_final = if featured_alt.is_empty() { title } else { featured_alt };
    let slug = row["slug"].as_str().unwrap_or("");
    let author = {
        let a = row["author"].as_str().unwrap_or("").trim();
        if a.is_empty() { default_author(site) } else { a.to_string() }
    };
    let mut post_payload = serde_json::Map::new();
    post_payload.insert("title".into(), json!(title));
    if !slug.is_empty() { post_payload.insert("slug".into(), json!(slug)); }
    let excerpt = row["excerpt"].as_str().unwrap_or("").trim();
    if !excerpt.is_empty() { post_payload.insert("excerpt".into(), json!(excerpt)); }
    post_payload.insert("html".into(), json!(sanitized_html));
    post_payload.insert("featuredImage".into(), json!(featured_img));
    post_payload.insert("featuredAlt".into(), json!(alt_final));
    post_payload.insert("author".into(), json!(author));
    let category = row["category"].as_str().unwrap_or("").trim();
    if !category.is_empty() { post_payload.insert("category".into(), json!(category)); }
    if let Some(tags) = row["tags"].as_array()
        && !tags.is_empty()
    {
        post_payload.insert("tags".into(), json!(tags));
    }
    let meta_title = row["metaTitle"].as_str().unwrap_or("").trim();
    if !meta_title.is_empty() { post_payload.insert("metaTitle".into(), json!(meta_title)); }
    let meta_desc = row["metaDescription"].as_str().unwrap_or("").trim();
    if !meta_desc.is_empty() { post_payload.insert("metaDescription".into(), json!(meta_desc)); }
    if !keyword.trim().is_empty() { post_payload.insert("focusKeyword".into(), json!(keyword.trim())); }
    post_payload.insert("published".into(), json!(true));

    let remote_id = row["remotePostId"].as_str().filter(|s| !s.trim().is_empty());
    let retry_count = row["retryCount"].as_i64().unwrap_or(0);

    match publish_to_site(app, site, remote_id, &Value::Object(post_payload)).await {
        Ok(res) => {
            let new_remote_id = res["post"]["id"]
                .as_str()
                .map(str::to_string)
                .or_else(|| res["post"]["id"].as_i64().map(|n| n.to_string()))
                .or_else(|| res["id"].as_str().map(str::to_string))
                .or_else(|| res["id"].as_i64().map(|n| n.to_string()))
                .or_else(|| remote_id.map(str::to_string));
            let new_remote_url = res["url"]
                .as_str()
                .or_else(|| res["post"]["url"].as_str())
                .map(str::to_string);
            let ts = now();
            {
                let c = app.db.conn();
                let _ = c.execute(
                    "UPDATE article_planner_posts SET
                        content_html=?1, status='published', published_at=?2,
                        remote_post_id=?3, remote_url=?4, last_error=NULL,
                        retry_count=0, next_retry_at=NULL, updated_at=?2
                     WHERE id=?5",
                    params![sanitized_html, ts, new_remote_id, new_remote_url, id],
                );
            }
            changed(app);
            let updated = {
                let c = app.db.conn();
                fetch_one(&c, id, true)?.unwrap_or(res)
            };
            Ok(json!({"published": true, "article": updated, "lint": report}))
        }
        Err(err) => {
            if is_transient_error(&err) && retry_count < MAX_RETRIES {
                let next_retry = retry_count + 1;
                let backoff_ms = match next_retry {
                    1 => 2 * 60 * 1000,
                    2 => 10 * 60 * 1000,
                    _ => 30 * 60 * 1000,
                };
                let ts = now();
                {
                    let c = app.db.conn();
                    let _ = c.execute(
                        "UPDATE article_planner_posts SET
                            status='scheduled', retry_count=?1, next_retry_at=?2,
                            last_error=?3, updated_at=?4
                         WHERE id=?5",
                        params![next_retry, ts + backoff_ms, err, ts, id],
                    );
                }
                changed(app);
            } else {
                mark_failed(app, id, &err);
            }
            Err(err)
        }
    }
}

fn mark_failed(app: &AppState, id: &str, err: &str) {
    let ts = now();
    let _ = app.db.conn().execute(
        "UPDATE article_planner_posts SET status='failed', last_error=?1, next_retry_at=NULL, updated_at=?2 WHERE id=?3",
        params![err, ts, id],
    );
    changed(app);
}

fn claim_due_ids(c: &Connection, ts: i64) -> Vec<String> {
    let _ = c.execute(
        "UPDATE article_planner_posts SET status='failed', last_error='Publish timed out after 10 minutes', updated_at=?1
         WHERE status='publishing' AND updated_at < ?2",
        params![ts, ts - STUCK_PUBLISHING_MS],
    );
    let ids: Vec<String> = {
        let Ok(mut stmt) = c.prepare(
            "SELECT id FROM article_planner_posts
             WHERE status='scheduled' AND on_site=0 AND scheduled_at IS NOT NULL AND scheduled_at <= ?1
               AND (next_retry_at IS NULL OR next_retry_at <= ?1)
             ORDER BY scheduled_at ASC LIMIT 5",
        ) else {
            return Vec::new();
        };
        stmt.query_map([ts], |r| r.get::<_, String>(0))
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .collect()
    };
    let mut claimed = Vec::new();
    for id in ids {
        if c.execute(
            "UPDATE article_planner_posts SET status='publishing', updated_at=?1 WHERE id=?2 AND status='scheduled'",
            params![ts, id],
        )
        .unwrap_or(0)
            == 1
        {
            claimed.push(id);
        }
    }
    claimed
}

async fn publish_due(app: &AppState) {
    let ids = {
        let c = app.db.conn();
        claim_due_ids(&c, now())
    };
    if ids.is_empty() {
        return;
    }
    changed(app);
    for id in ids {
        let _ = publish_article(app, &id).await;
    }
}

/// Changes when any article does.
fn fingerprint(app: &AppState) -> String {
    app.db
        .conn()
        .query_row("SELECT COUNT(*)||':'||COALESCE(SUM(updated_at),0)||':'||COALESCE(SUM(scheduled_at),0) FROM article_planner_posts", [], |r| r.get(0))
        .unwrap_or_default()
}

/// Starts the background Article Planner auto-publisher (ticks every 20s).
pub fn start(app: Arc<crate::runner::App>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(20));
        loop {
            tick.tick().await;
            publish_due(&app).await;
            if !scheduling_sites().is_empty() && now() - site_state().lock().unwrap().0 > SYNC_EVERY.as_millis() as i64 {
                let before = fingerprint(&app);
                let _ = sync(&app, true).await;
                if fingerprint(&app) != before {
                    changed(&app);
                }
            }
        }
    });
}

// ---- HTTP API handlers ----------------------------------------------------------------------

#[derive(serde::Deserialize, Default)]
pub struct ListQuery {
    site: Option<String>,
    status: Option<String>,
    from: Option<i64>,
    to: Option<i64>,
}

pub async fn list_posts(State(app): State<AppState>, Query(q): Query<ListQuery>) -> Res {
    list_fresh(&app, q.site.as_deref(), q.status.as_deref(), q.from, q.to).await.map(Json).map_err(bad)
}

/// The planner's list with the website's articles in it. A website that does not answer never
/// hides the list: the last known one is shown with the reason.
async fn list_fresh(app: &AppState, site: Option<&str>, status: Option<&str>, from: Option<i64>, to: Option<i64>) -> Result<Value, String> {
    if !scheduling_sites().is_empty() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(12), sync(app, false)).await;
    }
    let mut res = list_rows(&app.db.conn(), site, status, from, to, false)?;
    let (at, error) = site_state().lock().unwrap().clone();
    res["sync"] = json!({"at": at, "error": error});
    Ok(res)
}

pub async fn get_post(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let mut post = full_article(&app, &id)
        .await
        .map_err(bad)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Article not found".into()))?;
    let html = post["contentHtml"].as_str().unwrap_or("");
    let kw = post["primaryKeyword"].as_str().unwrap_or("");
    let site = post["site"].as_str();
    post["lint"] = lint_for_site(html, kw, site);
    Ok(Json(post))
}

pub async fn create_post(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let created = save_article(&app, None, &v, None).await.map_err(bad)?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update_post(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    save_article(&app, Some(&id), &v, None).await.map(Json).map_err(bad)
}

/// Deletes ONLY the local planner entry — NEVER touches remote website posts.
pub async fn delete_post(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    delete_article(&app.db.conn(), &id).map_err(bad)?;
    changed(&app);
    Ok(Json(json!({"deleted": true, "localOnly": true})))
}

pub async fn schedule_post(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    let scheduled_at = parse_scheduled_at(&v).map_err(bad)?.ok_or_else(|| bad("Give scheduledAt"))?;
    save_article(&app, Some(&id), &json!({"status": "scheduled", "scheduledAt": scheduled_at}), None).await.map(Json).map_err(bad)
}

pub async fn publish_now(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    {
        let c = app.db.conn();
        let exists = fetch_one(&c, &id, false).map_err(bad)?;
        if exists.is_none() {
            return Err(ApiError(StatusCode::NOT_FOUND, "Article not found".into()));
        }
        let _ = c.execute(
            "UPDATE article_planner_posts SET status='publishing', updated_at=?1 WHERE id=?2 AND on_site=0",
            params![now(), id],
        );
    }
    changed(&app);
    let res = publish_article(&app, &id).await.map_err(bad)?;
    Ok(Json(res))
}

pub async fn lint_preview(Json(v): Json<Value>) -> Res {
    let html = v["contentHtml"].as_str().or(v["html"].as_str()).unwrap_or("");
    let kw = v["primaryKeyword"].as_str().or(v["keyword"].as_str()).unwrap_or("");
    let site = v["site"].as_str();
    let sanitized = if let Some(s) = site.filter(|s| !s.is_empty()) {
        enforce_external_nofollow(html, s)
    } else {
        html.to_string()
    };
    Ok(Json(json!({
        "lint": lint_for_site(&sanitized, kw, site),
        "sanitizedHtml": sanitized,
    })))
}

// ---- Bot Tool -------------------------------------------------------------------------------

pub fn tool() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "article_planner",
            "description": format!("Manage the Article Planner for the owner's connected websites: {}. Plan 30-day SEO calendars, save drafts, schedule articles for automatic publishing via the safe Content APIs (no approval card required at publish time), inspect lint status, or publish now. delete removes ONLY the local planner entry, never remote site posts. For a website that schedules posts itself, the list includes every article that is on it (onSite true), also ones scheduled there; a finished article you schedule here is then scheduled on the website, which publishes it on time, and lastError says why one is not there yet. Never post it again with the content tool.", crate::sites::listed()),
            "parameters": {
                "type": "object",
                "properties": {
                    "operation": {"type": "string", "enum": ["list", "get", "create", "update", "delete", "schedule", "publish_now"]},
                    "id": {"type": "string"},
                    "site": crate::sites::schema(&["all"]),
                    "status": {"type": "string", "enum": ["draft", "scheduled", "publishing", "published", "failed", "all"]},
                    "title": {"type": "string"},
                    "slug": {"type": "string"},
                    "excerpt": {"type": "string"},
                    "contentHtml": {"type": "string", "description": "Article HTML body."},
                    "source": {"type": "string", "description": "Optional relative /outputs path to load contentHtml from."},
                    "path": {"type": "string", "description": "Optional relative /workspace path to load contentHtml from."},
                    "metaTitle": {"type": "string"},
                    "metaDescription": {"type": "string"},
                    "primaryKeyword": {"type": "string"},
                    "featuredImageUrl": {"type": "string"},
                    "featuredAlt": {"type": "string"},
                    "category": {"type": "string"},
                    "tags": {"type": "array", "items": {"type": "string"}},
                    "author": {"type": "string"},
                    "scheduledAt": {"description": "Scheduled publish time: epoch ms, ISO-8601, or local YYYY-MM-DD HH:MM."}
                },
                "required": ["operation"],
                "additionalProperties": false
            }
        }
    })
}

pub async fn run(app: &AppState, bot: &Bot, v: &Value) -> Result<Value, String> {
    let mut payload = v.clone();
    if payload.get("contentHtml").is_none() {
        if let Some(src) = v["source"].as_str() {
            let bytes = crate::broker_files::read_named(app, &bot.id, src, true)?;
            let html = String::from_utf8(bytes).map_err(|_| "Article HTML must be UTF-8")?;
            payload["contentHtml"] = json!(html);
        } else if let Some(p) = v["path"].as_str() {
            let bytes = crate::broker_files::read_named(app, &bot.id, p, false)?;
            let html = String::from_utf8(bytes).map_err(|_| "Article HTML must be UTF-8")?;
            payload["contentHtml"] = json!(html);
        }
    }
    match v["operation"].as_str().unwrap_or("") {
        "list" => {
            list_fresh(app, v["site"].as_str(), v["status"].as_str(), None, None).await
        }
        "get" => {
            let id = v["id"].as_str().ok_or("Give article id")?;
            let mut post = full_article(app, id).await?.ok_or("Article not found")?;
            let html = post["contentHtml"].as_str().unwrap_or("");
            let kw = post["primaryKeyword"].as_str().unwrap_or("");
            post["lint"] = lint_for_site(html, kw, post["site"].as_str());
            Ok(post)
        }
        "create" => {
            save_article(app, None, &payload, Some(&bot.id)).await
        }
        "update" => {
            let id = v["id"].as_str().ok_or("Give article id")?;
            save_article(app, Some(id), &payload, None).await
        }
        "delete" => {
            let id = v["id"].as_str().ok_or("Give article id")?;
            delete_article(&app.db.conn(), id)?;
            changed(app);
            Ok(json!({"deleted": true, "localOnly": true}))
        }
        "schedule" => {
            let id = v["id"].as_str().ok_or("Give article id")?;
            let scheduled_at = parse_scheduled_at(&payload)?.ok_or("Give scheduledAt")?;
            save_article(app, Some(id), &json!({"status": "scheduled", "scheduledAt": scheduled_at}), None).await
        }
        "publish_now" => {
            let id = v["id"].as_str().ok_or("Give article id")?;
            {
                let c = app.db.conn();
                if fetch_one(&c, id, false)?.is_none() {
                    return Err("Article not found".into());
                }
                let _ = c.execute(
                    "UPDATE article_planner_posts SET status='publishing', updated_at=?1 WHERE id=?2 AND on_site=0",
                    params![now(), id],
                );
            }
            changed(app);
            publish_article(app, id).await
        }
        _ => Err("Choose operation: list, get, create, update, delete, schedule, publish_now".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        c
    }

    #[test]
    fn crud_schedule_filter_and_nofollow_enforcement() {
        let c = mem_db();
        let created = create_record(
            &c,
            &json!({
                "site": "acme",
                "title": "Best Marketplace Alternatives 2026",
                "primaryKeyword": "marketplace alternatives",
                "contentHtml": "<p>Compare marketplace alternatives like <a href=\"https://example.com\">Example</a> and <a href=\"https://acme.example/pricing\">Acme</a>.</p>",
                "tags": ["marketplace", "ecommerce"],
                "scheduledAt": 1800000000000_i64
            }),
            Some("writer"),
        )
        .unwrap();
        let id = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["status"], "scheduled");
        assert_eq!(created["slug"], "best-marketplace-alternatives-2026");
        let html = created["contentHtml"].as_str().unwrap();
        assert!(html.contains("https://example.com\" rel=\"nofollow noopener\""), "{html}");
        assert!(html.contains("<a href=\"https://acme.example/pricing\">"), "{html}");

        // Filter by site
        let list_biz = list_rows(&c, Some("acme"), None, None, None, false).unwrap();
        assert_eq!(list_biz["posts"].as_array().unwrap().len(), 1);
        let list_bfs = list_rows(&c, Some("beacon"), None, None, None, false).unwrap();
        assert_eq!(list_bfs["posts"].as_array().unwrap().len(), 0);

        // Claim due items
        let not_due = claim_due_ids(&c, 1799999999000);
        assert!(not_due.is_empty());
        let due = claim_due_ids(&c, 1800000001000);
        assert_eq!(due, vec![id.clone()]);
        let after = fetch_one(&c, &id, false).unwrap().unwrap();
        assert_eq!(after["status"], "publishing");

        // Update back to draft & delete locally
        let upd = update_record(&c, &id, &json!({"status": "draft", "title": "Updated Title"})).unwrap();
        assert_eq!(upd["title"], "Updated Title");
        assert_eq!(upd["status"], "draft");
        assert_eq!(c.execute("DELETE FROM article_planner_posts WHERE id = ?1", [&id]).unwrap(), 1);
        assert!(fetch_one(&c, &id, false).unwrap().is_none());
    }

    fn site_article(id: &str, slug: &str, status: &str, at: Option<&str>) -> Value {
        json!({"id": id, "slug": slug, "title": format!("Title {slug}"), "status": status, "scheduledAt": at,
            "publishedAt": (status == "published").then_some("2026-12-12T12:15:41.038Z"), "seo": {"focusKeyword": "kw"},
            "coverImage": "https://x/y.webp", "tags": ["a", "b"], "authorName": "Team", "url": "https://acme.example/blog/x", "updatedAt": "2026-12-25T19:59:51.699Z"})
    }

    #[test]
    fn the_websites_articles_show_and_zev_never_publishes_them_itself() {
        let c = mem_db();
        let planned = create_record(&c, &json!({"site": "acme", "title": "Mine", "slug": "mine", "scheduledAt": 1800000000000_i64}), None).unwrap();
        let other = create_record(&c, &json!({"site": "acme", "title": "Only here"}), None).unwrap();
        mirror_all(&c, "acme", &[
            site_article("r1", "first", "scheduled", Some("2027-01-22T20:00:00.000Z")),
            site_article("r2", "second", "published", None),
            site_article("r3", "mine", "scheduled", Some("2027-01-10T20:00:00.000Z")),
        ]).unwrap();
        let all = list_rows(&c, None, None, None, None, false).unwrap();
        assert_eq!(all["posts"].as_array().unwrap().len(), 4, "the article planned here is the same one there: {all}");
        assert_eq!((all["counts"]["scheduled"].as_i64(), all["counts"]["published"].as_i64()), (Some(2), Some(1)));
        let mine = fetch_one(&c, planned["id"].as_str().unwrap(), false).unwrap().unwrap();
        assert!(on_site(&mine));
        assert_eq!(mine["scheduledAt"], 1799611200000_i64);
        assert!(claim_due_ids(&c, i64::MAX - 1).is_empty(), "the website publishes its own articles");
        assert!(delete_article(&c, mine["id"].as_str().unwrap()).is_err());
        // Gone on the website: gone here. Planned only here: stays.
        mirror_all(&c, "acme", &[site_article("r2", "second", "published", None)]).unwrap();
        let left = list_rows(&c, None, None, None, None, false).unwrap();
        assert_eq!(left["posts"].as_array().unwrap().len(), 2);
        assert!(delete_article(&c, other["id"].as_str().unwrap()).is_ok());
        // One broken post changes nothing.
        assert!(mirror_all(&c, "acme", &[json!({"id": "r9"})]).is_err());
        assert_eq!(list_rows(&c, None, None, None, None, false).unwrap()["posts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn an_edit_sends_only_what_changed() {
        let c = mem_db();
        let mut post = site_article("r1", "first", "scheduled", Some("2099-01-22T20:00:30.000Z"));
        post["body"] = json!("<p>Text</p>");
        let id = mirror(&c, "acme", &post).unwrap();
        let row = fetch_one(&c, &id, true).unwrap().unwrap();
        let form = json!({"site": "acme", "status": "scheduled", "title": "Title first", "slug": "first", "excerpt": "", "contentHtml": "<p>Text</p>",
            "tags": "a, b", "author": "Team", "primaryKeyword": "kw", "scheduledAt": iso_ms(&json!("2099-01-22T20:00:00Z"))});
        assert!(edits(&row, &form).unwrap().is_empty(), "saving an untouched form changes nothing on the website");
        let moved = edits(&row, &json!({"status": "scheduled", "scheduledAt": iso_ms(&json!("2099-02-01T10:00:00Z"))})).unwrap();
        assert_eq!(Value::Object(moved), json!({"status": "scheduled", "scheduledAt": "2099-02-01T10:00:00.000Z"}));
        assert_eq!(Value::Object(edits(&row, &json!({"status": "draft"})).unwrap()), json!({"status": "draft"}));
        assert!(edits(&row, &json!({"scheduledAt": 1000})).is_err(), "a past time would publish at once");
        assert!(edits(&row, &json!({"contentHtml": "<p>Too short</p>"})).unwrap_err().contains("quality check"));
    }
}
