//! Still pictures of videos: the chat and the Content Studio show one and load the video itself
//! only when it is played. Made once with ffmpeg and kept in `<data>/posters`.
use crate::{Res, files::serve_stream, not_found, runner::App};
use axum::{http::HeaderMap, response::Response};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const WIDTH: u32 = 960;
/// Two at a time: a page with many videos must not fill the server with ffmpeg.
static MAKING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// The picture's place, new whenever the video's size or time changes.
fn place(data: &Path, video: &Path) -> Option<PathBuf> {
    let meta = std::fs::symlink_metadata(video).ok().filter(|m| m.is_file())?;
    let at = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    let id = format!("{:x}", Sha256::digest(format!("{}|{}|{at}", video.display(), meta.len()).as_bytes()));
    Some(data.join("posters").join(format!("{}.jpg", &id[..32])))
}

/// The video's picture, made when there is none yet.
pub async fn of(data: &Path, video: &Path) -> Option<PathBuf> {
    let out = place(data, video)?;
    if out.is_file() {
        return Some(out);
    }
    let _turn = MAKING.acquire().await.ok()?;
    if out.is_file() {
        return Some(out);
    }
    tokio::fs::create_dir_all(out.parent()?).await.ok()?;
    let part = out.with_extension(format!("{}.part.jpg", crate::short_id()));
    // The very first frame is often black; short clips have no second one.
    for at in ["1.5", "0"] {
        let mut c = tokio::process::Command::new("ffmpeg");
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-ss", at, "-i"])
            .arg(video)
            .args(["-frames:v", "1", "-vf", &format!("scale='min({WIDTH},iw)':-2"), "-q:v", "4"])
            .arg(&part)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let done = tokio::time::timeout(std::time::Duration::from_secs(25), c.output()).await;
        if done.is_ok_and(|r| r.is_ok_and(|o| o.status.success())) && std::fs::metadata(&part).is_ok_and(|m| m.len() > 0) {
            tokio::fs::rename(&part, &out).await.ok()?;
            return Some(out);
        }
    }
    let _ = tokio::fs::remove_file(&part).await;
    None
}

pub async fn serve(app: &App, video: &Path, headers: HeaderMap) -> Res<Response> {
    let picture = of(&app.cfg.data_dir, video).await.ok_or_else(|| not_found("Preview"))?;
    send(&picture, headers).await
}

async fn send(picture: &Path, headers: HeaderMap) -> Res<Response> {
    let len = std::fs::metadata(picture).map_err(|_| not_found("Preview"))?.len();
    let file = tokio::fs::File::open(picture).await.map_err(|_| not_found("Preview"))?;
    let mut response = serve_stream(file, len, "image/jpeg", headers);
    response.headers_mut().insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("private, max-age=86400"));
    Ok(response)
}

/// YouTube's own still of a video, fetched once and kept.
pub async fn youtube(app: &App, id: &str, headers: HeaderMap) -> Res<Response> {
    let out = app.cfg.data_dir.join("posters").join(format!("yt-{id}.jpg"));
    if !out.is_file() {
        let _turn = MAKING.acquire().await.map_err(|_| not_found("Preview"))?;
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(12)).build().map_err(|_| not_found("Preview"))?;
        let mut picture = None;
        // The large one exists only for videos uploaded in HD.
        for size in ["maxresdefault", "hqdefault"] {
            let Ok(r) = http.get(format!("https://i.ytimg.com/vi/{id}/{size}.jpg")).send().await else { continue };
            if !r.status().is_success() || r.content_length().is_some_and(|n| n > 4_000_000) {
                continue;
            }
            if let Ok(bytes) = r.bytes().await && bytes.starts_with(&[0xff, 0xd8]) && bytes.len() < 4_000_000 {
                picture = Some(bytes);
                break;
            }
        }
        let bytes = picture.ok_or_else(|| not_found("Preview"))?;
        let part = out.with_extension(format!("{}.part.jpg", crate::short_id()));
        tokio::fs::create_dir_all(out.parent().unwrap()).await.map_err(|_| not_found("Preview"))?;
        tokio::fs::write(&part, bytes).await.map_err(|_| not_found("Preview"))?;
        tokio::fs::rename(&part, &out).await.map_err(|_| not_found("Preview"))?;
    }
    send(&out, headers).await
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn a_video_gets_one_picture_and_a_broken_one_none() {
        if !crate::screen::on_path("ffmpeg") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("zev-poster-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let video = dir.join("a.mp4");
        assert!(std::process::Command::new("ffmpeg").args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc=d=0.5:s=320x180", "-pix_fmt", "yuv420p"]).arg(&video).status().unwrap().success());
        let first = super::of(&dir, &video).await.unwrap();
        assert!(std::fs::metadata(&first).unwrap().len() > 200);
        assert_eq!(super::of(&dir, &video).await.unwrap(), first);
        std::fs::write(dir.join("b.mp4"), b"not a video").unwrap();
        assert!(super::of(&dir, &dir.join("b.mp4")).await.is_none());
        assert_eq!(std::fs::read_dir(dir.join("posters")).unwrap().count(), 1, "nothing half made is left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
