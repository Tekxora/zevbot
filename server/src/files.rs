//! Files explicitly exchanged with a bot. Arbitrary workspace files are never served.
//!
//! There is no size limit: uploads and downloads stream to and from disk in pieces, so a file
//! of any size never sits in memory. Large uploads come in chunks that can resume after a
//! dropped connection; downloads answer Range requests, so they resume and videos can seek.

use crate::{AppState, Res, bad, need_bot, not_found, random_bytes, same};
use axum::{
    Json,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path as FsPath, PathBuf};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_stream::StreamExt;

/// Unfinished chunked uploads older than this are removed.
const PARTIAL_HOURS: u64 = 48;
/// Bytes read per piece when streaming a download.
const PIECE: usize = 256 * 1024;

#[derive(Deserialize)]
pub struct Upload {
    name: String,
}

#[derive(Deserialize)]
pub struct Chunk {
    name: String,
    /// 32 hex characters the browser picks for one upload; the same id resumes it.
    upload: String,
    #[serde(default)]
    offset: u64,
    total: u64,
}

#[derive(Deserialize)]
pub struct Resume {
    upload: String,
}

#[derive(Deserialize)]
pub struct View {
    #[serde(default)]
    pub inline: bool,
    /// The still picture of a video instead of the video.
    #[serde(default)]
    pub poster: bool,
}

/// What stands between a message's words and the files it carries.
pub const ATTACHED: &str = "Attached workspace files:";

/// Content type and disposition: raster images may be shown inline for previews; everything
/// else, including SVG, is only ever downloaded.
pub(crate) fn served_as(name: &str, inline: bool) -> (&'static str, &'static str) {
    match crate::vision::media_type(name)
        .or_else(|| playable_type(name))
        .or_else(|| viewable_type(name))
    {
        Some(media_type) if inline => (media_type, "inline"),
        _ => ("application/octet-stream", "attachment"),
    }
}

/// Documents the side viewer shows in place: PDFs open in the browser's own viewer.
fn viewable_type(name: &str) -> Option<&'static str> {
    let (_, extension) = name.rsplit_once('.')?;
    extension.eq_ignore_ascii_case("pdf").then_some("application/pdf")
}

/// Videos and audio the chat plays in place (with Range requests for seeking).
fn playable_type(name: &str) -> Option<&'static str> {
    let (_, extension) = name.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        _ => return None,
    })
}

fn folder(app: &AppState, bot: &str) -> PathBuf {
    app.cfg.workspace.join(".zev-files").join(bot)
}

fn valid_name(name: &str) -> bool {
    !(name.is_empty()
        || name.len() > 240
        || name == "."
        || name == ".."
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control))
}

pub(crate) fn new_id() -> String {
    random_bytes(16).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())
}

/// Moves a finished temporary file into the Library under a new id.
async fn store(app: &AppState, bot: &str, direction: &str, name: &str, temporary: &FsPath) -> Res {
    let bytes = tokio::fs::metadata(temporary).await.map_err(|_| bad("Could not store file"))?.len();
    let id = new_id();
    let directory = folder(app, bot).join(direction).join(&id);
    tokio::fs::create_dir_all(&directory)
        .await
        .map_err(|_| bad("Could not store file"))?;
    let final_path = directory.join(name);
    if tokio::fs::rename(temporary, &final_path).await.is_err() {
        let _ = tokio::fs::remove_dir_all(&directory).await;
        let _ = tokio::fs::remove_file(temporary).await;
        return Err(bad("Could not store file"));
    }
    crate::storage::notify_library_saved(app, bot, direction, &id, name, final_path);
    Ok(Json(json!({
        "id": id, "direction": direction, "name": name, "bytes": bytes,
        "path": format!(".zev-files/{bot}/{direction}/{id}/{name}")
    })))
}

/// A temporary file next to the Library, on the same disk, so storing it is a rename.
async fn temporary(app: &AppState, bot: &str) -> Result<PathBuf, crate::ApiError> {
    let dir = folder(app, bot).join(".partial");
    tokio::fs::create_dir_all(&dir).await.map_err(|_| bad("Could not store file"))?;
    Ok(dir.join(format!("{}.tmp", new_id())))
}

/// Copies an open file of any size into the Library in pieces.
pub(crate) async fn save_file(app: &AppState, bot: &str, direction: &str, name: &str, source: std::fs::File) -> Res {
    if !valid_name(name) {
        return Err(bad("Invalid filename"));
    }
    let path = temporary(app, bot).await?;
    let copied = async {
        let mut from = tokio::fs::File::from_std(source);
        let mut to = tokio::fs::File::create(&path).await?;
        tokio::io::copy(&mut from, &mut to).await?;
        to.sync_all().await
    }
    .await;
    if copied.is_err() {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(bad("Could not store file (is the disk full?)"));
    }
    store(app, bot, direction, name, &path).await
}

/// Writes a request body to `path` as it arrives, appending when `append`.
async fn write_body(path: &FsPath, body: Body, append: bool) -> std::io::Result<u64> {
    let mut file = tokio::fs::OpenOptions::new().create(true).append(append).write(true).truncate(!append).open(path).await?;
    let mut stream = body.into_data_stream();
    let mut written = 0u64;
    while let Some(piece) = stream.next().await {
        let piece = piece.map_err(std::io::Error::other)?;
        file.write_all(&piece).await?;
        written += piece.len() as u64;
    }
    file.flush().await?;
    Ok(written)
}

fn octet_stream(headers: &HeaderMap) -> Result<(), crate::ApiError> {
    if headers.get(header::CONTENT_TYPE).is_some_and(|v| v == "application/octet-stream") {
        Ok(())
    } else {
        Err(bad("Upload must use application/octet-stream"))
    }
}

/// One upload in one request, streamed to disk: fine for small files and fast connections.
pub async fn upload(
    State(app): State<AppState>,
    Path(bot): Path<String>,
    Query(query): Query<Upload>,
    headers: HeaderMap,
    body: Body,
) -> Res {
    need_bot(&app, &bot)?;
    octet_stream(&headers)?;
    if !valid_name(&query.name) {
        return Err(bad("Invalid filename"));
    }
    let path = temporary(&app, &bot).await?;
    if write_body(&path, body, false).await.is_err() {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(bad("The upload was interrupted; try again"));
    }
    store(&app, &bot, "sent", &query.name, &path).await
}

fn partial(app: &AppState, bot: &str, upload: &str) -> PathBuf {
    folder(app, bot).join(".partial").join(format!("{upload}.part"))
}

/// Removes chunked uploads nobody finished.
async fn sweep_partials(app: &AppState, bot: &str) {
    let Ok(mut entries) = tokio::fs::read_dir(folder(app, bot).join(".partial")).await else {
        return;
    };
    let limit = std::time::Duration::from_secs(PARTIAL_HOURS * 3600);
    while let Ok(Some(entry)) = entries.next_entry().await {
        let old = entry
            .metadata()
            .await
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > limit);
        if old {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

/// How much of a chunked upload the server already has, so the browser resumes from there.
pub async fn upload_status(
    State(app): State<AppState>,
    Path(bot): Path<String>,
    Query(query): Query<Resume>,
) -> Res {
    need_bot(&app, &bot)?;
    if !hex_id(&query.upload) {
        return Err(bad("Invalid upload id"));
    }
    let received = tokio::fs::metadata(partial(&app, &bot, &query.upload)).await.map_or(0, |m| m.len());
    Ok(Json(json!({ "received": received })))
}

/// One piece of a large upload. Pieces must arrive in order; a piece at the wrong offset gets
/// 409 with how much is stored, and the browser carries on from there. The last piece moves
/// the whole file into the Library.
pub async fn upload_chunk(
    State(app): State<AppState>,
    Path(bot): Path<String>,
    Query(query): Query<Chunk>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, crate::ApiError> {
    need_bot(&app, &bot)?;
    octet_stream(&headers)?;
    if !valid_name(&query.name) {
        return Err(bad("Invalid filename"));
    }
    if !hex_id(&query.upload) {
        return Err(bad("Invalid upload id"));
    }
    let path = partial(&app, &bot, &query.upload);
    if query.offset == 0 {
        sweep_partials(&app, &bot).await;
        tokio::fs::create_dir_all(folder(&app, &bot).join(".partial")).await.map_err(|_| bad("Could not store file"))?;
        let _ = tokio::fs::remove_file(&path).await;
    }
    let have = tokio::fs::metadata(&path).await.map_or(0, |m| m.len());
    if have != query.offset {
        return Ok((StatusCode::CONFLICT, Json(json!({"error":"Upload is at a different offset","received":have}))).into_response());
    }
    let written = match write_body(&path, body, query.offset > 0).await {
        Ok(n) => n,
        Err(_) => {
            // Keep what arrived whole; the browser asks how much and resumes.
            let received = tokio::fs::metadata(&path).await.map_or(0, |m| m.len());
            return Ok((StatusCode::CONFLICT, Json(json!({"error":"The piece was interrupted","received":received}))).into_response());
        }
    };
    let received = query.offset + written;
    if received > query.total {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(bad("The upload is larger than announced; start again"));
    }
    if received < query.total {
        return Ok(Json(json!({ "received": received })).into_response());
    }
    let mut stored = store(&app, &bot, "sent", &query.name, &path).await?.0;
    stored["received"] = json!(received);
    Ok(Json(stored).into_response())
}

/// Deletes a Library file for good, to free disk space.
pub async fn remove(
    State(app): State<AppState>,
    Path((bot, direction, id)): Path<(String, String, String)>,
) -> Res {
    need_bot(&app, &bot)?;
    if !matches!(direction.as_str(), "sent" | "received") || !hex_id(&id) {
        return Err(not_found("File"));
    }
    let dir = folder(&app, &bot).join(&direction).join(&id);
    let has_local = stored_file(&dir).await.is_some();
    let has_remote = crate::storage::find_library_object(&app.db.conn(), &bot, &direction, &id).is_some();
    if !has_local && !has_remote {
        return Err(not_found("File"));
    }
    if has_local {
        tokio::fs::remove_dir_all(&dir).await.map_err(|_| bad("Could not delete file"))?;
    }
    crate::storage::notify_library_deleted(&app, &bot, &direction, &id).await;
    app.send(json!({"type": "library", "botId": bot}));
    Ok(Json(json!({ "deleted": true })))
}

pub async fn publish(
    State(app): State<AppState>,
    Path(bot): Path<String>,
    headers: HeaderMap,
    Json(value): Json<Value>,
) -> Res {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if !token.is_some_and(|token| same(token.as_bytes(), app.cfg.bot_token.as_bytes())) {
        return Err(crate::ApiError(
            axum::http::StatusCode::FORBIDDEN,
            "Only botctl can publish files".into(),
        ));
    }
    need_bot(&app, &bot)?;
    if !app.works(&bot) {
        return Err(bad("Only an active bot run can request file sharing"));
    }
    let input = value["path"]
        .as_str()
        .ok_or_else(|| bad("File path is required"))?;
    let path = tokio::fs::canonicalize(app.cfg.workspace.join(input))
        .await
        .map_err(|_| not_found("File"))?;
    let workspace = tokio::fs::canonicalize(&app.cfg.workspace)
        .await
        .map_err(|_| not_found("Workspace"))?;
    if !path.starts_with(&workspace) || path.starts_with(workspace.join(".zev-files")) {
        return Err(bad("Share an output file from the bot workspace"));
    }
    let info = tokio::fs::metadata(&path)
        .await
        .map_err(|_| not_found("File"))?;
    if !info.is_file() {
        return Err(bad("Choose a regular file"));
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| bad("Invalid filename"))?;
    if !app.approve(&bot, crate::runner::Action::Share, &format!("Share {name} in Library?"), None).await {
        return Err(crate::ApiError(
            axum::http::StatusCode::FORBIDDEN,
            "File sharing was denied or the request expired".into(),
        ));
    }
    let source = std::fs::File::open(&path).map_err(|_| not_found("File"))?;
    let reply = save_file(&app, &bot, "received", name, source).await?;
    app.send(json!({"type": "library", "botId": bot}));
    post_in_chat(&app, &bot, value["note"].as_str().unwrap_or(""), reply["path"].as_str().unwrap_or_default());
    Ok(reply)
}

/// Posts a file a Bot shared as its own chat message, so the owner sees it in the chat as a
/// video player, image or download (the same attachment format the owner's uploads use).
pub fn post_in_chat(app: &AppState, bot: &str, note: &str, library_path: &str) {
    let note = note.trim().chars().take(300).collect::<String>();
    let text = format!("{note}\nAttached workspace files:\n{}", json!(library_path)).trim_start().to_string();
    app.post_file(bot, &text);
}

pub async fn list(State(app): State<AppState>, Path(bot): Path<String>) -> Res {
    need_bot(&app, &bot)?;
    let mut files = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for direction in ["sent", "received"] {
        let Ok(mut entries) = tokio::fs::read_dir(folder(&app, &bot).join(direction)).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let Some((name, _, bytes)) = stored_file(&entry.path()).await else {
                continue;
            };
            let id = entry.file_name().to_string_lossy().into_owned();
            seen.insert((direction.to_string(), id.clone()));
            files.push(json!({"direction":direction,"id":id,"name":name,"bytes":bytes}));
        }
    }
    for obj in crate::storage::list_library_objects(&app.db.conn(), &bot) {
        if let Some(rest) = obj.local_key.strip_prefix(&format!("library/{bot}/")) {
            let mut parts = rest.splitn(3, '/');
            if let (Some(direction), Some(id), Some(name)) = (parts.next(), parts.next(), parts.next())
                && !seen.contains(&(direction.to_string(), id.to_string()))
            {
                seen.insert((direction.to_string(), id.to_string()));
                files.push(json!({"direction":direction,"id":id,"name":name,"bytes":obj.size_bytes,"remote":true}));
            }
        }
    }
    files.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Json(json!(files)))
}

async fn stored_file(dir: &FsPath) -> Option<(String, PathBuf, u64)> {
    if !tokio::fs::symlink_metadata(dir).await.ok()?.is_dir() {
        return None;
    }
    let entry = tokio::fs::read_dir(dir)
        .await
        .ok()?
        .next_entry()
        .await
        .ok()??;
    let path = entry.path();
    let meta = tokio::fs::symlink_metadata(&path).await.ok()?;
    meta.is_file().then(|| {
        (
            entry.file_name().into_string().unwrap_or_default(),
            path,
            meta.len(),
        )
    })
}

/// The byte range a `Range: bytes=a-b` header asks for, within a file of `len` bytes.
/// None: the whole file. Err: a range the file cannot satisfy.
pub(crate) fn byte_range(headers: &HeaderMap, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(raw) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) else {
        return Ok(None);
    };
    let Some(spec) = raw.trim().strip_prefix("bytes=") else {
        return Ok(None);
    };
    // Several ranges at once are rare; the whole file answers them.
    if spec.contains(',') {
        return Ok(None);
    }
    let (start, end) = spec.split_once('-').ok_or(())?;
    let (start, end) = match (start.trim(), end.trim()) {
        ("", suffix) => {
            let n: u64 = suffix.parse().map_err(|_| ())?;
            if n == 0 {
                return Err(());
            }
            (len.saturating_sub(n), len.saturating_sub(1))
        }
        (a, "") => (a.parse().map_err(|_| ())?, len.saturating_sub(1)),
        (a, b) => (a.parse().map_err(|_| ())?, b.parse::<u64>().map_err(|_| ())?.min(len.saturating_sub(1))),
    };
    if len == 0 || start > end || start >= len {
        return Err(());
    }
    Ok(Some((start, end)))
}

/// The bytes `start..=end` of a file as a body that is read piece by piece.
pub(crate) fn file_body(mut file: tokio::fs::File, start: u64, end: u64) -> Body {
    let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(4);
    tokio::spawn(async move {
        if let Err(e) = file.seek(std::io::SeekFrom::Start(start)).await {
            let _ = tx.send(Err(e)).await;
            return;
        }
        let mut left = end + 1 - start;
        let mut buffer = vec![0u8; PIECE];
        while left > 0 {
            let want = (left as usize).min(PIECE);
            match file.read(&mut buffer[..want]).await {
                Ok(0) => break,
                Ok(n) => {
                    left -= n as u64;
                    if tx.send(Ok(Bytes::copy_from_slice(&buffer[..n]))).await.is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    return;
                }
            }
        }
    });
    Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx))
}

pub async fn download(
    State(app): State<AppState>,
    Path((bot, direction, id)): Path<(String, String, String)>,
    Query(view): Query<View>,
    headers: HeaderMap,
) -> Res<Response> {
    need_bot(&app, &bot)?;
    if !matches!(direction.as_str(), "sent" | "received") || !hex_id(&id) {
        return Err(not_found("File"));
    }
    if let Some((name, path, len)) = stored_file(&folder(&app, &bot).join(&direction).join(&id)).await {
        let lk = crate::storage::library_key(&bot, &direction, &id, &name);
        crate::storage::touch_accessed(&app.db.conn(), &lk);
        if view.poster {
            return crate::poster::serve(&app, &path, headers).await;
        }
        let file = tokio::fs::File::open(path).await.map_err(|_| not_found("File"))?;
        return serve_file(file, name, len, view.inline, headers).await;
    }
    let obj = crate::storage::find_library_object(&app.db.conn(), &bot, &direction, &id)
        .ok_or_else(|| not_found("File"))?;
    let name = obj.local_key.rsplit('/').next().unwrap_or("file").to_string();
    if view.poster {
        let restored = crate::storage::ensure_local(&app, &obj.local_key).await.map_err(|_| not_found("File"))?;
        return crate::poster::serve(&app, &restored, headers).await;
    }
    crate::storage::serve_remote(&app, &obj, &name, view.inline, headers).await
}

const BROWSER_FOLDERS: [&str; 2] = ["downloads", "screenshots"];

pub async fn browser_files(State(app): State<AppState>, Path(bot): Path<String>, headers: HeaderMap) -> Res {
    crate::owner_request(&headers)?;
    need_bot(&app, &bot)?;
    let mut files = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Ok(root) = cap_std::fs::Dir::open_ambient_dir(app.cfg.data_dir.join("outputs").join(&bot), cap_std::ambient_authority()) {
        for kind in BROWSER_FOLDERS {
            if !root.symlink_metadata(kind).is_ok_and(|m| m.is_dir()) { continue; }
            let Ok(entries) = root.read_dir(kind) else { continue };
            for entry in entries.flatten().take(500) {
                let Ok(name) = entry.file_name().into_string() else { continue };
                if name.starts_with('.') { continue; }
                if let Ok(m) = root.symlink_metadata(FsPath::new(kind).join(&name)) && m.is_file() {
                    let at = m.modified().ok().and_then(|t| t.into_std().duration_since(std::time::UNIX_EPOCH).ok()).map(|t| t.as_secs()).unwrap_or(0);
                    seen.insert((kind.to_string(), name.clone()));
                    files.push(json!({"kind":kind,"name":name,"size":m.len(),"at":at}));
                }
            }
        }
    }
    for kind in BROWSER_FOLDERS {
        let prefix = format!("outputs/{bot}/{kind}/");
        for obj in crate::storage::list_browser_output_objects(&app.db.conn(), &bot, kind) {
            if let Some(name) = obj.local_key.strip_prefix(&prefix)
                && !name.contains('/')
                && !seen.contains(&(kind.to_string(), name.to_string()))
            {
                seen.insert((kind.to_string(), name.to_string()));
                files.push(json!({"kind":kind,"name":name,"size":obj.size_bytes,"at":obj.uploaded_at.max(0),"remote":true}));
            }
        }
    }
    files.sort_by_key(|f| std::cmp::Reverse(f["at"].as_u64()));
    Ok(Json(json!(files)))
}

pub async fn browser_download(State(app): State<AppState>, Path((bot, kind, name)): Path<(String,String,String)>, headers: HeaderMap) -> Res<Response> {
    crate::owner_request(&headers)?;
    need_bot(&app, &bot)?;
    if !BROWSER_FOLDERS.contains(&kind.as_str()) || name.starts_with('.') || name.contains('/') {
        return Err(not_found("File"));
    }
    let rel = format!("{kind}/{name}");
    if let Ok((file, len)) = crate::broker_files::open_named(&app, &bot, &rel, true) {
        crate::storage::touch_accessed(&app.db.conn(), &crate::storage::output_key(&bot, &rel));
        return serve_file(tokio::fs::File::from_std(file), name, len, false, headers).await;
    }
    let obj = crate::storage::get_object(&app.db.conn(), &crate::storage::output_key(&bot, &rel))
        .ok_or_else(|| not_found("File"))?;
    crate::storage::serve_remote(&app, &obj, &name, false, headers).await
}

/// Streams a file with HTTP Range / 206 Partial Content support (never buffers the whole file in RAM).
pub(crate) fn serve_stream(file: tokio::fs::File, len: u64, content_type: &str, headers: HeaderMap) -> Response {
    let common = [
        (header::CONTENT_TYPE, content_type.to_string()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (header::ACCEPT_RANGES, "bytes".to_string()),
    ];
    match byte_range(&headers, len) {
        Err(()) => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{len}"))],
        )
            .into_response(),
        Ok(Some((start, end))) => (
            StatusCode::PARTIAL_CONTENT,
            common,
            [
                (header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}")),
                (header::CONTENT_LENGTH, (end + 1 - start).to_string()),
            ],
            file_body(file, start, end),
        )
            .into_response(),
        Ok(None) => (
            common,
            [(header::CONTENT_LENGTH, len.to_string())],
            if len == 0 { Body::empty() } else { file_body(file, 0, len - 1) },
        )
            .into_response(),
    }
}

pub(crate) async fn serve_file(file: tokio::fs::File, name: String, len: u64, inline: bool, headers: HeaderMap) -> Res<Response> {
    let (content_type, disposition) = served_as(&name, inline);
    let disposition = format!("{disposition}; filename*=UTF-8''{}", encode_name(&name));
    let common = [
        (header::CONTENT_TYPE, content_type.to_string()),
        (header::CONTENT_DISPOSITION, disposition),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (header::ACCEPT_RANGES, "bytes".to_string()),
    ];
    match byte_range(&headers, len) {
        Err(()) => Ok((
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{len}"))],
        )
            .into_response()),
        Ok(Some((start, end))) => Ok((
            StatusCode::PARTIAL_CONTENT,
            common,
            [
                (header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}")),
                (header::CONTENT_LENGTH, (end + 1 - start).to_string()),
            ],
            file_body(file, start, end),
        )
            .into_response()),
        Ok(None) => Ok((
            common,
            [(header::CONTENT_LENGTH, len.to_string())],
            if len == 0 { Body::empty() } else { file_body(file, 0, len - 1) },
        )
            .into_response()),
    }
}

/// A file name for Content-Disposition: percent-encoded UTF-8.
pub(crate) fn encode_name(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::Db,
        runner::{App, Config},
    };

    fn fixture() -> (AppState, String) {
        let dir = std::env::temp_dir().join(format!("zev-library-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(FsPath::new(":memory:")).unwrap();
        let bot = db.create_bot("Test", "#abcdef", "waddle", "pi", None, false);
        let app = App::new(
            db,
            Config {
                data_dir: dir.join("private"),
                workspace: dir.join("work"),
                user_name: "Owner".into(),
                bin_dir: dir.join("bin"),
                api_url: "http://localhost".into(),
                bot_token: "test-token".into(),
                run_timeout: std::time::Duration::from_secs(60),
                default_harness: "pi".into(),
            },
            None,
        );
        std::fs::create_dir_all(&app.cfg.workspace).unwrap();
        (app, bot.id)
    }

    fn octets() -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::CONTENT_TYPE, "application/octet-stream".parse().unwrap());
        h
    }

    async fn chunk(app: &AppState, bot: &str, upload: &str, offset: u64, total: u64, bytes: Vec<u8>) -> (StatusCode, Value) {
        let query = Chunk { name: "big video.mp4".into(), upload: upload.into(), offset, total };
        let response = upload_chunk(State(app.clone()), Path(bot.into()), Query(query), octets(), Body::from(bytes))
            .await
            .unwrap();
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn a_file_larger_than_the_old_8_mib_limit_uploads_in_resumable_chunks_and_downloads_in_ranges() {
        let (app, bot) = fixture();
        let total = 9 * 1024 * 1024 + 17;
        let data: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
        let upload = "0123456789abcdef0123456789abcdef";
        let half = 5 * 1024 * 1024;
        let (status, v) = chunk(&app, &bot, upload, 0, total as u64, data[..half].to_vec()).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert_eq!(v["received"], half);
        // A piece sent again after a dropped connection is refused with where to carry on.
        let (status, v) = chunk(&app, &bot, upload, 1, total as u64, data[1..10].to_vec()).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(v["received"], half);
        let Json(resume) = upload_status(State(app.clone()), Path(bot.clone()), Query(Resume { upload: upload.into() }))
            .await
            .unwrap();
        assert_eq!(resume["received"], half);
        let (status, v) = chunk(&app, &bot, upload, half as u64, total as u64, data[half..].to_vec()).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert_eq!(v["bytes"], total);
        let id = v["id"].as_str().unwrap().to_string();

        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, format!("bytes={}-", total - 100).parse().unwrap());
        let response = download(
            State(app.clone()),
            Path((bot.clone(), "sent".into(), id.clone())),
            Query(View { inline: false, poster: false }),
            headers,
        )
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&body[..], &data[total - 100..]);

        let response = download(State(app.clone()), Path((bot.clone(), "sent".into(), id.clone())), Query(View { inline: false, poster: false }), HeaderMap::new())
            .await
            .unwrap();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(body.len(), total);
        assert!(body[..] == data[..]);

        let _ = remove(State(app.clone()), Path((bot.clone(), "sent".into(), id.clone()))).await.unwrap();
        assert!(download(State(app.clone()), Path((bot, "sent".into(), id)), Query(View { inline: false, poster: false }), HeaderMap::new()).await.is_err());
    }

    #[test]
    fn ranges_resume_downloads_and_seek_videos() {
        let mut h = HeaderMap::new();
        assert_eq!(byte_range(&h, 100), Ok(None));
        h.insert(header::RANGE, "bytes=10-19".parse().unwrap());
        assert_eq!(byte_range(&h, 100), Ok(Some((10, 19))));
        h.insert(header::RANGE, "bytes=90-".parse().unwrap());
        assert_eq!(byte_range(&h, 100), Ok(Some((90, 99))));
        h.insert(header::RANGE, "bytes=-5".parse().unwrap());
        assert_eq!(byte_range(&h, 100), Ok(Some((95, 99))));
        h.insert(header::RANGE, "bytes=50-500".parse().unwrap());
        assert_eq!(byte_range(&h, 100), Ok(Some((50, 99))));
        h.insert(header::RANGE, "bytes=100-".parse().unwrap());
        assert_eq!(byte_range(&h, 100), Err(()));
        assert_eq!(encode_name("my video (1).mp4"), "my%20video%20%281%29.mp4");
    }

    #[test]
    fn only_raster_images_are_served_inline() {
        assert_eq!(served_as("bug.PNG", true), ("image/png", "inline"));
        assert_eq!(served_as("bug.png", false), ("application/octet-stream", "attachment"));
        for name in ["logo.svg", "page.html", "notes.txt", "noext"] {
            assert_eq!(served_as(name, true), ("application/octet-stream", "attachment"), "{name}");
        }
    }

    #[test]
    fn pdfs_open_inline_only_when_asked() {
        assert_eq!(served_as("report.PDF", true), ("application/pdf", "inline"));
        assert_eq!(served_as("report.pdf", false), ("application/octet-stream", "attachment"));
    }
}
