//! Content Studio (Phase 1): brand editing styles, long-form source videos, content ideas & hooks,
//! and reels linked to source videos, ideas, styles, render jobs, and planner posts.
//!
//! Designed AI-first: ZevBot plans reels from long videos via tools and returns clean `zev-card`
//! summaries in chat, while the owner can also browse, edit, render, and schedule from the
//! clean Content workspace on Web and Flutter.

use crate::db::{Bot, now};
use crate::{AppState, Res, bad};
use axum::{
    Json,
    extract::{Path as UrlPath, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS brand_styles (
           id TEXT PRIMARY KEY,
           brand_id TEXT NOT NULL REFERENCES brands(id) ON DELETE CASCADE,
           name TEXT NOT NULL,
           description TEXT NOT NULL DEFAULT '',
           rules_json TEXT NOT NULL DEFAULT '{}',
           is_default INTEGER NOT NULL DEFAULT 0,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS brand_styles_brand ON brand_styles(brand_id);

         CREATE TABLE IF NOT EXISTS content_videos (
           id TEXT PRIMARY KEY,
           brand_id TEXT NOT NULL REFERENCES brands(id) ON DELETE CASCADE,
           title TEXT NOT NULL,
           kind TEXT NOT NULL DEFAULT 'long_form',
           source_url_or_path TEXT NOT NULL DEFAULT '',
           duration_sec REAL,
           transcript_text TEXT NOT NULL DEFAULT '',
           style_id TEXT REFERENCES brand_styles(id) ON DELETE SET NULL,
           status TEXT NOT NULL DEFAULT 'ready',
           notes TEXT NOT NULL DEFAULT '',
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS content_videos_brand ON content_videos(brand_id, created_at DESC);

         CREATE TABLE IF NOT EXISTS content_ideas (
           id TEXT PRIMARY KEY,
           brand_id TEXT NOT NULL REFERENCES brands(id) ON DELETE CASCADE,
           video_id TEXT REFERENCES content_videos(id) ON DELETE SET NULL,
           title TEXT NOT NULL,
           angle TEXT NOT NULL DEFAULT '',
           hook_type TEXT NOT NULL DEFAULT '',
           hook_text TEXT NOT NULL DEFAULT '',
           notes TEXT NOT NULL DEFAULT '',
           status TEXT NOT NULL DEFAULT 'idea',
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS content_ideas_brand ON content_ideas(brand_id, created_at DESC);

         CREATE TABLE IF NOT EXISTS content_reels (
           id TEXT PRIMARY KEY,
           brand_id TEXT NOT NULL REFERENCES brands(id) ON DELETE CASCADE,
           source_video_id TEXT REFERENCES content_videos(id) ON DELETE SET NULL,
           idea_id TEXT REFERENCES content_ideas(id) ON DELETE SET NULL,
           style_id TEXT REFERENCES brand_styles(id) ON DELETE SET NULL,
           title TEXT NOT NULL,
           hook_text TEXT NOT NULL DEFAULT '',
           hook_type TEXT NOT NULL DEFAULT '',
           idea_angle TEXT NOT NULL DEFAULT '',
           start_sec REAL,
           end_sec REAL,
           duration_sec REAL,
           output_path TEXT,
           thumbnail_path TEXT,
           render_job_id TEXT,
           status TEXT NOT NULL DEFAULT 'planned',
           planner_post_id TEXT REFERENCES posts(id) ON DELETE SET NULL,
           created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS content_reels_brand ON content_reels(brand_id, created_at DESC);
         CREATE INDEX IF NOT EXISTS content_reels_video ON content_reels(source_video_id);",
    )?;
    // Word timings of the voice (voice.rs), and columns content_update_video has always offered.
    // `bot_id` is the bot whose /outputs the file is in; width and height are measured (studio_media.rs).
    for (table, col, kind) in [
        ("content_videos", "timing_id", "TEXT"),
        ("content_videos", "script", "TEXT NOT NULL DEFAULT ''"),
        ("content_videos", "youtube_url", "TEXT NOT NULL DEFAULT ''"),
        ("content_videos", "bot_id", "TEXT"),
        ("content_videos", "width", "INTEGER"),
        ("content_videos", "height", "INTEGER"),
        ("content_reels", "script", "TEXT NOT NULL DEFAULT ''"),
        ("content_reels", "notes", "TEXT NOT NULL DEFAULT ''"),
        ("content_reels", "youtube_url", "TEXT NOT NULL DEFAULT ''"),
        ("content_reels", "bot_id", "TEXT"),
    ] {
        let exists: bool = c
            .prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?
            .exists([table, col])?;
        if !exists {
            c.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {kind}"))?;
        }
    }

    Ok(())
}

/// Starter editing styles for a new brand; the owner edits or deletes them.
pub fn starter_styles(c: &Connection, brand_id: &str) -> rusqlite::Result<()> {
    let t = now();
    let styles = [
        (
            "Energetic Promo",
            "Fast-paced promo reels with music from frame 1 and clean centered captions.",
            json!({
                "musicMood": "Energetic beat from frame 1",
                "captionsStyle": "Bold centered dialogue captions, no duplicated dialogue",
                "pacing": "Fast cuts every 2-3 seconds, punchy transitions",
                "voice": "ElevenLabs, a voice that fits the brand",
                "endCard": "Clear offer and call-to-action end card",
                "platformNotes": "9:16 vertical, safe-zone margins for Reels, Shorts and TikTok",
                "customRules": ["Real screens of the product", "Only claims the brand can prove"]
            }),
            1i64,
        ),
        (
            "Calm Tutorial",
            "Clear step-by-step tutorials in everyday language.",
            json!({
                "musicMood": "Subtle ambient background",
                "captionsStyle": "Clean readable lower-third subtitles",
                "pacing": "Measured: hook, practical steps, short outro",
                "voice": "ElevenLabs, a calm voice in the audience's language",
                "endCard": "Short outro with the website address",
                "platformNotes": "YouTube, YouTube Shorts and Instagram Reels",
                "customRules": ["Every sentence must be complete", "Show each click on screen"]
            }),
            0,
        ),
        (
            "Offer Ad 9:16",
            "Direct-response vertical ad with a strong first three seconds and a clear offer.",
            json!({
                "musicMood": "High-energy commercial beat",
                "captionsStyle": "High-contrast captions inside the 9:16 safe zone",
                "pacing": "Hook in the first 1.5s, quick proof, crystal-clear offer",
                "voice": "ElevenLabs, an announcer voice for the offer",
                "endCard": "Offer end card with price and call to action",
                "platformNotes": "Meta Reels and Stories, TikTok Ads",
                "customRules": ["Say the price exactly as the owner gave it", "No stretched screens"]
            }),
            0,
        ),
    ];
    for (i, (name, desc, rules, is_def)) in styles.into_iter().enumerate() {
        c.execute(
            "INSERT INTO brand_styles (id, brand_id, name, description, rules_json, is_default, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![crate::short_id(), brand_id, name, desc, rules.to_string(), is_def, t + i as i64],
        )?;
    }
    Ok(())
}

fn clean(s: Option<&str>, max: usize) -> Option<String> {
    s.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(max).collect())
}

fn resolve_brand(c: &Connection, name_or_id: &str) -> Option<String> {
    c.query_row(
        "SELECT id FROM brands WHERE id = ?1 OR lower(name) = lower(?1)",
        [name_or_id.trim()],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn notify(app: &AppState) {
    app.send(json!({ "type": "workspace", "area": "content" }));
}

// ---------------------------------------------------------------------------------------------
// Row mappers

fn style_row(r: &Row) -> rusqlite::Result<Value> {
    let rules_s: String = r.get("rules_json")?;
    let rules: Value = serde_json::from_str(&rules_s).unwrap_or_else(|_| json!({}));
    Ok(json!({
        "id": r.get::<_, String>("id")?,
        "brandId": r.get::<_, String>("brand_id")?,
        "name": r.get::<_, String>("name")?,
        "description": r.get::<_, String>("description")?,
        "rules": rules,
        "isDefault": r.get::<_, i64>("is_default")? != 0,
        "createdAt": r.get::<_, i64>("created_at")?,
        "updatedAt": r.get::<_, i64>("updated_at")?,
    }))
}

fn video_row(r: &Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>("id")?,
        "brandId": r.get::<_, String>("brand_id")?,
        "title": r.get::<_, String>("title")?,
        "kind": r.get::<_, String>("kind")?,
        "sourceUrlOrPath": r.get::<_, String>("source_url_or_path")?,
        "durationSec": r.get::<_, Option<f64>>("duration_sec")?,
        "transcriptText": r.get::<_, String>("transcript_text")?,
        "timingId": r.get::<_, Option<String>>("timing_id")?,
        "hasWordTimings": r.get::<_, Option<String>>("timing_id")?.is_some(),
        "script": r.get::<_, String>("script")?,
        "youtubeUrl": r.get::<_, String>("youtube_url")?,
        "botId": r.get::<_, Option<String>>("bot_id")?,
        "width": r.get::<_, Option<i64>>("width")?,
        "height": r.get::<_, Option<i64>>("height")?,
        "styleId": r.get::<_, Option<String>>("style_id")?,
        "status": r.get::<_, String>("status")?,
        "notes": r.get::<_, String>("notes")?,
        "createdAt": r.get::<_, i64>("created_at")?,
        "updatedAt": r.get::<_, i64>("updated_at")?,
    }))
}

fn idea_row(r: &Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>("id")?,
        "brandId": r.get::<_, String>("brand_id")?,
        "videoId": r.get::<_, Option<String>>("video_id")?,
        "title": r.get::<_, String>("title")?,
        "angle": r.get::<_, String>("angle")?,
        "hookType": r.get::<_, String>("hook_type")?,
        "hookText": r.get::<_, String>("hook_text")?,
        "notes": r.get::<_, String>("notes")?,
        "status": r.get::<_, String>("status")?,
        "createdAt": r.get::<_, i64>("created_at")?,
        "updatedAt": r.get::<_, i64>("updated_at")?,
    }))
}

fn reel_row(r: &Row) -> rusqlite::Result<Value> {
    let out_path: Option<String> = r.get("output_path")?;
    let thumb_path: Option<String> = r.get("thumbnail_path")?;
    // Only a finished render lies in the reels folder; a bot's own file is served by studio_media.rs.
    let render = |p: &&String| !p.starts_with('/');
    let out_url = out_path.as_ref().filter(render).and_then(|p| {
        std::path::Path::new(p)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| format!("/api/content/media/video/{n}"))
    });
    let thumb_url = thumb_path.as_ref().filter(render).and_then(|p| {
        std::path::Path::new(p)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| format!("/api/content/media/thumb/{n}"))
    });
    Ok(json!({
        "id": r.get::<_, String>("id")?,
        "brandId": r.get::<_, String>("brand_id")?,
        "sourceVideoId": r.get::<_, Option<String>>("source_video_id")?,
        "ideaId": r.get::<_, Option<String>>("idea_id")?,
        "styleId": r.get::<_, Option<String>>("style_id")?,
        "title": r.get::<_, String>("title")?,
        "hookText": r.get::<_, String>("hook_text")?,
        "hookType": r.get::<_, String>("hook_type")?,
        "ideaAngle": r.get::<_, String>("idea_angle")?,
        "startSec": r.get::<_, Option<f64>>("start_sec")?,
        "endSec": r.get::<_, Option<f64>>("end_sec")?,
        "durationSec": r.get::<_, Option<f64>>("duration_sec")?,
        "outputPath": out_path,
        "thumbnailPath": thumb_path,
        "outputUrl": out_url,
        "thumbnailUrl": thumb_url,
        "script": r.get::<_, String>("script")?,
        "notes": r.get::<_, String>("notes")?,
        "youtubeUrl": r.get::<_, String>("youtube_url")?,
        "botId": r.get::<_, Option<String>>("bot_id")?,
        "renderJobId": r.get::<_, Option<String>>("render_job_id")?,
        "status": r.get::<_, String>("status")?,
        "plannerPostId": r.get::<_, Option<String>>("planner_post_id")?,
        "createdAt": r.get::<_, i64>("created_at")?,
        "updatedAt": r.get::<_, i64>("updated_at")?,
    }))
}

fn query_styles(c: &Connection, brand: Option<&str>) -> Vec<Value> {
    let mut s = c
        .prepare(
            "SELECT * FROM brand_styles WHERE (?1 IS NULL OR brand_id = ?1)
             ORDER BY is_default DESC, created_at ASC",
        )
        .unwrap();
    s.query_map([brand], style_row)
        .unwrap()
        .filter_map(Result::ok)
        .collect()
}

fn query_videos(c: &Connection, brand: Option<&str>) -> Vec<Value> {
    let mut s = c
        .prepare(
            "SELECT * FROM content_videos WHERE (?1 IS NULL OR brand_id = ?1)
             ORDER BY created_at DESC LIMIT 200",
        )
        .unwrap();
    s.query_map([brand], video_row)
        .unwrap()
        .filter_map(Result::ok)
        .collect()
}

fn query_ideas(c: &Connection, brand: Option<&str>) -> Vec<Value> {
    let mut s = c
        .prepare(
            "SELECT * FROM content_ideas WHERE (?1 IS NULL OR brand_id = ?1)
             ORDER BY created_at DESC LIMIT 300",
        )
        .unwrap();
    s.query_map([brand], idea_row)
        .unwrap()
        .filter_map(Result::ok)
        .collect()
}

fn query_reels(c: &Connection, brand: Option<&str>) -> Vec<Value> {
    let mut s = c
        .prepare(
            "SELECT * FROM content_reels WHERE (?1 IS NULL OR brand_id = ?1)
             ORDER BY created_at DESC LIMIT 400",
        )
        .unwrap();
    let mut list: Vec<Value> = s
        .query_map([brand], reel_row)
        .unwrap()
        .filter_map(Result::ok)
        .collect();

    // Enrich each reel with linked planner post schedule/proof and latest per-post stats.
    for reel in &mut list {
        let reel_id = reel["id"].as_str().unwrap_or("").to_string();
        if let Some(pid) = reel["plannerPostId"].as_str() {
            if let Ok(Some((at, st, via, proof))) = c
                .query_row(
                    "SELECT scheduled_at, status, published_via, proof_url FROM posts WHERE id = ?1",
                    [pid],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, Option<String>>(2)?,
                            r.get::<_, Option<String>>(3)?,
                        ))
                    },
                )
                .optional()
            {
                reel["scheduledAt"] = json!(at);
                reel["postStatus"] = json!(st);
                reel["publishedVia"] = json!(via);
                reel["proofUrl"] = json!(proof);
            }
        }
        let pid_opt = reel["plannerPostId"].as_str().map(String::from);
        if let Some(stats) = crate::planner::latest_stats_for(c, pid_opt.as_deref(), Some(&reel_id)) {
            reel["stats"] = stats;
        }
    }
    list
}

// ---------------------------------------------------------------------------------------------
// Core CRUD helpers (shared between HTTP API and bot tools)

pub fn create_style(c: &Connection, v: &Value) -> Result<Value, String> {
    let brand_in = v["brandId"]
        .as_str()
        .or_else(|| v["brand"].as_str())
        .ok_or("Pick a brand")?;
    let brand = resolve_brand(c, brand_in).ok_or("Brand not found")?;
    let name = clean(v["name"].as_str(), 80).ok_or("Give the style a name")?;
    let description = clean(v["description"].as_str(), 400).unwrap_or_default();
    let rules = if v["rules"].is_object() {
        v["rules"].clone()
    } else {
        json!({})
    };
    let is_default = v["isDefault"].as_bool().unwrap_or(false);
    let id = v["id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .unwrap_or_else(crate::short_id);
    let t = now();
    if is_default {
        let _ = c.execute(
            "UPDATE brand_styles SET is_default = 0 WHERE brand_id = ?1",
            [&brand],
        );
    }
    let exists: bool = c
        .query_row("SELECT 1 FROM brand_styles WHERE id = ?1", [&id], |_| Ok(()))
        .optional()
        .map_err(|e| e.to_string())?
        .is_some();
    if exists {
        c.execute(
            "UPDATE brand_styles SET name = ?1, description = ?2, rules_json = ?3, is_default = ?4, updated_at = ?5 WHERE id = ?6",
            params![name, description, rules.to_string(), if is_default { 1 } else { 0 }, t, id],
        )
        .map_err(|e| e.to_string())?;
    } else {
        c.execute(
            "INSERT INTO brand_styles (id, brand_id, name, description, rules_json, is_default, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![id, brand, name, description, rules.to_string(), if is_default { 1 } else { 0 }, t],
        )
        .map_err(|e| e.to_string())?;
    }
    c.query_row("SELECT * FROM brand_styles WHERE id = ?1", [&id], style_row)
        .map_err(|e| e.to_string())
}

pub fn create_video(c: &Connection, v: &Value) -> Result<Value, String> {
    let brand_in = v["brandId"]
        .as_str()
        .or_else(|| v["brand"].as_str())
        .ok_or("Pick a brand")?;
    let brand = resolve_brand(c, brand_in).ok_or("Brand not found")?;
    let title = clean(v["title"].as_str(), 160).ok_or("Give the video a title")?;
    let kind = match v["kind"].as_str().unwrap_or("long_form") {
        "reel" => "reel",
        "ad" => "ad",
        _ => "long_form",
    };
    let source = clean(
        v["sourceUrlOrPath"]
            .as_str()
            .or_else(|| v["source"].as_str()),
        600,
    )
    .unwrap_or_default();
    let duration_sec = v["durationSec"].as_f64().filter(|d| *d >= 0.0);
    let transcript = v["transcriptText"]
        .as_str()
        .or_else(|| v["transcript"].as_str())
        .unwrap_or("")
        .chars()
        .take(50_000)
        .collect::<String>();
    let style_id = clean(v["styleId"].as_str(), 40);
    let status = v["status"].as_str().filter(|s| matches!(*s, "draft" | "processing" | "ready" | "archived")).unwrap_or("ready");
    let notes = clean(v["notes"].as_str(), 2000).unwrap_or_default();
    let youtube = link(v)?;
    let id = crate::short_id();
    let t = now();
    c.execute(
        "INSERT INTO content_videos (id, brand_id, title, kind, source_url_or_path, duration_sec, transcript_text, style_id, status, notes, youtube_url, bot_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?12, ?13, ?11, ?11)",
        params![id, brand, title, kind, source, duration_sec, transcript, style_id, status, notes, t, youtube, v["botId"].as_str()],
    )
    .map_err(|e| e.to_string())?;
    c.query_row("SELECT * FROM content_videos WHERE id = ?1", [&id], video_row)
        .map_err(|e| e.to_string())
}

/// The YouTube link in `youtubeUrl`: empty, or a real one.
fn link(v: &Value) -> Result<String, String> {
    let url = v["youtubeUrl"].as_str().unwrap_or("").trim();
    if url.is_empty() || crate::studio_media::youtube_id(url).is_some() { Ok(url.into()) } else { Err("That is not a YouTube video link".into()) }
}

pub fn create_idea(c: &Connection, v: &Value) -> Result<Value, String> {
    let brand_in = v["brandId"]
        .as_str()
        .or_else(|| v["brand"].as_str())
        .ok_or("Pick a brand")?;
    let brand = resolve_brand(c, brand_in).ok_or("Brand not found")?;
    let title = clean(v["title"].as_str(), 160).ok_or("Give the idea a title")?;
    let video_id = clean(v["videoId"].as_str(), 40);
    let angle = clean(v["angle"].as_str(), 400).unwrap_or_default();
    let hook_type = clean(v["hookType"].as_str(), 60).unwrap_or_default();
    let hook_text = clean(v["hookText"].as_str(), 400).unwrap_or_default();
    let notes = clean(v["notes"].as_str(), 2000).unwrap_or_default();
    let status = v["status"].as_str().filter(|s| matches!(*s, "idea" | "approved" | "used" | "archived")).unwrap_or("idea");
    let id = crate::short_id();
    let t = now();
    c.execute(
        "INSERT INTO content_ideas (id, brand_id, video_id, title, angle, hook_type, hook_text, notes, status, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        params![id, brand, video_id, title, angle, hook_type, hook_text, notes, status, t],
    )
    .map_err(|e| e.to_string())?;
    c.query_row("SELECT * FROM content_ideas WHERE id = ?1", [&id], idea_row)
        .map_err(|e| e.to_string())
}

pub fn create_reel(c: &Connection, v: &Value) -> Result<Value, String> {
    let brand_in = v["brandId"]
        .as_str()
        .or_else(|| v["brand"].as_str())
        .ok_or("Pick a brand")?;
    let brand = resolve_brand(c, brand_in).ok_or("Brand not found")?;
    let title = clean(v["title"].as_str(), 160).ok_or("Give the reel a title")?;
    let source_video_id = clean(
        v["sourceVideoId"]
            .as_str()
            .or_else(|| v["videoId"].as_str()),
        40,
    );
    let idea_id = clean(v["ideaId"].as_str(), 40);
    let style_id = clean(v["styleId"].as_str(), 40);
    let hook_text = clean(v["hookText"].as_str().or_else(|| v["hook"].as_str()), 400).unwrap_or_default();
    let hook_type = clean(v["hookType"].as_str(), 60).unwrap_or_default();
    let idea_angle = clean(v["ideaAngle"].as_str().or_else(|| v["angle"].as_str()), 400).unwrap_or_default();
    let notes = clean(v["notes"].as_str(), 2000).unwrap_or_default();
    let start_sec = v["startSec"].as_f64().filter(|s| *s >= 0.0);
    let end_sec = v["endSec"].as_f64().filter(|s| *s >= 0.0);
    let duration_sec = v["durationSec"]
        .as_f64()
        .filter(|d| *d >= 0.0)
        .or_else(|| match (start_sec, end_sec) {
            (Some(s), Some(e)) if e > s => Some(e - s),
            _ => None,
        });
    let status = v["status"].as_str().filter(|s| matches!(*s, "planned" | "rendering" | "ready" | "approved" | "scheduled" | "published" | "failed")).unwrap_or("planned");
    let id = crate::short_id();
    let t = now();
    c.execute(
        "INSERT INTO content_reels (id, brand_id, source_video_id, idea_id, style_id, title, hook_text, hook_type, idea_angle, start_sec, end_sec, duration_sec, status, created_at, updated_at, notes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14, ?15)",
        params![id, brand, source_video_id, idea_id, style_id, title, hook_text, hook_type, idea_angle, start_sec, end_sec, duration_sec, status, t, notes],
    )
    .map_err(|e| e.to_string())?;
    c.query_row("SELECT * FROM content_reels WHERE id = ?1", [&id], reel_row)
        .map_err(|e| e.to_string())
}

pub fn enqueue_reel_render(c: &Connection, reel_id: &str, opts: &Value) -> Result<Value, String> {
    let exists: bool = c
        .query_row("SELECT 1 FROM content_reels WHERE id = ?1", [reel_id], |_| Ok(()))
        .optional()
        .map_err(|e| e.to_string())?
        .is_some();
    if !exists {
        return Err("Reel not found".into());
    }
    let mut payload = json!({ "reelId": reel_id });
    if let Some(obj) = opts.as_object() {
        for (k, v) in obj {
            payload[k] = v.clone();
        }
    }
    let job = crate::queue::enqueue(c, "render_reel", &payload, 2, None).map_err(|e| e.to_string())?;
    c.execute(
        "UPDATE content_reels SET status = 'rendering', render_job_id = ?1, updated_at = ?2 WHERE id = ?3",
        params![job.id, now(), reel_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "reelId": reel_id, "job": job }))
}

pub fn schedule_reel_post(c: &Connection, reel_id: &str, by: &str, opts: &Value) -> Result<Value, String> {
    let reel = c
        .query_row("SELECT * FROM content_reels WHERE id = ?1", [reel_id], reel_row)
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or("Reel not found")?;
    let brand_id = reel["brandId"].as_str().unwrap_or("").to_string();
    let title = clean(opts["title"].as_str(), 120)
        .unwrap_or_else(|| reel["title"].as_str().unwrap_or("Reel").to_string());
    let caption = opts["caption"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| reel["hookText"].as_str().unwrap_or("").to_string());
    let media = if let Some(m) = opts["media"].as_array().filter(|a| !a.is_empty()) {
        Value::Array(m.clone())
    } else if let Some(out) = reel["outputPath"].as_str() {
        json!([out])
    } else {
        json!([])
    };
    let mut input = json!({
        "brandId": brand_id,
        "title": title,
        "caption": caption,
        "at": opts["at"],
        "targets": opts["targets"],
        "media": media,
        "status": opts["status"].as_str().unwrap_or(if by == "owner" { "scheduled" } else { "approval" }),
    });
    if input["targets"].is_null() && opts["profiles"].is_array() {
        input["targets"] = opts["profiles"].clone();
    }
    let post = crate::planner::create_post_for(c, by, &input)?;
    let post_id = post["id"].as_str().unwrap_or("").to_string();
    let new_status = if post["status"] == "scheduled" { "scheduled" } else { "approved" };
    c.execute(
        "UPDATE content_reels SET planner_post_id = ?1, status = ?2, updated_at = ?3 WHERE id = ?4",
        params![post_id, new_status, now(), reel_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "reelId": reel_id, "post": post }))
}

// ---------------------------------------------------------------------------------------------
// HTTP Handlers (/api/content/*)

#[derive(Deserialize)]
pub struct BrandQuery {
    brand: Option<String>,
}

pub async fn overview(State(app): State<AppState>, Query(q): Query<BrandQuery>) -> Json<Value> {
    let c = app.db.conn();
    let brand = q.brand.as_deref().and_then(|b| resolve_brand(&c, b));
    let styles = query_styles(&c, brand.as_deref());
    let mut videos = query_videos(&c, brand.as_deref());
    let ideas = query_ideas(&c, brand.as_deref());
    let mut reels = query_reels(&c, brand.as_deref());
    let render_jobs: Vec<Value> = crate::queue::list(&c, None, 20)
        .unwrap_or_default()
        .into_iter()
        .filter(|j| j.kind == "render_reel")
        .map(|j| json!(j))
        .collect();
    drop(c);
    for (area, list) in [("videos", &mut videos), ("reels", &mut reels)] {
        for item in list.iter_mut() {
            crate::studio_media::dress(&app, area, item);
        }
    }
    crate::studio_media::measure(&app);
    let editor = crate::studio_media::editor(&app.db.bots()).map(|b| json!({"id": b.id, "name": b.name}));
    let disk = crate::render::disk_status(&app.cfg.data_dir);
    Json(json!({
        "editor": editor,
        "styles": styles,
        "videos": videos,
        "ideas": ideas,
        "reels": reels,
        "renderJobs": render_jobs,
        "disk": disk,
    }))
}

pub async fn list_styles(State(app): State<AppState>, Query(q): Query<BrandQuery>) -> Json<Value> {
    let c = app.db.conn();
    let brand = q.brand.as_deref().and_then(|b| resolve_brand(&c, b));
    Json(json!({ "styles": query_styles(&c, brand.as_deref()) }))
}

pub async fn add_style(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let row = create_style(&app.db.conn(), &v).map_err(bad)?;
    notify(&app);
    Ok((StatusCode::CREATED, Json(row)))
}

pub async fn update_style(State(app): State<AppState>, UrlPath(id): UrlPath<String>, Json(v): Json<Value>) -> Res {
    let c = app.db.conn();
    let old = c
        .query_row("SELECT * FROM brand_styles WHERE id = ?1", [&id], style_row)
        .optional()
        .map_err(|e| bad(e.to_string()))?
        .ok_or_else(|| bad("Style not found"))?;
    let name = clean(v["name"].as_str(), 80).unwrap_or_else(|| old["name"].as_str().unwrap_or("").into());
    let desc = v["description"]
        .as_str()
        .map(|s| s.trim().chars().take(400).collect::<String>())
        .unwrap_or_else(|| old["description"].as_str().unwrap_or("").into());
    let rules = if v["rules"].is_object() { v["rules"].clone() } else { old["rules"].clone() };
    let is_def = v["isDefault"].as_bool().unwrap_or_else(|| old["isDefault"].as_bool().unwrap_or(false));
    let brand_id = old["brandId"].as_str().unwrap_or("");
    if is_def {
        let _ = c.execute("UPDATE brand_styles SET is_default = 0 WHERE brand_id = ?1", [brand_id]);
    }
    c.execute(
        "UPDATE brand_styles SET name = ?1, description = ?2, rules_json = ?3, is_default = ?4, updated_at = ?5 WHERE id = ?6",
        params![name, desc, rules.to_string(), if is_def { 1 } else { 0 }, now(), id],
    )
    .map_err(|e| bad(e.to_string()))?;
    let updated = c
        .query_row("SELECT * FROM brand_styles WHERE id = ?1", [&id], style_row)
        .map_err(|e| bad(e.to_string()))?;
    drop(c);
    notify(&app);
    Ok(Json(updated))
}

pub async fn delete_style(State(app): State<AppState>, UrlPath(id): UrlPath<String>) -> Res {
    let n = app
        .db
        .conn()
        .execute("DELETE FROM brand_styles WHERE id = ?1", [&id])
        .map_err(|e| bad(e.to_string()))?;
    if n == 0 {
        return Err(bad("Style not found"));
    }
    notify(&app);
    Ok(Json(json!({ "ok": true })))
}

pub async fn list_videos(State(app): State<AppState>, Query(q): Query<BrandQuery>) -> Json<Value> {
    let c = app.db.conn();
    let brand = q.brand.as_deref().and_then(|b| resolve_brand(&c, b));
    Json(json!({ "videos": query_videos(&c, brand.as_deref()) }))
}

pub async fn add_video(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let row = create_video(&app.db.conn(), &v).map_err(bad)?;
    notify(&app);
    Ok((StatusCode::CREATED, Json(row)))
}

pub async fn update_video(State(app): State<AppState>, UrlPath(id): UrlPath<String>, Json(v): Json<Value>) -> Res {
    let c = app.db.conn();
    let old = c
        .query_row("SELECT * FROM content_videos WHERE id = ?1", [&id], video_row)
        .optional()
        .map_err(|e| bad(e.to_string()))?
        .ok_or_else(|| bad("Video not found"))?;
    let title = clean(v["title"].as_str(), 160).unwrap_or_else(|| old["title"].as_str().unwrap_or("").into());
    let kind = v["kind"].as_str().filter(|k| matches!(*k, "long_form" | "reel" | "ad")).unwrap_or_else(|| old["kind"].as_str().unwrap_or("long_form"));
    let src = v["sourceUrlOrPath"].as_str().map(|s| s.trim().chars().take(600).collect::<String>()).unwrap_or_else(|| old["sourceUrlOrPath"].as_str().unwrap_or("").into());
    let dur = v["durationSec"].as_f64().or_else(|| old["durationSec"].as_f64());
    let transcript = v["transcriptText"].as_str().map(|s| s.chars().take(50_000).collect::<String>()).unwrap_or_else(|| old["transcriptText"].as_str().unwrap_or("").into());
    let style_id = if v.get("styleId").is_some() { clean(v["styleId"].as_str(), 40) } else { old["styleId"].as_str().map(String::from) };
    let status = v["status"].as_str().filter(|s| matches!(*s, "draft" | "processing" | "ready" | "archived")).unwrap_or_else(|| old["status"].as_str().unwrap_or("ready"));
    let notes = v["notes"].as_str().map(|s| s.trim().chars().take(2000).collect::<String>()).unwrap_or_else(|| old["notes"].as_str().unwrap_or("").into());
    let youtube = if v["youtubeUrl"].is_string() { link(&v).map_err(bad)? } else { old["youtubeUrl"].as_str().unwrap_or("").into() };
    // A different file is measured again.
    let same = src == old["sourceUrlOrPath"].as_str().unwrap_or("");
    c.execute(
        "UPDATE content_videos SET title = ?1, kind = ?2, source_url_or_path = ?3, duration_sec = ?4, transcript_text = ?5, style_id = ?6, status = ?7, notes = ?8, updated_at = ?9, youtube_url = ?11,
         width = CASE WHEN ?12 THEN width END, height = CASE WHEN ?12 THEN height END WHERE id = ?10",
        params![title, kind, src, dur, transcript, style_id, status, notes, now(), id, youtube, same],
    )
    .map_err(|e| bad(e.to_string()))?;
    let updated = c.query_row("SELECT * FROM content_videos WHERE id = ?1", [&id], video_row).map_err(|e| bad(e.to_string()))?;
    drop(c);
    notify(&app);
    Ok(Json(updated))
}

pub async fn delete_video(State(app): State<AppState>, UrlPath(id): UrlPath<String>) -> Res {
    let n = app.db.conn().execute("DELETE FROM content_videos WHERE id = ?1", [&id]).map_err(|e| bad(e.to_string()))?;
    if n == 0 {
        return Err(bad("Video not found"));
    }
    notify(&app);
    Ok(Json(json!({ "ok": true })))
}

pub async fn list_ideas(State(app): State<AppState>, Query(q): Query<BrandQuery>) -> Json<Value> {
    let c = app.db.conn();
    let brand = q.brand.as_deref().and_then(|b| resolve_brand(&c, b));
    Json(json!({ "ideas": query_ideas(&c, brand.as_deref()) }))
}

pub async fn add_idea(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let row = create_idea(&app.db.conn(), &v).map_err(bad)?;
    notify(&app);
    Ok((StatusCode::CREATED, Json(row)))
}

pub async fn update_idea(State(app): State<AppState>, UrlPath(id): UrlPath<String>, Json(v): Json<Value>) -> Res {
    let c = app.db.conn();
    let old = c
        .query_row("SELECT * FROM content_ideas WHERE id = ?1", [&id], idea_row)
        .optional()
        .map_err(|e| bad(e.to_string()))?
        .ok_or_else(|| bad("Idea not found"))?;
    let title = clean(v["title"].as_str(), 160).unwrap_or_else(|| old["title"].as_str().unwrap_or("").into());
    let angle = v["angle"].as_str().map(|s| s.trim().chars().take(400).collect::<String>()).unwrap_or_else(|| old["angle"].as_str().unwrap_or("").into());
    let hook_type = v["hookType"].as_str().map(|s| s.trim().chars().take(60).collect::<String>()).unwrap_or_else(|| old["hookType"].as_str().unwrap_or("").into());
    let hook_text = v["hookText"].as_str().map(|s| s.trim().chars().take(400).collect::<String>()).unwrap_or_else(|| old["hookText"].as_str().unwrap_or("").into());
    let notes = v["notes"].as_str().map(|s| s.trim().chars().take(2000).collect::<String>()).unwrap_or_else(|| old["notes"].as_str().unwrap_or("").into());
    let status = v["status"].as_str().filter(|s| matches!(*s, "idea" | "approved" | "used" | "archived")).unwrap_or_else(|| old["status"].as_str().unwrap_or("idea"));
    c.execute(
        "UPDATE content_ideas SET title = ?1, angle = ?2, hook_type = ?3, hook_text = ?4, notes = ?5, status = ?6, updated_at = ?7 WHERE id = ?8",
        params![title, angle, hook_type, hook_text, notes, status, now(), id],
    )
    .map_err(|e| bad(e.to_string()))?;
    let updated = c.query_row("SELECT * FROM content_ideas WHERE id = ?1", [&id], idea_row).map_err(|e| bad(e.to_string()))?;
    drop(c);
    notify(&app);
    Ok(Json(updated))
}

pub async fn delete_idea(State(app): State<AppState>, UrlPath(id): UrlPath<String>) -> Res {
    let n = app.db.conn().execute("DELETE FROM content_ideas WHERE id = ?1", [&id]).map_err(|e| bad(e.to_string()))?;
    if n == 0 {
        return Err(bad("Idea not found"));
    }
    notify(&app);
    Ok(Json(json!({ "ok": true })))
}

pub async fn list_reels(State(app): State<AppState>, Query(q): Query<BrandQuery>) -> Json<Value> {
    let c = app.db.conn();
    let brand = q.brand.as_deref().and_then(|b| resolve_brand(&c, b));
    Json(json!({ "reels": query_reels(&c, brand.as_deref()) }))
}

pub async fn add_reel(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let mut row = create_reel(&app.db.conn(), &v).map_err(bad)?;
    if v["make"] == true {
        row["editor"] = start_short(&app, row["id"].as_str().unwrap_or("")).await.map_err(bad)?;
    }
    notify(&app);
    Ok((StatusCode::CREATED, Json(row)))
}

/// Hands a short to the bot that edits videos, as the owner's message to it.
async fn start_short(app: &AppState, id: &str) -> Result<Value, String> {
    let (text, bot) = {
        let c = app.db.conn();
        let reel = c.query_row("SELECT * FROM content_reels WHERE id = ?1", [id], reel_row).optional().map_err(|e| e.to_string())?.ok_or("Short not found")?;
        let video = reel["sourceVideoId"].as_str().and_then(|v| c.query_row("SELECT * FROM content_videos WHERE id = ?1", [v], video_row).optional().ok().flatten());
        let style: Option<String> = c
            .query_row(
                "SELECT name FROM brand_styles WHERE id = ?1 OR (?1 IS NULL AND brand_id = ?2 AND is_default = 1) LIMIT 1",
                params![reel["styleId"].as_str(), reel["brandId"].as_str()],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        drop(c);
        let bots = app.db.bots();
        let bot = crate::studio_media::editor(&bots).cloned().ok_or("Add a bot first")?;
        (crate::studio_media::order(&reel, video.as_ref(), style.as_deref()), bot)
    };
    app.db.conn().execute("UPDATE content_reels SET bot_id = ?1, updated_at = ?2 WHERE id = ?3", params![bot.id, now(), id]).map_err(|e| e.to_string())?;
    app.submit_prompt(&bot.id, &text).await;
    Ok(json!({"id": bot.id, "name": bot.name}))
}

/// `POST /api/content/reels/{id}/make`: the same order again, for a short that was only planned.
pub async fn make_reel(State(app): State<AppState>, UrlPath(id): UrlPath<String>) -> Res {
    let editor = start_short(&app, &id).await.map_err(bad)?;
    notify(&app);
    Ok(Json(json!({ "ok": true, "editor": editor })))
}

pub async fn update_reel(State(app): State<AppState>, UrlPath(id): UrlPath<String>, Json(v): Json<Value>) -> Res {
    let c = app.db.conn();
    let old = c
        .query_row("SELECT * FROM content_reels WHERE id = ?1", [&id], reel_row)
        .optional()
        .map_err(|e| bad(e.to_string()))?
        .ok_or_else(|| bad("Reel not found"))?;
    let title = clean(v["title"].as_str(), 160).unwrap_or_else(|| old["title"].as_str().unwrap_or("").into());
    let hook_text = v["hookText"].as_str().map(|s| s.trim().chars().take(400).collect::<String>()).unwrap_or_else(|| old["hookText"].as_str().unwrap_or("").into());
    let hook_type = v["hookType"].as_str().map(|s| s.trim().chars().take(60).collect::<String>()).unwrap_or_else(|| old["hookType"].as_str().unwrap_or("").into());
    let idea_angle = v["ideaAngle"].as_str().map(|s| s.trim().chars().take(400).collect::<String>()).unwrap_or_else(|| old["ideaAngle"].as_str().unwrap_or("").into());
    let style_id = if v.get("styleId").is_some() { clean(v["styleId"].as_str(), 40) } else { old["styleId"].as_str().map(String::from) };
    let start_sec = v["startSec"].as_f64().or_else(|| old["startSec"].as_f64());
    let end_sec = v["endSec"].as_f64().or_else(|| old["endSec"].as_f64());
    let status = v["status"].as_str().filter(|s| matches!(*s, "planned" | "rendering" | "ready" | "approved" | "scheduled" | "published" | "failed")).unwrap_or_else(|| old["status"].as_str().unwrap_or("planned"));
    let long = |k: &str, max: usize| v[k].as_str().map(|s| s.trim().chars().take(max).collect::<String>()).unwrap_or_else(|| old[k].as_str().unwrap_or("").into());
    let (script, notes) = (long("script", 20_000), long("notes", 2000));
    let youtube = if v["youtubeUrl"].is_string() { link(&v).map_err(bad)? } else { old["youtubeUrl"].as_str().unwrap_or("").into() };
    let video = if v.get("sourceVideoId").is_some() { clean(v["sourceVideoId"].as_str(), 40) } else { old["sourceVideoId"].as_str().map(String::from) };
    c.execute(
        "UPDATE content_reels SET title = ?1, hook_text = ?2, hook_type = ?3, idea_angle = ?4, style_id = ?5, start_sec = ?6, end_sec = ?7, status = ?8, updated_at = ?9, script = ?11, notes = ?12, youtube_url = ?13, source_video_id = ?14 WHERE id = ?10",
        params![title, hook_text, hook_type, idea_angle, style_id, start_sec, end_sec, status, now(), id, script, notes, youtube, video],
    )
    .map_err(|e| bad(e.to_string()))?;
    let updated = c.query_row("SELECT * FROM content_reels WHERE id = ?1", [&id], reel_row).map_err(|e| bad(e.to_string()))?;
    drop(c);
    notify(&app);
    Ok(Json(updated))
}

pub async fn delete_reel(State(app): State<AppState>, UrlPath(id): UrlPath<String>) -> Res {
    let n = app.db.conn().execute("DELETE FROM content_reels WHERE id = ?1", [&id]).map_err(|e| bad(e.to_string()))?;
    if n == 0 {
        return Err(bad("Reel not found"));
    }
    notify(&app);
    Ok(Json(json!({ "ok": true })))
}

pub async fn render_reel(State(app): State<AppState>, UrlPath(id): UrlPath<String>, body: Option<Json<Value>>) -> Res {
    let opts = body.map(|Json(v)| v).unwrap_or_else(|| json!({}));
    let out = enqueue_reel_render(&app.db.conn(), &id, &opts).map_err(bad)?;
    notify(&app);
    app.send(json!({ "type": "workspace", "area": "jobs" }));
    Ok(Json(out))
}

pub async fn schedule_reel(State(app): State<AppState>, UrlPath(id): UrlPath<String>, Json(v): Json<Value>) -> Res {
    let out = schedule_reel_post(&app.db.conn(), &id, "owner", &v).map_err(bad)?;
    notify(&app);
    app.send(json!({ "type": "workspace", "area": "planner" }));
    Ok(Json(out))
}

pub async fn cleanup_reels(State(app): State<AppState>, Json(v): Json<Value>) -> Res {
    let days = v["retentionDays"].as_i64().unwrap_or(crate::render::DEFAULT_RETENTION_DAYS);
    let dry_run = v["dryRun"].as_bool().unwrap_or(true);
    let out = crate::render::cleanup_published_reels(&app.db.conn(), &app.cfg.data_dir, days, dry_run).map_err(bad)?;
    if !dry_run {
        notify(&app);
    }
    Ok(Json(out))
}

pub async fn media_file(
    State(app): State<AppState>,
    UrlPath((kind, file)): UrlPath<(String, String)>,
    headers: axum::http::HeaderMap,
) -> Response {
    let safe = !file.is_empty()
        && file.len() <= 80
        && file.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !file.contains("..");
    if !safe {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ct = match kind.as_str() {
        "video" if file.ends_with(".mp4") => "video/mp4",
        "thumb" if file.ends_with(".jpg") => "image/jpeg",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let path = app.cfg.data_dir.join("media").join("reels").join(&file);
    if let Ok(f) = tokio::fs::File::open(&path).await
        && let Ok(meta) = f.metadata().await
    {
        crate::storage::touch_accessed(&app.db.conn(), &crate::storage::studio_key("reels", &file));
        return crate::files::serve_stream(f, meta.len(), ct, headers);
    }
    let remote_obj = crate::storage::get_object(&app.db.conn(), &crate::storage::studio_key("reels", &file));
    if let Some(obj) = remote_obj
        && let Ok(resp) = crate::storage::serve_remote(&app, &obj, &file, true, headers).await
    {
        return resp;
    }
    StatusCode::NOT_FOUND.into_response()
}

// ---------------------------------------------------------------------------------------------
// Bot tools (AI-first Content Studio + Phase 2 proof & stats)

pub fn tools() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "content_overview",
                "description": "List Content Studio videos, ideas, reels and brand styles (optionally filtered by brand name or id).",
                "parameters": {
                    "type": "object",
                    "properties": { "brand": { "type": "string" } },
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_update_video",
                "description": "Update an existing Content Studio video (title, status, script, transcript, youtubeUrl, notes, sourceUrlOrPath: its finished file, /outputs/...).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "title": { "type": "string" },
                        "status": { "type": "string" },
                        "script": { "type": "string" },
                        "transcript": { "type": "string" },
                        "youtubeUrl": { "type": "string" },
                        "sourceUrlOrPath": { "type": "string" },
                        "notes": { "type": "string" }
                    },
                    "required": ["id"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_delete_video",
                "description": "Delete a Content Studio video by id.",
                "parameters": {
                    "type": "object",
                    "properties": { "id": { "type": "string" } },
                    "required": ["id"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_update_idea",
                "description": "Update an existing Content Studio idea/hook (title, hookText, hookType, angle, status, notes).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "title": { "type": "string" },
                        "hookText": { "type": "string" },
                        "hookType": { "type": "string" },
                        "angle": { "type": "string" },
                        "status": { "type": "string" },
                        "notes": { "type": "string" }
                    },
                    "required": ["id"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_delete_idea",
                "description": "Delete a Content Studio idea by id.",
                "parameters": {
                    "type": "object",
                    "properties": { "id": { "type": "string" } },
                    "required": ["id"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_update_reel",
                "description": "Update a Content Studio short: save its script, and once the short is made give its finished file (output: /outputs/... mp4) so it plays under its video and is marked ready. Also its title, hook, status, YouTube link, or the long video it belongs to (videoId).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "title": { "type": "string" },
                        "hookText": { "type": "string" },
                        "script": { "type": "string" },
                        "output": { "type": "string", "description": "The finished video file, /outputs/... or /workspace/..." },
                        "status": { "type": "string", "enum": ["planned", "rendering", "ready", "approved", "published", "failed"] },
                        "youtubeUrl": { "type": "string" },
                        "videoId": { "type": "string" },
                        "notes": { "type": "string" }
                    },
                    "required": ["id"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_delete_reel",
                "description": "Delete a Content Studio reel by id.",
                "parameters": {
                    "type": "object",
                    "properties": { "id": { "type": "string" } },
                    "required": ["id"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_delete_style",
                "description": "Delete a brand editing style by id.",
                "parameters": {
                    "type": "object",
                    "properties": { "id": { "type": "string" } },
                    "required": ["id"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_list_styles",
                "description": "List saved brand editing styles (music mood, captions, pacing, voice, end card, custom rules). Pass optional brand name or id.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "brand": { "type": "string", "description": "Optional brand name or id." }
                    },
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_save_style",
                "description": "Create or update a brand editing style. Music and SFX must come from the library; voice from ElevenLabs.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Optional existing style id to update." },
                        "brand": { "type": "string", "description": "Brand name or id." },
                        "name": { "type": "string" },
                        "description": { "type": "string" },
                        "isDefault": { "type": "boolean" },
                        "rules": { "type": "object", "description": "Structured rules: musicMood, captionsStyle, pacing, voice, endCard, platformNotes, customRules." }
                    },
                    "required": ["brand", "name"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_create_video",
                "description": "Register a long-form source video, standalone reel, or ad video in Content Studio. Then call voice_transcribe with its file and videoId so its transcript has the time of every word.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "brand": { "type": "string" },
                        "title": { "type": "string" },
                        "kind": { "type": "string", "enum": ["long_form", "reel", "ad"] },
                        "sourceUrlOrPath": { "type": "string" },
                        "durationSec": { "type": "number" },
                        "transcriptText": { "type": "string" },
                        "styleId": { "type": "string" },
                        "notes": { "type": "string" }
                    },
                    "required": ["brand", "title"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_create_idea",
                "description": "Save a content idea & hook for a brand (optionally linked to a source video).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "brand": { "type": "string" },
                        "videoId": { "type": "string" },
                        "title": { "type": "string" },
                        "angle": { "type": "string" },
                        "hookType": { "type": "string" },
                        "hookText": { "type": "string" },
                        "notes": { "type": "string" },
                        "status": { "type": "string", "enum": ["idea", "approved", "used", "archived"] }
                    },
                    "required": ["brand", "title"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_plan_reels",
                "description": "Plan multiple reels linked to a long-form video with hooks, idea angles, timestamps, and brand styles. Take startSec and endSec from voice_timings sentences (videoId) so each reel starts and ends on a full sentence. Returns a ready zev-card summary you can show the owner in chat.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "brand": { "type": "string" },
                        "videoId": { "type": "string", "description": "Source long-form video id." },
                        "styleId": { "type": "string", "description": "Default style id for the batch." },
                        "reels": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "title": { "type": "string" },
                                    "hookText": { "type": "string" },
                                    "hookType": { "type": "string" },
                                    "ideaAngle": { "type": "string" },
                                    "styleId": { "type": "string" },
                                    "startSec": { "type": "number" },
                                    "endSec": { "type": "number" }
                                },
                                "required": ["title"],
                                "additionalProperties": false
                            }
                        }
                    },
                    "required": ["brand", "reels"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_render_reel",
                "description": "Queue a reel for rendering on the VPS render queue (1 at a time, CPU/RAM capped, 8 GB disk guard).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "reelId": { "type": "string" },
                        "burnHook": { "type": "boolean" },
                        "overlayText": { "type": "string" },
                        "audioTrack": { "type": "string" },
                        "audioVolume": { "type": "number" },
                        "burnCaptions": { "type": "boolean", "description": "Burn word-timed captions from the source video's voice timings (voice_transcribe with videoId). Cuts always snap to word edges when timings exist." }
                    },
                    "required": ["reelId"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "content_schedule_reel",
                "description": "Create a planner post linked to a reel. Bot-scheduled posts wait for the owner's approval.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "reelId": { "type": "string" },
                        "profiles": { "type": "array", "items": { "type": "string" } },
                        "at": { "type": "string", "description": "YYYY-MM-DD HH:MM local time." },
                        "caption": { "type": "string" },
                        "title": { "type": "string" }
                    },
                    "required": ["reelId", "profiles", "at"],
                    "additionalProperties": false
                }
            }
        }),
    ]
}

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "content_overview"
            | "content_list_styles"
            | "content_save_style"
            | "content_delete_style"
            | "content_create_video"
            | "content_update_video"
            | "content_delete_video"
            | "content_create_idea"
            | "content_update_idea"
            | "content_delete_idea"
            | "content_plan_reels"
            | "content_delete_reel"
            | "content_update_reel"
            | "content_render_reel"
            | "content_schedule_reel"
    )
}

pub async fn run(app: &AppState, bot: &Bot, name: &str, v: &Value) -> Result<Value, String> {
    // The file a bot gives must be there, in its own /outputs or the workspace.
    let given = if name == "content_update_reel" { "output" } else { "sourceUrlOrPath" };
    if let Some(path) = v[given].as_str().map(str::trim).filter(|p| p.starts_with('/'))
        && matches!(name, "content_update_reel" | "content_update_video")
        && crate::studio_media::file(app, path, Some(&bot.id)).is_none()
        && crate::studio_media::remote_object(app, path, Some(&bot.id)).is_none()
    {
        return Err(format!("There is no video at {path}. Give the finished file's full path, /outputs/... or /workspace/..., ending in .mp4, .webm or .mov."));
    }
    let out = {
        let c = app.db.conn();
        match name {
            "content_overview" => {
                let brand = v["brand"].as_str().and_then(|b| resolve_brand(&c, b));
                Ok(json!({
                    "styles": query_styles(&c, brand.as_deref()),
                    "videos": query_videos(&c, brand.as_deref()),
                    "ideas": query_ideas(&c, brand.as_deref()),
                    "reels": query_reels(&c, brand.as_deref()),
                }))
            }
            "content_list_styles" => {
                let brand = v["brand"].as_str().and_then(|b| resolve_brand(&c, b));
                Ok(json!({ "styles": query_styles(&c, brand.as_deref()) }))
            }
            "content_save_style" => create_style(&c, v),
            "content_delete_style" => {
                let id = v["id"].as_str().ok_or("Give style id")?;
                let n = c.execute("DELETE FROM brand_styles WHERE id=?1", params![id]).map_err(|_| "Could not delete style")?;
                if n == 0 {
                    return Err("Style not found".into());
                }
                Ok(json!({ "ok": true, "deleted": id }))
            }
            "content_create_video" => {
                let mut v = v.clone();
                v["botId"] = json!(bot.id);
                create_video(&c, &v)
            }
            "content_update_video" => {
                let id = v["id"].as_str().ok_or("Give video id")?;
                let mut sets = Vec::new();
                link(v)?;
                if let Some(path) = clean(v["sourceUrlOrPath"].as_str(), 600) {
                    c.execute("UPDATE content_videos SET source_url_or_path = ?1, bot_id = ?2, width = NULL, height = NULL, updated_at = ?3 WHERE id = ?4", params![path, bot.id, now(), id]).map_err(|_| "Could not update video")?;
                    sets.push("sourceUrlOrPath");
                }
                for (k, col) in [("title","title"),("status","status"),("script","script"),("transcript","transcript_text"),("youtubeUrl","youtube_url"),("notes","notes")] {
                    if let Some(val) = v[k].as_str() {
                        c.execute(&format!("UPDATE content_videos SET {col}=?1, updated_at=?2 WHERE id=?3"), params![val.trim(), chrono::Utc::now().timestamp_millis(), id]).map_err(|_| "Could not update video")?;
                        sets.push(k);
                    }
                }
                Ok(json!({ "ok": true, "id": id, "updated": sets }))
            }
            "content_delete_video" => {
                let id = v["id"].as_str().ok_or("Give video id")?;
                c.execute("DELETE FROM content_videos WHERE id=?1", params![id]).map_err(|_| "Could not delete video")?;
                Ok(json!({ "ok": true, "deleted": id }))
            }
            "content_create_idea" => create_idea(&c, v),
            "content_update_idea" => {
                let id = v["id"].as_str().ok_or("Give idea id")?;
                let mut sets = Vec::new();
                for (k, col) in [("title","title"),("hookText","hook_text"),("hookType","hook_type"),("angle","angle"),("status","status"),("notes","notes")] {
                    if let Some(val) = v[k].as_str() {
                        c.execute(&format!("UPDATE content_ideas SET {col}=?1 WHERE id=?2"), params![val.trim(), id]).map_err(|_| "Could not update idea")?;
                        sets.push(k);
                    }
                }
                Ok(json!({ "ok": true, "id": id, "updated": sets }))
            }
            "content_delete_idea" => {
                let id = v["id"].as_str().ok_or("Give idea id")?;
                c.execute("DELETE FROM content_ideas WHERE id=?1", params![id]).map_err(|_| "Could not delete idea")?;
                Ok(json!({ "ok": true, "deleted": id }))
            }
            "content_update_reel" => {
                let id = v["id"].as_str().ok_or("Give the short's id")?;
                let known: bool = c.query_row("SELECT 1 FROM content_reels WHERE id = ?1", [id], |_| Ok(())).optional().map_err(|e| e.to_string())?.is_some();
                if !known {
                    return Err("Short not found".into());
                }
                link(v)?;
                if v["status"].as_str().is_some_and(|s| !matches!(s, "planned" | "rendering" | "ready" | "approved" | "published" | "failed")) {
                    return Err("Unknown status".into());
                }
                let mut sets = Vec::new();
                if let Some(path) = clean(v["output"].as_str(), 600) {
                    if !path.starts_with("/outputs/") && !path.starts_with("/workspace/") {
                        return Err("Give output as the full path, /outputs/... or /workspace/...".into());
                    }
                    c.execute(
                        "UPDATE content_reels SET output_path = ?1, bot_id = ?2, status = CASE WHEN status IN ('planned', 'rendering', 'failed') THEN 'ready' ELSE status END, updated_at = ?3 WHERE id = ?4",
                        params![path, bot.id, now(), id],
                    )
                    .map_err(|_| "Could not update the short")?;
                    sets.push("output");
                }
                for (k, col, max) in [("title", "title", 160), ("hookText", "hook_text", 400), ("script", "script", 20_000), ("status", "status", 20), ("youtubeUrl", "youtube_url", 300), ("videoId", "source_video_id", 40), ("notes", "notes", 2000)] {
                    if let Some(val) = clean(v[k].as_str(), max) {
                        c.execute(&format!("UPDATE content_reels SET {col} = ?1, updated_at = ?2 WHERE id = ?3"), params![val, now(), id]).map_err(|_| "Could not update the short")?;
                        sets.push(k);
                    }
                }
                Ok(json!({ "ok": true, "id": id, "updated": sets }))
            }
            "content_delete_reel" => {
                let id = v["id"].as_str().ok_or("Give reel id")?;
                c.execute("DELETE FROM content_reels WHERE id=?1", params![id]).map_err(|_| "Could not delete reel")?;
                Ok(json!({ "ok": true, "deleted": id }))
            }
            "content_plan_reels" => {
                let brand_in = v["brand"].as_str().ok_or("Give brand name or id")?;
                let brand_id = resolve_brand(&c, brand_in).ok_or("Brand not found")?;
                let video_id = clean(v["videoId"].as_str(), 40);
                let default_style = clean(v["styleId"].as_str(), 40);
                let items = v["reels"].as_array().ok_or("Provide reels array")?;
                if items.is_empty() {
                    return Err("Provide at least one reel".into());
                }
                let mut created = Vec::new();
                let mut rows = Vec::new();
                for item in items.iter().take(20) {
                    let mut rec = item.clone();
                    rec["brandId"] = json!(brand_id);
                    if let Some(vid) = &video_id {
                        rec["sourceVideoId"] = json!(vid);
                    }
                    if rec["styleId"].is_null() {
                        if let Some(sid) = &default_style {
                            rec["styleId"] = json!(sid);
                        }
                    }
                    let reel = create_reel(&c, &rec)?;
                    rows.push(json!({
                        "title": reel["title"],
                        "detail": reel["hookText"].as_str().filter(|h| !h.is_empty()).unwrap_or(reel["ideaAngle"].as_str().unwrap_or("Planned")),
                        "meta": reel["hookType"].as_str().filter(|h| !h.is_empty()).unwrap_or("Reel")
                    }));
                    created.push(reel);
                }
                let card = json!({
                    "title": format!("{} reels planned", created.len()),
                    "subtitle": format!("Linked to {}", video_id.as_deref().unwrap_or("brand content")),
                    "tag": "Content",
                    "items": rows,
                    "actions": [
                        { "label": "Render all", "primary": true, "reply": "Render all planned reels for this video" },
                        { "label": "Adjust hooks", "fill": true, "reply": "Change the hook on reel 1 to: " }
                    ]
                });
                Ok(json!({
                    "reels": created,
                    "zevCard": format!("```zev-card\n{}\n```", card),
                }))
            }
            "content_render_reel" => {
                let reel_id = v["reelId"].as_str().ok_or("Give reelId")?;
                enqueue_reel_render(&c, reel_id, v)
            }
            "content_schedule_reel" => {
                let reel_id = v["reelId"].as_str().ok_or("Give reelId")?;
                let at_str = v["at"].as_str().ok_or("Give at as YYYY-MM-DD HH:MM")?;
                let at = crate::planner::parse_local_ms(at_str).ok_or("Give at as YYYY-MM-DD HH:MM")?;
                let mut opts = v.clone();
                opts["at"] = json!(at);
                schedule_reel_post(&c, reel_id, &bot.id, &opts)
            }
            _ => Err(format!("Unknown studio tool {name}")),
        }
    }?;
    if name != "content_list_styles" {
        notify(app);
        if name == "content_render_reel" {
            app.send(json!({ "type": "workspace", "area": "jobs" }));
        } else if name == "content_schedule_reel" {
            app.send(json!({ "type": "workspace", "area": "planner" }));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .unwrap();
        crate::planner::init(&c).unwrap();
        crate::queue::init(&c).unwrap();
        init(&c).unwrap();
        c
    }

    #[test]
    fn a_new_brand_starts_with_editable_styles() {
        let c = mem_db();
        let brand: String = c.query_row("SELECT id FROM brands LIMIT 1", [], |r| r.get(0)).unwrap();
        let before = query_styles(&c, None).len();
        starter_styles(&c, &brand).unwrap();
        assert_eq!(query_styles(&c, None).len(), before + 3);
    }

    #[test]
    fn crud_for_styles_videos_ideas_and_reels() {
        let c = mem_db();
        let style = create_style(&c, &json!({
            "brand": "Acme",
            "name": "Founder Story",
            "description": "Direct to camera",
            "rules": { "pacing": "Medium" },
            "isDefault": true
        }))
        .unwrap();
        let video = create_video(&c, &json!({
            "brand": "Acme",
            "title": "Store Launch Walkthrough",
            "kind": "long_form",
            "sourceUrlOrPath": "videos/walkthrough.mp4",
            "durationSec": 420.0,
            "styleId": style["id"]
        }))
        .unwrap();
        let idea = create_idea(&c, &json!({
            "brand": "Acme",
            "videoId": video["id"],
            "title": "5-minute store setup",
            "angle": "Speed vs agencies",
            "hookType": "POV",
            "hookText": "POV: Saamne wali dukaan online chali gayi"
        }))
        .unwrap();
        let reel = create_reel(&c, &json!({
            "brand": "Acme",
            "sourceVideoId": video["id"],
            "ideaId": idea["id"],
            "styleId": style["id"],
            "title": "Reel 1 — Fast Launch",
            "hookText": "POV: Saamne wali dukaan online chali gayi",
            "hookType": "POV",
            "ideaAngle": "Speed vs agencies",
            "startSec": 10.0,
            "endSec": 38.0
        }))
        .unwrap();
        assert_eq!(reel["durationSec"].as_f64(), Some(28.0));
        assert_eq!(reel["status"], "planned");

        let queued = enqueue_reel_render(&c, reel["id"].as_str().unwrap(), &json!({"burnHook": true})).unwrap();
        assert_eq!(queued["job"]["kind"], "render_reel");
    }

    #[tokio::test]
    async fn media_file_supports_http_range_206_streaming() {
        let dir = std::env::temp_dir().join(format!("zev-studio-range-{}", crate::short_id()));
        let reels_dir = dir.join("media").join("reels");
        std::fs::create_dir_all(&reels_dir).unwrap();
        let payload: Vec<u8> = (0u8..64).collect();
        std::fs::write(reels_dir.join("sample.mp4"), &payload).unwrap();

        let app = crate::ai::tests::app(&dir);
        let mut headers = axum::http::HeaderMap::new();
        use axum::http::header;
        headers.insert(header::RANGE, axum::http::HeaderValue::from_static("bytes=0-15"));
        let resp = media_file(
            State(app),
            UrlPath(("video".into(), "sample.mp4".into())),
            headers,
        )
        .await;
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(resp.headers().get(header::ACCEPT_RANGES).unwrap(), "bytes");
        assert_eq!(resp.headers().get(header::CONTENT_RANGE).unwrap(), "bytes 0-15/64");
        assert_eq!(resp.headers().get(header::CONTENT_LENGTH).unwrap(), "16");
        let bytes = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(&bytes[..], &payload[0..16]);

        let _ = std::fs::remove_dir_all(dir);
    }
}
