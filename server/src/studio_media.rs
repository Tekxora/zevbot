//! The Content Studio's pictures and players: each video and short plays from the file its bot
//! made, wherever that is (a bot's /outputs, the workspace or a finished render), and a YouTube
//! video shows YouTube's own still. Also the owner's order for a new short: it goes to the bot
//! that edits videos, as a message, so the work starts by itself.
use crate::{Res, db::Bot, files, not_found, runner::App};
use axum::{extract::{Path as UrlPath, State}, http::HeaderMap, response::Response};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const VIDEO: [&str; 5] = ["mp4", "webm", "mov", "m4v", "mkv"];

/// The video file a studio path names, when there is one the owner may see. `bot` is looked in
/// first: /outputs is a folder of each bot's own.
pub fn file(app: &App, source: &str, bot: Option<&str>) -> Option<PathBuf> {
    let source = source.trim();
    let ext = source.rsplit('.').next()?.to_ascii_lowercase();
    if !VIDEO.contains(&ext.as_str()) || source.split('/').any(|part| part == ".." || part.starts_with('.')) {
        return None;
    }
    let real = |p: PathBuf| std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()).then_some(p);
    if let Some(rest) = source.strip_prefix("media/reels/") {
        return (!rest.contains('/')).then(|| app.cfg.data_dir.join(source)).and_then(real);
    }
    if let Some(rest) = source.strip_prefix("/workspace/") {
        return crate::broker_files::resolve_named(app, "", rest, false).ok().and_then(real);
    }
    let rest = source.strip_prefix("/outputs/")?;
    let others = app.db.bots();
    bot.into_iter()
        .chain(others.iter().map(|b| b.id.as_str()))
        .find_map(|id| crate::broker_files::resolve_named(app, id, rest, true).ok().and_then(real))
}

/// The id in a YouTube link.
pub fn youtube_id(url: &str) -> Option<&str> {
    let rest = url.trim().strip_prefix("https://")?;
    let rest = rest.strip_prefix("www.").or_else(|| rest.strip_prefix("m.")).unwrap_or(rest);
    let id = rest
        .strip_prefix("youtu.be/")
        .or_else(|| rest.strip_prefix("youtube.com/shorts/"))
        .or_else(|| rest.strip_prefix("youtube.com/embed/"))
        .or_else(|| rest.strip_prefix("youtube.com/watch?").and_then(|q| q.split('&').find_map(|p| p.strip_prefix("v="))))?;
    let id = id.split(['?', '&', '/', '#']).next()?;
    (id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then_some(id)
}

/// Adds what the page needs to show a video or a short: its picture, its player, its link.
/// `area` is `videos` or `reels`.
pub fn dress(app: &App, area: &str, item: &mut Value) {
    let source = item[if area == "videos" { "sourceUrlOrPath" } else { "outputPath" }].as_str().unwrap_or("").to_string();
    let link = [item["youtubeUrl"].as_str().unwrap_or(""), source.as_str()].into_iter().find(|u| u.starts_with("https://")).map(String::from);
    let there = file(app, &source, item["botId"].as_str()).is_some() || remote_object(app, &source, item["botId"].as_str()).is_some();
    let base = format!("/api/content/{area}/{}", item["id"].as_str().unwrap_or(""));
    // Changes with the file, so a browser never keeps an old picture.
    let version = item["updatedAt"].as_i64().unwrap_or(0);
    item["playUrl"] = if there { json!(format!("{base}/play")) } else { Value::Null };
    item["posterUrl"] = if there || link.as_deref().and_then(youtube_id).is_some() { json!(format!("{base}/poster?v={version}")) } else { Value::Null };
    item["openUrl"] = json!(link);
}

fn row(app: &App, area: &str, id: &str) -> Res<(String, Option<String>, String)> {
    let sql = match area {
        "videos" => "SELECT source_url_or_path, bot_id, youtube_url FROM content_videos WHERE id = ?1",
        "reels" => "SELECT COALESCE(output_path, ''), bot_id, youtube_url FROM content_reels WHERE id = ?1",
        _ => return Err(not_found("Video")),
    };
    let found = app.db.conn().query_row(sql, [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional();
    found.ok().flatten().ok_or_else(|| not_found("Video"))
}

/// `GET /api/content/{videos|reels}/{id}/play`
pub(crate) fn remote_object(app: &App, source: &str, bot: Option<&str>) -> Option<crate::storage::TrackedObject> {
    let source = source.trim();
    let ext = source.rsplit('.').next()?.to_ascii_lowercase();
    if !VIDEO.contains(&ext.as_str()) || source.split('/').any(|part| part == ".." || part.starts_with('.')) {
        return None;
    }
    if let Some(rest) = source.strip_prefix("media/reels/") {
        if !rest.contains('/') {
            return crate::storage::get_object(&app.db.conn(), &crate::storage::studio_key("reels", rest));
        }
    }
    if let Some(rest) = source.strip_prefix("/outputs/") {
        let others = app.db.bots();
        return bot
            .into_iter()
            .chain(others.iter().map(|b| b.id.as_str()))
            .find_map(|id| crate::storage::get_object(&app.db.conn(), &crate::storage::output_key(id, rest)));
    }
    None
}

pub async fn play(State(app): State<Arc<App>>, UrlPath((area, id)): UrlPath<(String, String)>, headers: HeaderMap) -> Res<Response> {
    let (source, bot, _) = row(&app, &area, &id)?;
    if let Some(path) = file(&app, &source, bot.as_deref()) {
        let kind = match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("webm") => "video/webm",
            Some("mov") => "video/quicktime",
            Some("mkv") => "video/x-matroska",
            _ => "video/mp4",
        };
        let opened = tokio::fs::File::open(&path).await.map_err(|_| not_found("Video"))?;
        let len = opened.metadata().await.map_err(|_| not_found("Video"))?.len();
        return Ok(files::serve_stream(opened, len, kind, headers));
    }
    let obj = remote_object(&app, &source, bot.as_deref()).ok_or_else(|| not_found("Video"))?;
    let name = obj.local_key.rsplit('/').next().unwrap_or("video.mp4").to_string();
    crate::storage::serve_remote(&app, &obj, &name, true, headers).await
}

/// `GET /api/content/{videos|reels}/{id}/poster`
pub async fn poster(State(app): State<Arc<App>>, UrlPath((area, id)): UrlPath<(String, String)>, headers: HeaderMap) -> Res<Response> {
    let (source, bot, link) = row(&app, &area, &id)?;
    if let Some(path) = file(&app, &source, bot.as_deref()) {
        return crate::poster::serve(&app, &path, headers).await;
    }
    if let Some(obj) = remote_object(&app, &source, bot.as_deref())
        && let Ok(restored) = crate::storage::ensure_local(&app, &obj.local_key).await
    {
        return crate::poster::serve(&app, &restored, headers).await;
    }
    let video = youtube_id(&link).or_else(|| youtube_id(&source)).ok_or_else(|| not_found("Preview"))?;
    crate::poster::youtube(&app, video, headers).await
}

/// Width, height and length of videos not measured yet, a few at a time in the background, so a
/// tall video gets a tall frame. A file that cannot be read is marked and not tried again.
pub fn measure(app: &Arc<App>) {
    static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Ok(turn) = BUSY.try_lock() else { return };
    let todo: Vec<(String, String, Option<String>)> = {
        let c = app.db.conn();
        let Ok(mut s) = c.prepare("SELECT id, source_url_or_path, bot_id FROM content_videos WHERE width IS NULL AND source_url_or_path LIKE '/%' LIMIT 20") else { return };
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
    };
    if todo.is_empty() {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let _turn = turn;
        for (id, source, bot) in todo {
            let path = match file(&app, &source, bot.as_deref()) {
                Some(p) => p,
                None => match remote_object(&app, &source, bot.as_deref()) {
                    Some(obj) => match crate::storage::ensure_local(&app, &obj.local_key).await {
                        Ok(p) => p,
                        Err(_) => continue,
                    },
                    None => continue,
                },
            };
            let (w, h, seconds) = size(&path).await.unwrap_or((0, 0, None));
            let _ = app.db.conn().execute(
                "UPDATE content_videos SET width = ?1, height = ?2, duration_sec = COALESCE(duration_sec, ?3) WHERE id = ?4 AND source_url_or_path = ?5",
                params![w, h, seconds, id, source],
            );
        }
        app.send(json!({ "type": "workspace", "area": "content" }));
    });
}

async fn size(path: &Path) -> Option<(i64, i64, Option<f64>)> {
    let mut c = tokio::process::Command::new("ffprobe");
    c.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height:stream_side_data=rotation:format=duration", "-of", "json"]).arg(path).kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(20), c.output()).await.ok()?.ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    let stream = &v["streams"][0];
    let (w, h) = (stream["width"].as_i64()?, stream["height"].as_i64()?);
    // A phone's upright video is stored lying down with a turn of 90 degrees.
    let turned = stream["side_data_list"].as_array().into_iter().flatten().any(|d| d["rotation"].as_f64().is_some_and(|r| r.abs() as i64 % 180 == 90));
    let (w, h) = if turned { (h, w) } else { (w, h) };
    Some((w, h, v["format"]["duration"].as_str().and_then(|d| d.parse().ok())))
}

/// The bot that edits videos: by its name, then by its job; the main bot when there is none.
pub fn editor(bots: &[Bot]) -> Option<&Bot> {
    let named = |words: &[&str]| bots.iter().find(|b| words.iter().all(|w| b.name.to_lowercase().contains(w)));
    named(&["video", "edit"]).or_else(|| named(&["video"])).or_else(|| named(&["editor"])).or_else(|| bots.iter().find(|b| b.primary)).or_else(|| bots.first())
}

/// The words that start the work on a new short.
pub fn order(reel: &Value, video: Option<&Value>, style: Option<&str>) -> String {
    let title = reel["title"].as_str().unwrap_or("Short");
    let id = reel["id"].as_str().unwrap_or("");
    let mut out = match video {
        Some(v) => format!(
            "Make a short that promotes the video \"{}\": \"{title}\".\n\nWrite its script first (a hook in the first 3 seconds, and at the end ask people to watch the full video), then make the short and send it to me.",
            v["title"].as_str().unwrap_or("Video")
        ),
        None => format!("Make a short: \"{title}\".\n\nWrite its script first (a hook in the first 3 seconds), then make the short and send it to me."),
    };
    for (label, key) in [("Hook", "hookText"), ("Angle", "ideaAngle"), ("My notes", "notes")] {
        if let Some(text) = reel[key].as_str().filter(|t| !t.is_empty()) {
            out.push_str(&format!("\n{label}: {text}"));
        }
    }
    if let (Some(a), Some(b)) = (reel["startSec"].as_f64(), reel["endSec"].as_f64()) {
        out.push_str(&format!("\nHissa: {a} se {b} second"));
    }
    if let Some(style) = style {
        out.push_str(&format!("\nStyle: {style}"));
    }
    out.push_str(&format!("\n\nContent Studio: short {id}"));
    if let Some(v) = video {
        out.push_str(&format!(", video {}", v["id"].as_str().unwrap_or("")));
    }
    out.push_str(". Script aur tayyar file wahin content_update_reel se laga dena.");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_youtube_links_have_an_id() {
        for url in ["https://www.youtube.com/watch?v=abcdefghi_1&t=4", "https://youtu.be/abcdefghi_1?si=x", "https://youtube.com/shorts/abcdefghi_1"] {
            assert_eq!(youtube_id(url), Some("abcdefghi_1"), "{url}");
        }
        for url in ["https://example.com/watch?v=abcdefghi_1", "https://youtube.com/watch?v=../../etc", "http://youtu.be/abcdefghi_1", ""] {
            assert_eq!(youtube_id(url), None, "{url}");
        }
    }

    #[test]
    fn a_short_goes_to_the_bot_that_edits_videos() {
        let db = crate::db::Db::open(Path::new(":memory:")).unwrap();
        db.create_bot("Writer", "#abcdef", "orb", "pi", None, false);
        assert_eq!(editor(&db.bots()).unwrap().name, db.bots().iter().find(|b| b.primary).unwrap_or(&db.bots()[0]).name);
        db.create_bot("Video Editor", "#abcdef", "orb", "pi", None, false);
        assert_eq!(editor(&db.bots()).unwrap().name, "Video Editor");
        let text = order(&json!({"id": "r1", "title": "Hook cut", "hookText": "Ruko!"}), Some(&json!({"id": "v1", "title": "Launch"})), Some("Fast"));
        assert!(text.contains("\"Launch\"") && text.contains("Hook: Ruko!") && text.contains("short r1, video v1") && text.contains("content_update_reel"));
    }
}
