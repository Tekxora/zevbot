//! External object storage (Backblaze B2 & Wasabi) for ZevBot.
//!
//! - Secrets are sealed at rest with AES-256-GCM via `vault::seal` in `<data_dir>/storage.json`,
//!   never returned to clients, never logged, and never reused against a changed endpoint/provider/key.
//! - Tracks synced/offloaded files in SQLite (`storage_objects`) with SHA-256, ETag, versionId, and mtime.
//! - Bot outputs (`outputs/<bot>/...`) use a strict safe allowlist (finished media & deliverables >= 256 KiB),
//!   never touching installed tools, SDKs, AI models, git repos, databases, source trees, or frame sequences.
//! - Serves remote-only files transparently through Zev's authenticated routes with full HTTP Range
//!   support for video seeking, plus atomic symlink-safe SHA-256-verified local restore (0o700/0o600).
//! - Eviction is OFF by default and strictly opt-in; a local file is NEVER removed until its
//!   (size, mtime, inode, dev), SHA-256, and remote HEAD size + ETag/checksum all match.

use crate::s3::{self, ObjectMeta, Provider, S3Client, S3Config};
use crate::{ApiError, AppState, Res, bad, not_found, owner_request, runner::App, vault};
use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Minimum file size for bot output deliverables (`outputs/<bot>/...`) to be synced/evicted.
/// Library files and Content Studio media are explicitly published deliverables and have no size floor.
pub const MIN_OUTPUT_OFFLOAD_BYTES: u64 = 256 * 1024;

/// Directories never entered when scanning bot outputs.
const EXCLUDED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "env",
    "__pycache__",
    ".cache",
    ".npm",
    ".cargo",
    ".gradle",
    ".next",
    ".nuxt",
    "vendor",
    ".partial",
    "vault",
    "android-updates",
    "screens",
    // Tool installs, SDKs, browsers, AI models, libs, repos, databases, frame sequences, scratch:
    "tools",
    "bin",
    "sdk",
    "jdk",
    "jre",
    "android-sdk",
    "blender",
    "chromium",
    "chrome",
    "pw",
    "playwright",
    "browsers",
    "models",
    "checkpoints",
    "weights",
    "pylib",
    "bpylib",
    "site-packages",
    "lib",
    "lib64",
    "repos",
    "dbroot",
    "mysql-files",
    "mysqlrun",
    "harness",
    "frames",
    "frame_seq",
    "sequences",
    "img_seq",
    "tmp",
    "temp",
    "cache",
];

/// Files whose presence indicates a source/project/environment tree that must never be evicted.
const PROJECT_MARKERS: &[&str] = &[
    ".git",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "pubspec.yaml",
    "pyvenv.cfg",
    "CMakeLists.txt",
    "composer.json",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "requirements.txt",
    "setup.py",
];

/// Finished media and deliverable extensions allowed for bot output offloading.
const ALLOWED_OUTPUT_EXTS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "m4v", "avi",
    "mp3", "wav", "m4a", "ogg", "oga", "flac", "aac",
    "png", "jpg", "jpeg", "webp", "gif",
    "pdf", "zip",
];

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];

const SELECT_COLS: &str = "local_key, category, bot_id, remote_key, provider, bucket,
    size_bytes, sha256, content_type, local_present, uploaded_at, last_accessed_at, evicted_at,
    remote_etag, version_id, local_mtime";

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredStorage {
    pub provider: String, // "local" | "backblaze" | "wasabi"
    pub key_id: String,
    pub secret_key: String,
    pub bucket: String,
    pub region: String,
    pub endpoint: String,
    pub prefix: String,
    pub eviction_enabled: bool,
    pub evict_after_days: u32,
    pub local_cache_max_gb: f64,
    pub last_sync_at: Option<i64>,
    pub last_error: Option<String>,
}

impl Default for StoredStorage {
    fn default() -> Self {
        Self {
            provider: "local".into(),
            key_id: String::new(),
            secret_key: String::new(),
            bucket: String::new(),
            region: String::new(),
            endpoint: String::new(),
            prefix: String::new(),
            eviction_enabled: false,
            evict_after_days: 14,
            local_cache_max_gb: 10.0,
            last_sync_at: None,
            last_error: None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackedObject {
    pub local_key: String,
    pub category: String,
    pub bot_id: String,
    pub remote_key: String,
    pub provider: String,
    pub bucket: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub content_type: String,
    pub local_present: bool,
    pub uploaded_at: i64,
    pub last_accessed_at: i64,
    pub evicted_at: Option<i64>,
    pub remote_etag: String,
    pub version_id: String,
    pub local_mtime: i64,
}

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct JobStatus {
    pub state: String, // "idle" | "running" | "completed" | "failed" | "cancelled"
    pub kind: String,  // "" | "migrate" | "recall" | "evict"
    pub scanned: u64,
    pub processed: u64,
    pub skipped: u64,
    pub failed: u64,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub current_file: String,
    pub last_error: Option<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsage {
    pub synced_count: u64,
    pub remote_bytes: u64,
    pub local_cached_count: u64,
    pub local_cached_bytes: u64,
    pub remote_only_count: u64,
    pub remote_only_bytes: u64,
}

fn job_status() -> &'static Mutex<JobStatus> {
    static STATUS: OnceLock<Mutex<JobStatus>> = OnceLock::new();
    STATUS.get_or_init(|| {
        Mutex::new(JobStatus {
            state: "idle".into(),
            ..Default::default()
        })
    })
}

fn job_cancel() -> &'static Arc<AtomicBool> {
    static CANCEL: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    CANCEL.get_or_init(|| Arc::new(AtomicBool::new(false)))
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// Initializes the `storage_objects` SQLite table and applies additive column migrations. Idempotent.
pub fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS storage_objects (
            local_key TEXT PRIMARY KEY,
            category TEXT NOT NULL,
            bot_id TEXT NOT NULL DEFAULT '',
            remote_key TEXT NOT NULL,
            provider TEXT NOT NULL,
            bucket TEXT NOT NULL,
            size_bytes INTEGER NOT NULL,
            sha256 TEXT NOT NULL,
            content_type TEXT NOT NULL DEFAULT 'application/octet-stream',
            local_present INTEGER NOT NULL DEFAULT 1,
            uploaded_at INTEGER NOT NULL,
            last_accessed_at INTEGER NOT NULL,
            evicted_at INTEGER,
            remote_etag TEXT NOT NULL DEFAULT '',
            version_id TEXT NOT NULL DEFAULT '',
            local_mtime INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_storage_objects_bot ON storage_objects(bot_id);
        CREATE INDEX IF NOT EXISTS idx_storage_objects_local ON storage_objects(local_present, last_accessed_at);
        CREATE INDEX IF NOT EXISTS idx_storage_objects_cat ON storage_objects(category, bot_id);",
    )?;
    // Safe additive migrations for DBs created before hardening columns existed.
    for ddl in [
        "ALTER TABLE storage_objects ADD COLUMN remote_etag TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE storage_objects ADD COLUMN version_id TEXT NOT NULL DEFAULT ''",
        "ALTER TABLE storage_objects ADD COLUMN local_mtime INTEGER NOT NULL DEFAULT 0",
    ] {
        let _ = db.execute(ddl, []);
    }
    Ok(())
}

pub fn load(data: &Path) -> StoredStorage {
    let path = data.join("storage.json");
    if !path.exists() {
        return StoredStorage::default();
    }
    let Ok(bytes) = std::fs::read(path) else {
        return StoredStorage::default();
    };
    let Ok(sealed) = serde_json::from_slice::<vault::Sealed>(&bytes) else {
        return StoredStorage::default();
    };
    let Ok(plain) = vault::unseal(data, "storage-v1", &sealed) else {
        return StoredStorage::default();
    };
    serde_json::from_slice(&plain).unwrap_or_default()
}

pub(crate) fn save_stored(data: &Path, s: &StoredStorage) -> Result<(), String> {
    let plain = serde_json::to_vec(s).map_err(|_| "Cannot encode storage settings")?;
    let sealed = vault::seal(data, "storage-v1", &plain)?;
    let bytes = serde_json::to_vec(&sealed).map_err(|_| "Cannot encode sealed storage settings")?;
    vault::private_write(&data.join("storage.json"), &bytes)
}

pub fn is_remote_enabled(s: &StoredStorage) -> bool {
    Provider::parse(&s.provider).is_some()
        && !s.bucket.trim().is_empty()
        && !s.key_id.trim().is_empty()
        && !s.secret_key.trim().is_empty()
}

pub async fn build_client(s: &StoredStorage) -> Result<S3Client, String> {
    let provider = Provider::parse(&s.provider)
        .ok_or_else(|| "External storage provider is not enabled".to_string())?;
    let (endpoint, region) = s3::resolve_endpoint_and_region(&provider, &s.endpoint, &s.region)?;
    let prefix = s3::sanitize_prefix(&s.prefix)?;
    S3Client::new(S3Config {
        provider,
        endpoint,
        region,
        bucket: s.bucket.trim().to_string(),
        access_key_id: s.key_id.trim().to_string(),
        secret_access_key: s.secret_key.trim().to_string(),
        prefix,
    })
    .await
}

fn record_sync_result(data: &Path, err: Option<String>) {
    let mut cfg = load(data);
    if err.is_none() {
        cfg.last_sync_at = Some(now_unix());
    }
    cfg.last_error = err;
    let _ = save_stored(data, &cfg);
}

// ---------- Canonical Key Mapping ----------

pub fn library_key(bot: &str, direction: &str, id: &str, name: &str) -> String {
    format!("library/{bot}/{direction}/{id}/{name}")
}

pub fn output_key(bot: &str, rel: &str) -> String {
    format!("outputs/{bot}/{}", rel.trim_start_matches('/'))
}

pub fn studio_key(kind: &str, file: &str) -> String {
    format!("studio/{kind}/{file}")
}

/// Resolves a canonical `local_key` to `(trusted_root, full_dest_path)` so restore can verify
/// that no component from `trusted_root` down to `full_dest_path` is a symlink.
pub fn local_root_and_path_for_key(app: &App, local_key: &str) -> Option<(PathBuf, PathBuf)> {
    if let Some(rest) = local_key.strip_prefix("library/") {
        let mut parts = rest.splitn(4, '/');
        let (bot, dir, id, name) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        if bot.is_empty()
            || bot.contains("..")
            || id.is_empty()
            || id.contains("..")
            || !matches!(dir, "sent" | "received")
            || name.is_empty()
            || name.contains('/')
            || name.contains("..")
        {
            return None;
        }
        let root = app.cfg.workspace.join(".zev-files").join(bot);
        let full = root.join(dir).join(id).join(name);
        return Some((root, full));
    }
    if let Some(rest) = local_key.strip_prefix("outputs/") {
        let (bot, rel) = rest.split_once('/')?;
        if bot.is_empty() || bot.contains("..") || bot.contains('/') {
            return None;
        }
        let full = crate::broker_files::resolve_named(app, bot, rel, true).ok()?;
        let root = app.cfg.data_dir.join("outputs").join(bot);
        return Some((root, full));
    }
    if let Some(rest) = local_key.strip_prefix("studio/") {
        let (kind, file) = rest.split_once('/')?;
        if file.is_empty() || file.contains('/') || file.contains("..") {
            return None;
        }
        let dir = match kind {
            "video" => "videos",
            "thumb" => "thumbs",
            "reels" => "reels",
            _ => return None,
        };
        let root = app.cfg.data_dir.join("media").join(dir);
        return Some((root.clone(), root.join(file)));
    }
    None
}

/// Resolves a canonical `local_key` back to its host filesystem path.
pub fn local_path_for_key(app: &App, local_key: &str) -> Option<PathBuf> {
    local_root_and_path_for_key(app, local_key).map(|(_, p)| p)
}

// ---------- SQLite Helpers ----------

pub fn upsert_object(db: &Connection, obj: &TrackedObject) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO storage_objects (
            local_key, category, bot_id, remote_key, provider, bucket,
            size_bytes, sha256, content_type, local_present, uploaded_at, last_accessed_at, evicted_at,
            remote_etag, version_id, local_mtime
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
        ON CONFLICT(local_key) DO UPDATE SET
            remote_key = excluded.remote_key,
            provider = excluded.provider,
            bucket = excluded.bucket,
            size_bytes = excluded.size_bytes,
            sha256 = excluded.sha256,
            content_type = excluded.content_type,
            local_present = excluded.local_present,
            uploaded_at = excluded.uploaded_at,
            last_accessed_at = excluded.last_accessed_at,
            evicted_at = excluded.evicted_at,
            remote_etag = excluded.remote_etag,
            version_id = excluded.version_id,
            local_mtime = excluded.local_mtime",
        params![
            obj.local_key,
            obj.category,
            obj.bot_id,
            obj.remote_key,
            obj.provider,
            obj.bucket,
            obj.size_bytes as i64,
            obj.sha256,
            obj.content_type,
            if obj.local_present { 1i64 } else { 0i64 },
            obj.uploaded_at,
            obj.last_accessed_at,
            obj.evicted_at,
            obj.remote_etag,
            obj.version_id,
            obj.local_mtime,
        ],
    )?;
    Ok(())
}

pub fn get_object(db: &Connection, local_key: &str) -> Option<TrackedObject> {
    let sql = format!("SELECT {SELECT_COLS} FROM storage_objects WHERE local_key = ?1");
    db.query_row(&sql, [local_key], row_to_object)
        .optional()
        .ok()
        .flatten()
}

pub fn find_library_object(
    db: &Connection,
    bot: &str,
    direction: &str,
    id: &str,
) -> Option<TrackedObject> {
    let prefix = format!("library/{bot}/{direction}/{id}/");
    let sql = format!("SELECT {SELECT_COLS} FROM storage_objects WHERE local_key LIKE ?1 LIMIT 1");
    db.query_row(&sql, [format!("{prefix}%")], row_to_object)
        .optional()
        .ok()
        .flatten()
}

pub fn list_library_objects(db: &Connection, bot: &str) -> Vec<TrackedObject> {
    let sql =
        format!("SELECT {SELECT_COLS} FROM storage_objects WHERE category = 'library' AND bot_id = ?1");
    let Ok(mut stmt) = db.prepare(&sql) else {
        return Vec::new();
    };
    stmt.query_map([bot], row_to_object)
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

pub fn list_browser_output_objects(db: &Connection, bot: &str, kind: &str) -> Vec<TrackedObject> {
    let prefix = format!("outputs/{bot}/{kind}/");
    let sql = format!(
        "SELECT {SELECT_COLS} FROM storage_objects WHERE category = 'output' AND bot_id = ?1 AND local_key LIKE ?2"
    );
    let Ok(mut stmt) = db.prepare(&sql) else {
        return Vec::new();
    };
    stmt.query_map(params![bot, format!("{prefix}%")], row_to_object)
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// Lists tracked objects visible to a bot (its own `/outputs/...` and `sent` library files).
pub fn list_bot_objects(db: &Connection, bot: &str, remote_only: bool) -> Vec<TrackedObject> {
    let sql = if remote_only {
        format!(
            "SELECT {SELECT_COLS} FROM storage_objects
             WHERE bot_id = ?1 AND local_present = 0
             ORDER BY uploaded_at DESC LIMIT 200"
        )
    } else {
        format!(
            "SELECT {SELECT_COLS} FROM storage_objects
             WHERE bot_id = ?1
             ORDER BY local_present ASC, uploaded_at DESC LIMIT 200"
        )
    };
    let Ok(mut stmt) = db.prepare(&sql) else {
        return Vec::new();
    };
    let rows: Vec<TrackedObject> = stmt
        .query_map([bot], row_to_object)
        .ok()
        .map(|r| r.flatten().collect())
        .unwrap_or_default();
    // Never expose owner-private 'received' library files to bot tools.
    let recv_prefix = format!("library/{bot}/received/");
    rows.into_iter()
        .filter(|o| !o.local_key.starts_with(&recv_prefix))
        .collect()
}

pub fn touch_accessed(db: &Connection, local_key: &str) {
    let _ = db.execute(
        "UPDATE storage_objects SET last_accessed_at = ?1 WHERE local_key = ?2",
        params![now_unix(), local_key],
    );
}

pub fn set_local_present(db: &Connection, local_key: &str, present: bool) {
    let now = now_unix();
    if present {
        let _ = db.execute(
            "UPDATE storage_objects SET local_present = 1, last_accessed_at = ?1, evicted_at = NULL WHERE local_key = ?2",
            params![now, local_key],
        );
    } else {
        let _ = db.execute(
            "UPDATE storage_objects SET local_present = 0, evicted_at = ?1 WHERE local_key = ?2",
            params![now, local_key],
        );
    }
}

pub fn delete_record(db: &Connection, local_key: &str) {
    let _ = db.execute(
        "DELETE FROM storage_objects WHERE local_key = ?1",
        [local_key],
    );
}

/// Removes all tracked storage records for a deleted bot and deletes its remote objects.
pub async fn delete_bot_objects(app: &AppState, bot: &str) {
    let objs: Vec<TrackedObject> = {
        let db = app.db.conn();
        let sql = format!("SELECT {SELECT_COLS} FROM storage_objects WHERE bot_id = ?1");
        let rows = db
            .prepare(&sql)
            .ok()
            .and_then(|mut s| {
                s.query_map([bot], row_to_object)
                    .ok()
                    .map(|r| r.flatten().collect())
            })
            .unwrap_or_default();
        let _ = db.execute("DELETE FROM storage_objects WHERE bot_id = ?1", [bot]);
        rows
    };
    if objs.is_empty() {
        return;
    }
    let cfg = load(&app.cfg.data_dir);
    if !is_remote_enabled(&cfg) {
        return;
    }
    if let Ok(client) = build_client(&cfg).await {
        for obj in objs {
            let vid = (!obj.version_id.is_empty()).then_some(obj.version_id.as_str());
            let _ = client.delete_object_version(&obj.remote_key, vid).await;
        }
    }
}

pub fn usage_stats(db: &Connection) -> StorageUsage {
    let mut u = StorageUsage::default();
    if let Ok(mut stmt) = db.prepare(
        "SELECT
            COUNT(*),
            COALESCE(SUM(size_bytes), 0),
            COALESCE(SUM(CASE WHEN local_present = 1 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN local_present = 1 THEN size_bytes ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN local_present = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN local_present = 0 THEN size_bytes ELSE 0 END), 0)
         FROM storage_objects",
    ) && let Ok(row) = stmt.query_row([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, i64>(5)?,
        ))
    }) {
        u.synced_count = row.0.max(0) as u64;
        u.remote_bytes = row.1.max(0) as u64;
        u.local_cached_count = row.2.max(0) as u64;
        u.local_cached_bytes = row.3.max(0) as u64;
        u.remote_only_count = row.4.max(0) as u64;
        u.remote_only_bytes = row.5.max(0) as u64;
    }
    u
}

fn row_to_object(r: &rusqlite::Row<'_>) -> rusqlite::Result<TrackedObject> {
    Ok(TrackedObject {
        local_key: r.get(0)?,
        category: r.get(1)?,
        bot_id: r.get(2)?,
        remote_key: r.get(3)?,
        provider: r.get(4)?,
        bucket: r.get(5)?,
        size_bytes: r.get::<_, i64>(6)?.max(0) as u64,
        sha256: r.get(7)?,
        content_type: r.get(8)?,
        local_present: r.get::<_, i64>(9)? != 0,
        uploaded_at: r.get(10)?,
        last_accessed_at: r.get(11)?,
        evicted_at: r.get(12)?,
        remote_etag: r.get::<_, String>(13).unwrap_or_default(),
        version_id: r.get::<_, String>(14).unwrap_or_default(),
        local_mtime: r.get::<_, i64>(15).unwrap_or(0),
    })
}

// ---------- File Snapshot, Checksums & Safe Output Allowlist ----------

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileIdentity {
    size: u64,
    mtime_secs: i64,
    mtime_nanos: u32,
    ino: u64,
    dev: u64,
}

fn file_identity(meta: &std::fs::Metadata) -> FileIdentity {
    let dur = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .unwrap_or_default();
    #[cfg(unix)]
    let (ino, dev) = {
        use std::os::unix::fs::MetadataExt;
        (meta.ino(), meta.dev())
    };
    #[cfg(not(unix))]
    let (ino, dev) = (0u64, 0u64);
    FileIdentity {
        size: meta.len(),
        mtime_secs: dur.as_secs() as i64,
        mtime_nanos: dur.subsec_nanos(),
        ino,
        dev,
    }
}

#[derive(Clone, Debug)]
struct FileSnapshot {
    ident: FileIdentity,
    sha256: String,
    expected_etag: String,
}

/// Computes SHA-256 and exact S3 ETag (single-part MD5 or multipart MD5-of-part-MD5s)
/// on a blocking thread, verifying file identity didn't change while reading.
async fn snapshot_and_hash(path: &Path) -> Result<FileSnapshot, String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<FileSnapshot, String> {
        let meta_before =
            std::fs::symlink_metadata(&path).map_err(|_| "Local file not found".to_string())?;
        if !meta_before.is_file() {
            return Err("Not a regular file".into());
        }
        let ident_before = file_identity(&meta_before);
        let multipart = ident_before.size > s3::MULTIPART_THRESHOLD;

        let mut file =
            std::fs::File::open(&path).map_err(|_| "Cannot open local file".to_string())?;
        let mut sha = Sha256::new();
        let mut single_md5 = s3::Md5::new();
        let mut part_md5 = s3::Md5::new();
        let mut part_md5s = Vec::<u8>::new();
        let mut part_filled = 0usize;
        let mut part_count = 0u32;
        let mut total = 0u64;
        let mut buf = vec![0u8; 256 * 1024];

        loop {
            let n = file
                .read(&mut buf)
                .map_err(|_| "Failed reading local file".to_string())?;
            if n == 0 {
                break;
            }
            let slice = &buf[..n];
            sha.update(slice);
            total += n as u64;
            if !multipart {
                single_md5.update(slice);
            } else {
                let mut pos = 0;
                while pos < slice.len() {
                    let room = s3::MULTIPART_PART_SIZE - part_filled;
                    let take = room.min(slice.len() - pos);
                    part_md5.update(&slice[pos..pos + take]);
                    part_filled += take;
                    pos += take;
                    if part_filled == s3::MULTIPART_PART_SIZE {
                        let d = std::mem::replace(&mut part_md5, s3::Md5::new()).finalize();
                        part_md5s.extend_from_slice(&d);
                        part_count += 1;
                        part_filled = 0;
                    }
                }
            }
        }
        if multipart && part_filled > 0 {
            let d = part_md5.finalize();
            part_md5s.extend_from_slice(&d);
            part_count += 1;
        }

        let meta_after =
            std::fs::symlink_metadata(&path).map_err(|_| "Local file disappeared".to_string())?;
        let ident_after = file_identity(&meta_after);
        if ident_after != ident_before || total != ident_before.size {
            return Err("Local file changed while reading".into());
        }

        let sha256 = s3::hex_lower(&sha.finalize());
        let expected_etag = if multipart {
            format!("{}-{part_count}", s3::md5_hex(&part_md5s))
        } else {
            s3::hex_lower(&single_md5.finalize())
        };

        Ok(FileSnapshot {
            ident: ident_before,
            sha256,
            expected_etag,
        })
    })
    .await
    .map_err(|_| "Background hashing task failed".to_string())?
}

pub fn is_excluded_component(name: &str) -> bool {
    if name.is_empty() || name.starts_with('.') {
        return true;
    }
    let low = name.to_ascii_lowercase();
    if EXCLUDED_DIRS.contains(&low.as_str()) {
        return true;
    }
    low.ends_with(".tmp")
        || low.ends_with(".part")
        || low.ends_with(".sqlite")
        || low.ends_with(".sqlite-wal")
        || low.ends_with(".sqlite-shm")
        || low.ends_with(".db")
        || low.ends_with(".onnx")
        || low.ends_with(".bundle")
        || low.ends_with(".pack")
        || low.ends_with(".so")
        || low.ends_with(".dylib")
        || low.ends_with(".dll")
        || low.ends_with(".blend")
}

/// Detects numbered image frame sequences (e.g. `frame_0001.png`, `00042.jpg`, `shot-0120.webp`)
/// inside `work/` so render intermediates are never individually offloaded or evicted.
pub fn is_frame_sequence_image(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    let in_work = parts.iter().any(|p| p.eq_ignore_ascii_case("work"));
    if !in_work {
        return false;
    }
    let Some(file) = parts.last() else {
        return false;
    };
    let Some((stem, ext)) = file.rsplit_once('.') else {
        return false;
    };
    if !IMAGE_EXTS.contains(&ext.to_ascii_lowercase().as_str()) {
        return false;
    }
    let trailing_digits = stem
        .bytes()
        .rev()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if trailing_digits < 3 {
        return false;
    }
    let prefix = &stem[..stem.len() - trailing_digits];
    let p_low = prefix.to_ascii_lowercase();
    prefix.is_empty()
        || p_low.ends_with('_')
        || p_low.ends_with('-')
        || p_low.ends_with("frame")
        || p_low.ends_with("img")
        || p_low == "f"
}

/// Strict allowlist for bot output files (`outputs/<bot>/<rel>`).
/// Only finished media/deliverable files >= MIN_OUTPUT_OFFLOAD_BYTES outside all excluded dirs
/// and frame sequences are eligible for sync & eviction.
pub fn is_eligible_output_rel(rel: &str, size: u64) -> bool {
    if size < MIN_OUTPUT_OFFLOAD_BYTES || rel.is_empty() {
        return false;
    }
    for comp in rel.split('/') {
        if is_excluded_component(comp) {
            return false;
        }
    }
    let ext = rel
        .rsplit('/')
        .next()
        .and_then(|f| f.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !ALLOWED_OUTPUT_EXTS.contains(&ext.as_str()) {
        return false;
    }
    if is_frame_sequence_image(rel) {
        return false;
    }
    true
}

pub fn is_eligible_output_key(local_key: &str, size: u64) -> bool {
    let Some(rest) = local_key.strip_prefix("outputs/") else {
        return false;
    };
    let Some((_, rel)) = rest.split_once('/') else {
        return false;
    };
    is_eligible_output_rel(rel, size)
}

fn dir_is_project_or_env(path: &Path) -> bool {
    PROJECT_MARKERS.iter().any(|m| path.join(m).exists())
}

fn guess_content_type(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "flac" => "audio/flac",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "txt" | "md" | "csv" => "text/plain",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Verifies remote HEAD metadata matches both exact byte size AND cryptographic content
/// (ETag MD5 / multipart ETag, and/or `x-amz-meta-zev-sha256` custom metadata).
fn verify_remote_integrity(
    head: &ObjectMeta,
    expected_size: u64,
    expected_sha256: &str,
    expected_etag: &str,
    tracked_etag: &str,
) -> Result<(), String> {
    if head.size != expected_size {
        return Err(format!(
            "Remote object size mismatch (local {expected_size}, remote {})",
            head.size
        ));
    }
    if let Some(ref remote_sha) = head.meta_sha256
        && !remote_sha.is_empty()
        && !remote_sha.eq_ignore_ascii_case(expected_sha256)
    {
        return Err("Remote object SHA-256 metadata mismatch".into());
    }
    let etag_ok = head.etag.as_deref().is_some_and(|e| {
        let clean = e.trim_matches('"');
        (!expected_etag.is_empty() && clean.eq_ignore_ascii_case(expected_etag))
            || (!tracked_etag.is_empty() && clean.eq_ignore_ascii_case(tracked_etag))
    });
    let sha_ok = head
        .meta_sha256
        .as_deref()
        .is_some_and(|s| !s.is_empty() && s.eq_ignore_ascii_case(expected_sha256));
    if !etag_ok && !sha_ok {
        return Err("Remote object ETag/checksum did not match local file".into());
    }
    Ok(())
}

// ---------- Upload / Delete Hooks ----------

/// Uploads a single local file to the configured remote bucket, verifies remote integrity via HEAD,
/// checks the local file did not change during upload, and records it in SQLite.
pub async fn sync_single_file(
    app: &AppState,
    client: &S3Client,
    local_key: &str,
    category: &str,
    bot_id: &str,
    path: &Path,
) -> Result<TrackedObject, String> {
    let snap = snapshot_and_hash(path).await?;
    // Idempotent: if already synced to the same provider+bucket with identical size, sha256, and verified ETag, skip upload.
    if let Some(mut existing) = get_object(&app.db.conn(), local_key)
        && existing.provider == client.config().provider.as_str()
        && existing.bucket == client.config().bucket
        && existing.size_bytes == snap.ident.size
        && existing.sha256.eq_ignore_ascii_case(&snap.sha256)
        && !existing.remote_etag.is_empty()
    {
        if !existing.local_present || existing.local_mtime != snap.ident.mtime_secs {
            existing.local_present = true;
            existing.local_mtime = snap.ident.mtime_secs;
            existing.evicted_at = None;
            existing.last_accessed_at = now_unix();
            let _ = upsert_object(&app.db.conn(), &existing);
        }
        return Ok(existing);
    }

    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let content_type = guess_content_type(name);
    let remote_key = client.full_key(local_key);
    let put = client
        .put_file(&remote_key, path, content_type, Some(&snap.sha256))
        .await?;
    if put.size != snap.ident.size || !put.sha256.eq_ignore_ascii_case(&snap.sha256) {
        return Err("Uploaded file size or checksum did not match local file".into());
    }

    // Race check: make sure local file did not change while uploading.
    let meta_post = tokio::fs::symlink_metadata(path)
        .await
        .map_err(|_| "Local file disappeared during upload".to_string())?;
    if file_identity(&meta_post) != snap.ident {
        return Err("Local file changed during upload; skipping sync".into());
    }

    // Verify via HEAD that the bucket persisted the exact byte length AND ETag / SHA-256 metadata.
    let head = client
        .head_object(&remote_key)
        .await?
        .ok_or_else(|| "Uploaded object could not be verified in bucket".to_string())?;
    let put_etag = put.etag.as_deref().unwrap_or("");
    verify_remote_integrity(
        &head,
        snap.ident.size,
        &snap.sha256,
        &snap.expected_etag,
        put_etag,
    )?;

    let recorded_etag = head
        .etag
        .clone()
        .or(put.etag.clone())
        .unwrap_or_else(|| snap.expected_etag.clone());
    let recorded_version = head
        .version_id
        .clone()
        .or(put.version_id.clone())
        .unwrap_or_default();

    let now = now_unix();
    let obj = TrackedObject {
        local_key: local_key.to_string(),
        category: category.to_string(),
        bot_id: bot_id.to_string(),
        remote_key,
        provider: client.config().provider.as_str().to_string(),
        bucket: client.config().bucket.clone(),
        size_bytes: snap.ident.size,
        sha256: snap.sha256,
        content_type: content_type.to_string(),
        local_present: true,
        uploaded_at: now,
        last_accessed_at: now,
        evicted_at: None,
        remote_etag: recorded_etag,
        version_id: recorded_version,
        local_mtime: snap.ident.mtime_secs,
    };
    upsert_object(&app.db.conn(), &obj).map_err(|e| format!("Cannot record synced object: {e}"))?;
    Ok(obj)
}

/// Fire-and-forget upload hook called when a file is stored in the bot Library.
pub fn notify_library_saved(
    app: &AppState,
    bot: &str,
    direction: &str,
    id: &str,
    name: &str,
    path: PathBuf,
) {
    let cfg = load(&app.cfg.data_dir);
    if !is_remote_enabled(&cfg) {
        return;
    }
    let app = app.clone();
    let bot = bot.to_string();
    let lk = library_key(&bot, direction, id, name);
    tokio::spawn(async move {
        if let Ok(client) = build_client(&cfg).await {
            let res = sync_single_file(&app, &client, &lk, "library", &bot, &path).await;
            match res {
                Ok(_) => record_sync_result(&app.cfg.data_dir, None),
                Err(e) => record_sync_result(&app.cfg.data_dir, Some(e)),
            }
        }
    });
}

/// Removes a deleted Library file from remote storage and SQLite.
pub async fn notify_library_deleted(app: &AppState, bot: &str, direction: &str, id: &str) {
    let obj = find_library_object(&app.db.conn(), bot, direction, id);
    let Some(obj) = obj else {
        return;
    };
    delete_record(&app.db.conn(), &obj.local_key);
    let cfg = load(&app.cfg.data_dir);
    if !is_remote_enabled(&cfg) {
        return;
    }
    if let Ok(client) = build_client(&cfg).await {
        let vid = (!obj.version_id.is_empty()).then_some(obj.version_id.as_str());
        let _ = client.delete_object_version(&obj.remote_key, vid).await;
    }
}

// ---------- Transparent Restore & Range Serving ----------

/// Ensures a tracked remote-only file is restored to its local path, verifying size & SHA-256,
/// never following symlinks, and setting 0o700 dirs / 0o600 file permissions.
pub async fn ensure_local(app: &AppState, local_key: &str) -> Result<PathBuf, String> {
    let (root, dest) = local_root_and_path_for_key(app, local_key)
        .ok_or_else(|| "Invalid storage key".to_string())?;
    if let Ok(m) = tokio::fs::symlink_metadata(&dest).await {
        if m.is_symlink() {
            return Err("Refusing to access symlinked storage file".into());
        }
        if m.is_file() {
            // If file was recreated locally while DB marked it evicted, mark local_present = 1.
            if let Some(obj) = get_object(&app.db.conn(), local_key) {
                if !obj.local_present {
                    set_local_present(&app.db.conn(), local_key, true);
                } else {
                    touch_accessed(&app.db.conn(), local_key);
                }
            }
            return Ok(dest);
        }
    }
    let obj = get_object(&app.db.conn(), local_key)
        .ok_or_else(|| "File is not available in remote storage".to_string())?;
    let cfg = load(&app.cfg.data_dir);
    let client = build_client(&cfg).await?;
    client
        .download_to_file(
            &obj.remote_key,
            &root,
            &dest,
            Some(obj.size_bytes),
            Some(&obj.sha256),
        )
        .await?;
    set_local_present(&app.db.conn(), local_key, true);
    Ok(dest)
}

/// Transparently restores an offloaded bot `/outputs/<rel>` file if it is missing locally.
pub async fn ensure_output_local(
    app: &AppState,
    bot: &str,
    rel: &str,
) -> Result<Option<PathBuf>, String> {
    let clean = rel.trim_start_matches('/');
    let key = output_key(bot, clean);
    if let Ok(path) = crate::broker_files::resolve_named(app, bot, clean, true)
        && tokio::fs::symlink_metadata(&path)
            .await
            .is_ok_and(|m| m.is_file())
    {
        if let Some(obj) = get_object(&app.db.conn(), &key) {
            if !obj.local_present {
                set_local_present(&app.db.conn(), &key, true);
            } else {
                touch_accessed(&app.db.conn(), &key);
            }
        }
        return Ok(Some(path));
    }
    if get_object(&app.db.conn(), &key).is_some() {
        let restored = ensure_local(app, &key).await?;
        return Ok(Some(restored));
    }
    Ok(None)
}

/// Transparently restores a named bot file (workspace `.zev-files/<bot>/sent/...` or `/outputs/...`)
/// if it was offloaded to remote storage.
pub async fn ensure_named_local(
    app: &AppState,
    bot: &str,
    name: &str,
    scratch: bool,
) -> Result<Option<PathBuf>, String> {
    if scratch {
        return ensure_output_local(app, bot, name).await;
    }
    // Check workspace library file: .zev-files/<bot>/sent/<id>/<name>
    if let Some(rest) = name.trim_start_matches('/').strip_prefix(".zev-files/") {
        let mut parts = rest.splitn(4, '/');
        if let (Some(b), Some(dir), Some(id), Some(fname)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
            && dir == "sent"
            && (bot.is_empty() || b == bot)
        {
            let key = library_key(b, dir, id, fname);
            if get_object(&app.db.conn(), &key).is_some() {
                let restored = ensure_local(app, &key).await?;
                return Ok(Some(restored));
            }
        }
    }
    Ok(None)
}

/// Transparently restores a remote-only `/outputs/...` file from any matching bot (checking `bot_hints` first).
pub async fn ensure_any_bot_output_local(
    app: &AppState,
    bot_hints: &[String],
    raw: &str,
) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        return None;
    }
    let rel = trimmed
        .strip_prefix("/outputs/")
        .or_else(|| trimmed.strip_prefix("outputs/"))
        .unwrap_or_else(|| trimmed.trim_start_matches('/').trim_start_matches("workspace/"));
    if rel.is_empty() || rel.contains("..") {
        return None;
    }
    let mut bots: Vec<String> = bot_hints.to_vec();
    for b in app.db.bots() {
        if !bots.contains(&b.id) {
            bots.push(b.id);
        }
    }
    for b in bots {
        if let Ok(Some(path)) = ensure_output_local(app, &b, rel).await {
            return Some(path);
        }
    }
    None
}

/// Serves a remote-only file through Zev's authenticated route.
/// - For HTTP `Range` requests (e.g. video seeking), streams the exact byte range directly from S3
///   with `206 Partial Content` and `Content-Range` without downloading the whole file first.
/// - For full downloads, transparently restores to local cache (verifying SHA-256) and serves from disk,
///   falling back to direct S3 streaming if restore fails.
pub async fn serve_remote(
    app: &AppState,
    obj: &TrackedObject,
    display_name: &str,
    inline: bool,
    headers: HeaderMap,
) -> Res<Response> {
    touch_accessed(&app.db.conn(), &obj.local_key);
    let cfg = load(&app.cfg.data_dir);
    let client = build_client(&cfg)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e))?;

    let len = obj.size_bytes;
    let range = match crate::files::byte_range(&headers, len) {
        Err(()) => {
            return Ok((
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{len}"))],
            )
                .into_response());
        }
        Ok(r) => r,
    };

    if let Some((start, end)) = range {
        let mut resp = client
            .get_object(&obj.remote_key, Some((start, end)))
            .await
            .map_err(|_| not_found("File"))?;
        let (content_type, disposition) = crate::files::served_as(display_name, inline);
        let disposition = format!(
            "{disposition}; filename*=UTF-8''{}",
            crate::files::encode_name(display_name)
        );
        let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(4);
        tokio::spawn(async move {
            while let Ok(Some(chunk)) = resp.chunk().await {
                if tx.send(Ok(chunk)).await.is_err() {
                    break;
                }
            }
        });
        let body = Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx));
        return Ok((
            StatusCode::PARTIAL_CONTENT,
            [
                (header::CONTENT_TYPE, content_type.to_string()),
                (header::CONTENT_DISPOSITION, disposition),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                (header::ACCEPT_RANGES, "bytes".to_string()),
                (header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}")),
                (header::CONTENT_LENGTH, (end + 1 - start).to_string()),
            ],
            body,
        )
            .into_response());
    }

    if let Ok(local_path) = ensure_local(app, &obj.local_key).await
        && let Ok(file) = tokio::fs::File::open(&local_path).await
    {
        return crate::files::serve_file(file, display_name.to_string(), len, inline, headers)
            .await;
    }

    let mut resp = client
        .get_object(&obj.remote_key, None)
        .await
        .map_err(|_| not_found("File"))?;
    let (content_type, disposition) = crate::files::served_as(display_name, inline);
    let disposition = format!(
        "{disposition}; filename*=UTF-8''{}",
        crate::files::encode_name(display_name)
    );
    let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(4);
    tokio::spawn(async move {
        while let Ok(Some(chunk)) = resp.chunk().await {
            if tx.send(Ok(chunk)).await.is_err() {
                break;
            }
        }
    });
    let body = Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx));
    Ok((
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (header::CONTENT_DISPOSITION, disposition),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::ACCEPT_RANGES, "bytes".to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
        ],
        body,
    )
        .into_response())
}

// ---------- Scanning, Migration, Eviction, Recall ----------

struct CandidateFile {
    local_key: String,
    category: &'static str,
    bot_id: String,
    path: PathBuf,
    size: u64,
    mtime: i64,
}

fn walk_eligible_output_files(
    root: &Path,
    base_rel: &str,
    bot_id: &str,
    out: &mut Vec<CandidateFile>,
) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_excluded_component(&name) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_symlink() {
            continue;
        }
        let rel = if base_rel.is_empty() {
            name.clone()
        } else {
            format!("{base_rel}/{name}")
        };
        if meta.is_dir() {
            // Never enter source/project/repo/virtualenv trees.
            if dir_is_project_or_env(&path) {
                continue;
            }
            walk_eligible_output_files(&path, &rel, bot_id, out);
        } else if meta.is_file() {
            let size = meta.len();
            if !is_eligible_output_rel(&rel, size) {
                continue;
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            out.push(CandidateFile {
                local_key: output_key(bot_id, &rel),
                category: "output",
                bot_id: bot_id.to_string(),
                path,
                size,
                mtime,
            });
        }
    }
}

fn collect_all_candidates_blocking(
    workspace: PathBuf,
    data_dir: PathBuf,
    active_bots: Vec<String>,
    min_age_secs: i64,
) -> Vec<CandidateFile> {
    let mut out = Vec::new();
    let cutoff = now_unix() - min_age_secs;

    // 1. Library files: <workspace>/.zev-files/<bot>/<sent|received>/<id>/<name>
    let lib_root = workspace.join(".zev-files");
    if let Ok(bots) = std::fs::read_dir(&lib_root) {
        for bot_entry in bots.flatten() {
            let bot = bot_entry.file_name().to_string_lossy().into_owned();
            if bot.starts_with('.') {
                continue;
            }
            for dir in ["sent", "received"] {
                let Ok(ids) = std::fs::read_dir(bot_entry.path().join(dir)) else {
                    continue;
                };
                for id_entry in ids.flatten() {
                    let id = id_entry.file_name().to_string_lossy().into_owned();
                    if id.starts_with('.') {
                        continue;
                    }
                    let Ok(files) = std::fs::read_dir(id_entry.path()) else {
                        continue;
                    };
                    for f in files.flatten() {
                        let name = f.file_name().to_string_lossy().into_owned();
                        if name.starts_with('.') {
                            continue;
                        }
                        let path = f.path();
                        if let Ok(meta) = std::fs::symlink_metadata(&path)
                            && meta.is_file()
                        {
                            let mtime = meta
                                .modified()
                                .ok()
                                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(0);
                            if mtime <= cutoff {
                                out.push(CandidateFile {
                                    local_key: library_key(&bot, dir, &id, &name),
                                    category: "library",
                                    bot_id: bot.clone(),
                                    path,
                                    size: meta.len(),
                                    mtime,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Bot outputs: <data_dir>/outputs/<bot>/... (strict safe allowlist only!)
    let outputs_root = data_dir.join("outputs");
    if let Ok(bots) = std::fs::read_dir(&outputs_root) {
        for bot_entry in bots.flatten() {
            let bot = bot_entry.file_name().to_string_lossy().into_owned();
            if bot.starts_with('.') || active_bots.iter().any(|a| a == &bot) {
                continue;
            }
            let mut bot_files = Vec::new();
            walk_eligible_output_files(&bot_entry.path(), "", &bot, &mut bot_files);
            out.extend(bot_files.into_iter().filter(|c| c.mtime <= cutoff));
        }
    }

    // 3. Content Studio media: <data_dir>/media/{videos,thumbs,reels}/...
    for (dir, kind) in [("videos", "video"), ("thumbs", "thumb"), ("reels", "reels")] {
        let root = data_dir.join("media").join(dir);
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for f in entries.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if is_excluded_component(&name) {
                continue;
            }
            let path = f.path();
            if let Ok(meta) = std::fs::symlink_metadata(&path)
                && meta.is_file()
            {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                if mtime <= cutoff {
                    out.push(CandidateFile {
                        local_key: studio_key(kind, &name),
                        category: "studio",
                        bot_id: String::new(),
                        path,
                        size: meta.len(),
                        mtime,
                    });
                }
            }
        }
    }

    out
}

async fn collect_all_candidates(app: &AppState, min_age_secs: i64) -> Vec<CandidateFile> {
    let active_bots: Vec<String> = app
        .db
        .bots()
        .into_iter()
        .filter(|b| app.works(&b.id))
        .map(|b| b.id)
        .collect();
    let workspace = app.cfg.workspace.clone();
    let data_dir = app.cfg.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        collect_all_candidates_blocking(workspace, data_dir, active_bots, min_age_secs)
    })
    .await
    .unwrap_or_default()
}

/// Runs a single eviction pass according to owner policy (age and/or local size budget).
/// Safety guarantees:
/// - Does nothing if `eviction_enabled` is false or remote storage is disabled.
/// - Enforces the safe output allowlist even for previously tracked records.
/// - Skips any bot currently running (`app.works(bot)`) and files modified within `min_mtime_age_secs`.
/// - Verifies local (size, mtime, ino, dev) + SHA-256 AND remote HEAD size + ETag/SHA-256 BEFORE unlinking.
pub async fn run_eviction_pass(
    app: &AppState,
    dry_run: bool,
    min_mtime_age_secs: i64,
) -> Result<Value, String> {
    let cfg = load(&app.cfg.data_dir);
    if !is_remote_enabled(&cfg) {
        return Err("External storage is not enabled".into());
    }
    if !cfg.eviction_enabled && !dry_run {
        return Err("Local eviction is disabled in Storage settings".into());
    }
    let client = build_client(&cfg).await?;

    let rows: Vec<TrackedObject> = {
        let db = app.db.conn();
        let sql = format!(
            "SELECT {SELECT_COLS} FROM storage_objects
             WHERE local_present = 1 AND provider = ?1 AND bucket = ?2
             ORDER BY last_accessed_at ASC"
        );
        let mut stmt = db.prepare(&sql).map_err(|e| format!("DB error: {e}"))?;
        let res: Vec<TrackedObject> = stmt
            .query_map(params![cfg.provider, cfg.bucket], row_to_object)
            .map_err(|e| format!("DB error: {e}"))?
            .flatten()
            .collect();
        res
    };

    let now = now_unix();
    let age_cutoff = if cfg.evict_after_days > 0 {
        Some(now - i64::from(cfg.evict_after_days) * 86_400)
    } else {
        None
    };
    let max_bytes = if cfg.local_cache_max_gb > 0.0 {
        Some((cfg.local_cache_max_gb * 1024.0 * 1024.0 * 1024.0) as u64)
    } else {
        None
    };

    let mut current_local_bytes: u64 = rows.iter().map(|r| r.size_bytes).sum();
    let mut evicted_count = 0u64;
    let mut evicted_bytes = 0u64;
    let mut skipped_count = 0u64;

    for mut obj in rows {
        let over_age = age_cutoff.is_some_and(|cut| obj.last_accessed_at <= cut);
        let over_budget = max_bytes.is_some_and(|limit| current_local_bytes > limit);
        if !over_age && !over_budget {
            continue;
        }
        // Never evict non-allowlisted bot outputs (even if tracked by an earlier version).
        if obj.category == "output" && !is_eligible_output_key(&obj.local_key, obj.size_bytes) {
            skipped_count += 1;
            continue;
        }
        if !obj.bot_id.is_empty() && app.works(&obj.bot_id) {
            skipped_count += 1;
            continue;
        }
        let Some(local_path) = local_path_for_key(app, &obj.local_key) else {
            skipped_count += 1;
            continue;
        };
        let Ok(meta) = tokio::fs::symlink_metadata(&local_path).await else {
            if !dry_run {
                set_local_present(&app.db.conn(), &obj.local_key, false);
            }
            continue;
        };
        if !meta.is_file() {
            skipped_count += 1;
            continue;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(now);
        if now - mtime < min_mtime_age_secs {
            skipped_count += 1;
            continue;
        }

        if dry_run {
            evicted_count += 1;
            evicted_bytes += obj.size_bytes;
            current_local_bytes = current_local_bytes.saturating_sub(obj.size_bytes);
            continue;
        }

        // Strict verification before deleting local copy:
        // 1. Snapshot & hash local file in spawn_blocking.
        let Ok(snap) = snapshot_and_hash(&local_path).await else {
            skipped_count += 1;
            continue;
        };
        if snap.ident.size != obj.size_bytes || !snap.sha256.eq_ignore_ascii_case(&obj.sha256) {
            // File changed locally since last sync: re-sync first and update obj!
            match sync_single_file(
                app,
                &client,
                &obj.local_key,
                &obj.category,
                &obj.bot_id,
                &local_path,
            )
            .await
            {
                Ok(updated) => obj = updated,
                Err(_) => {
                    skipped_count += 1;
                    continue;
                }
            }
        }

        // 2. Remote HEAD must succeed and match size AND cryptographic ETag / SHA-256 metadata.
        let Ok(Some(remote_meta)) = client.head_object(&obj.remote_key).await else {
            skipped_count += 1;
            continue;
        };
        if verify_remote_integrity(
            &remote_meta,
            snap.ident.size,
            &snap.sha256,
            &snap.expected_etag,
            &obj.remote_etag,
        )
        .is_err()
        {
            skipped_count += 1;
            continue;
        }

        // 3. Final race check right before unlink: bot still idle and file identity unchanged.
        if !obj.bot_id.is_empty() && app.works(&obj.bot_id) {
            skipped_count += 1;
            continue;
        }
        let Ok(final_meta) = tokio::fs::symlink_metadata(&local_path).await else {
            set_local_present(&app.db.conn(), &obj.local_key, false);
            continue;
        };
        if !final_meta.is_file() || file_identity(&final_meta) != snap.ident {
            skipped_count += 1;
            continue;
        }

        // 4. Safe to remove local copy.
        if tokio::fs::remove_file(&local_path).await.is_ok() {
            set_local_present(&app.db.conn(), &obj.local_key, false);
            evicted_count += 1;
            evicted_bytes += snap.ident.size;
            current_local_bytes = current_local_bytes.saturating_sub(snap.ident.size);
        } else {
            skipped_count += 1;
        }
    }

    Ok(json!({
        "dryRun": dry_run,
        "evictedCount": evicted_count,
        "evictedBytes": evicted_bytes,
        "skippedCount": skipped_count,
        "remainingLocalBytes": current_local_bytes
    }))
}

pub async fn run_migration_sync(app: &AppState, min_age_secs: i64) -> Result<JobStatus, String> {
    let cfg = load(&app.cfg.data_dir);
    if !is_remote_enabled(&cfg) {
        return Err("External storage is not enabled".into());
    }
    let client = build_client(&cfg).await?;
    let candidates = collect_all_candidates(app, min_age_secs).await;
    let total_bytes: u64 = candidates.iter().map(|c| c.size).sum();

    job_cancel().store(false, Ordering::SeqCst);
    {
        let mut st = job_status().lock().unwrap();
        if st.state == "running" {
            return Err("A storage transfer job is already running".into());
        }
        *st = JobStatus {
            state: "running".into(),
            kind: "migrate".into(),
            scanned: candidates.len() as u64,
            processed: 0,
            skipped: 0,
            failed: 0,
            bytes_transferred: 0,
            total_bytes,
            current_file: String::new(),
            last_error: None,
            started_at: Some(now_unix()),
            finished_at: None,
        };
    }

    for cand in candidates {
        if job_cancel().load(Ordering::SeqCst) {
            let mut st = job_status().lock().unwrap();
            st.state = "cancelled".into();
            st.finished_at = Some(now_unix());
            return Ok(st.clone());
        }
        {
            let mut st = job_status().lock().unwrap();
            st.current_file = cand.local_key.clone();
        }
        // Only skip if already synced with same provider, bucket, size, mtime, local_present, AND verified remote_etag.
        // Same-size local edits (new mtime) or locally recreated files (!local_present) always re-hash & re-sync!
        if let Some(existing) = get_object(&app.db.conn(), &cand.local_key)
            && existing.provider == cfg.provider
            && existing.bucket == cfg.bucket
            && existing.size_bytes == cand.size
            && existing.local_mtime == cand.mtime
            && existing.local_present
            && !existing.remote_etag.is_empty()
        {
            let mut st = job_status().lock().unwrap();
            st.skipped += 1;
            continue;
        }
        match sync_single_file(
            app,
            &client,
            &cand.local_key,
            cand.category,
            &cand.bot_id,
            &cand.path,
        )
        .await
        {
            Ok(obj) => {
                let mut st = job_status().lock().unwrap();
                st.processed += 1;
                st.bytes_transferred += obj.size_bytes;
            }
            Err(e) => {
                let mut st = job_status().lock().unwrap();
                st.failed += 1;
                st.last_error = Some(e);
            }
        }
    }

    let final_status = {
        let mut st = job_status().lock().unwrap();
        st.current_file.clear();
        st.state = if st.failed > 0 && st.processed == 0 {
            "failed".into()
        } else {
            "completed".into()
        };
        st.finished_at = Some(now_unix());
        st.clone()
    };
    record_sync_result(&app.cfg.data_dir, final_status.last_error.clone());
    Ok(final_status)
}

pub async fn run_recall_all(app: &AppState) -> Result<JobStatus, String> {
    let cfg = load(&app.cfg.data_dir);
    if !is_remote_enabled(&cfg) {
        return Err("External storage is not enabled".into());
    }
    let client = build_client(&cfg).await?;
    let rows: Vec<TrackedObject> = {
        let db = app.db.conn();
        let sql = format!("SELECT {SELECT_COLS} FROM storage_objects WHERE local_present = 0");
        let mut stmt = db.prepare(&sql).map_err(|e| format!("DB error: {e}"))?;
        let res: Vec<TrackedObject> = stmt
            .query_map([], row_to_object)
            .map_err(|e| format!("DB error: {e}"))?
            .flatten()
            .collect();
        res
    };
    let total_bytes: u64 = rows.iter().map(|r| r.size_bytes).sum();
    job_cancel().store(false, Ordering::SeqCst);
    {
        let mut st = job_status().lock().unwrap();
        if st.state == "running" {
            return Err("A storage transfer job is already running".into());
        }
        *st = JobStatus {
            state: "running".into(),
            kind: "recall".into(),
            scanned: rows.len() as u64,
            processed: 0,
            skipped: 0,
            failed: 0,
            bytes_transferred: 0,
            total_bytes,
            current_file: String::new(),
            last_error: None,
            started_at: Some(now_unix()),
            finished_at: None,
        };
    }

    for obj in rows {
        if job_cancel().load(Ordering::SeqCst) {
            let mut st = job_status().lock().unwrap();
            st.state = "cancelled".into();
            st.finished_at = Some(now_unix());
            return Ok(st.clone());
        }
        {
            let mut st = job_status().lock().unwrap();
            st.current_file = obj.local_key.clone();
        }
        let Some((root, dest)) = local_root_and_path_for_key(app, &obj.local_key) else {
            let mut st = job_status().lock().unwrap();
            st.failed += 1;
            st.last_error = Some(format!("Invalid path for {}", obj.local_key));
            continue;
        };
        match client
            .download_to_file(
                &obj.remote_key,
                &root,
                &dest,
                Some(obj.size_bytes),
                Some(&obj.sha256),
            )
            .await
        {
            Ok((written, _)) => {
                set_local_present(&app.db.conn(), &obj.local_key, true);
                let mut st = job_status().lock().unwrap();
                st.processed += 1;
                st.bytes_transferred += written;
            }
            Err(e) => {
                let mut st = job_status().lock().unwrap();
                st.failed += 1;
                st.last_error = Some(e);
            }
        }
    }

    let final_status = {
        let mut st = job_status().lock().unwrap();
        st.current_file.clear();
        st.state = if st.failed > 0 {
            "failed".into()
        } else {
            "completed".into()
        };
        st.finished_at = Some(now_unix());
        st.clone()
    };
    Ok(final_status)
}

/// Spawns the periodic background sync & eviction loop.
pub fn spawn_background(app: AppState) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(90)).await;
        loop {
            let cfg = load(&app.cfg.data_dir);
            if is_remote_enabled(&cfg) {
                let busy = job_status().lock().unwrap().state == "running";
                if !busy {
                    let _ = run_migration_sync(&app, 120).await;
                    if cfg.eviction_enabled {
                        let _ = run_eviction_pass(&app, false, 300).await;
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    });
}

// ---------- Settings HTTP Handlers ----------

fn view_json(app: &AppState) -> Value {
    let cfg = load(&app.cfg.data_dir);
    let usage = usage_stats(&app.db.conn());
    let job = job_status().lock().unwrap().clone();
    let derived_endpoint = if let Some(p) = Provider::parse(&cfg.provider) {
        s3::resolve_endpoint_and_region(&p, &cfg.endpoint, &cfg.region)
            .map(|(ep, _)| ep)
            .unwrap_or_else(|_| cfg.endpoint.clone())
    } else {
        String::new()
    };
    json!({
        "provider": cfg.provider,
        "enabled": is_remote_enabled(&cfg),
        "keyId": cfg.key_id,
        "keyIdHint": s3::mask_hint(&cfg.key_id),
        "secretConfigured": !cfg.secret_key.is_empty(),
        "hasSecret": !cfg.secret_key.is_empty(),
        "secretHint": s3::mask_hint(&cfg.secret_key),
        "bucket": cfg.bucket,
        "region": cfg.region,
        "endpoint": cfg.endpoint,
        "effectiveEndpoint": derived_endpoint,
        "prefix": cfg.prefix,
        "evictionEnabled": cfg.eviction_enabled,
        "evictAfterDays": cfg.evict_after_days,
        "localCacheMaxGb": cfg.local_cache_max_gb,
        "lastSyncAt": cfg.last_sync_at,
        "lastError": cfg.last_error,
        "usage": usage,
        "job": job,
    })
}

pub async fn get_settings(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    Ok(Json(view_json(&app)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoragePayload {
    pub provider: String,
    #[serde(default)]
    pub key_id: String,
    #[serde(default)]
    pub secret_key: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub eviction_enabled: bool,
    #[serde(default = "default_days")]
    pub evict_after_days: u32,
    #[serde(default = "default_cache_gb")]
    pub local_cache_max_gb: f64,
    #[serde(default)]
    pub force_disconnect: bool,
}

fn default_days() -> u32 {
    14
}
fn default_cache_gb() -> f64 {
    10.0
}

fn resolve_candidate(
    current: &StoredStorage,
    body: &StoragePayload,
) -> Result<StoredStorage, ApiError> {
    let provider = body.provider.trim().to_ascii_lowercase();
    if !matches!(provider.as_str(), "local" | "backblaze" | "wasabi") {
        return Err(bad("Provider must be 'local', 'backblaze', or 'wasabi'"));
    }
    let eviction_days = body.evict_after_days.min(3650);
    let cache_gb = if body.local_cache_max_gb.is_finite() && body.local_cache_max_gb >= 0.0 {
        body.local_cache_max_gb.min(100_000.0)
    } else {
        10.0
    };

    if provider == "local" {
        return Ok(StoredStorage {
            provider,
            eviction_enabled: false,
            evict_after_days: eviction_days,
            local_cache_max_gb: cache_gb,
            last_sync_at: current.last_sync_at,
            last_error: None,
            ..Default::default()
        });
    }

    let p = Provider::parse(&provider).ok_or_else(|| bad("Unsupported storage provider"))?;
    let (endpoint, region) =
        s3::resolve_endpoint_and_region(&p, &body.endpoint, &body.region).map_err(bad)?;
    let bucket = body.bucket.trim().to_string();
    if !s3::valid_bucket_for_provider(&p, &bucket) {
        return Err(bad(match p {
            Provider::Backblaze => {
                "Invalid Backblaze B2 bucket name (6–50 letters, numbers, or hyphens; cannot start with 'b2-')"
            }
            Provider::Wasabi => {
                "Invalid bucket name (3–63 lowercase letters, numbers, hyphens, or dots)"
            }
        }));
    }
    let prefix = s3::sanitize_prefix(&body.prefix).map_err(bad)?;
    let key_id = body.key_id.trim().to_string();
    if key_id.is_empty() {
        return Err(bad("Access Key ID is required"));
    }

    // Security: ONLY reuse the saved sealed secret when provider, endpoint, region, and key_id
    // are unchanged. Never send a saved secret to a different endpoint or provider!
    let same_target = !current.secret_key.is_empty()
        && current.provider == provider
        && current.endpoint == endpoint
        && current.region == region
        && current.key_id == key_id;
    let secret_key = if !body.secret_key.trim().is_empty() {
        body.secret_key.trim().to_string()
    } else if same_target {
        current.secret_key.clone()
    } else {
        return Err(bad(
            "Secret Access Key is required when configuring or changing provider, endpoint, region, or key ID",
        ));
    };

    Ok(StoredStorage {
        provider,
        key_id,
        secret_key,
        bucket,
        region,
        endpoint,
        prefix,
        eviction_enabled: body.eviction_enabled,
        evict_after_days: eviction_days,
        local_cache_max_gb: cache_gb,
        last_sync_at: current.last_sync_at,
        last_error: None,
    })
}

pub async fn test_connection(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<StoragePayload>,
) -> Res {
    owner_request(&headers)?;
    if body.provider.trim().eq_ignore_ascii_case("local") {
        return Ok(Json(json!({
            "ok": true,
            "provider": "local",
            "message": "Local server storage is ready."
        })));
    }
    let current = load(&app.cfg.data_dir);
    let candidate = resolve_candidate(&current, &body)?;
    let client = build_client(&candidate).await.map_err(bad)?;
    let probe = client.probe().await.map_err(bad)?;
    Ok(Json(json!({
        "ok": true,
        "provider": candidate.provider,
        "endpoint": probe.endpoint,
        "region": probe.region,
        "bucket": probe.bucket,
        "latencyMs": probe.latency_ms,
        "steps": {
            "put": probe.put_ok,
            "get": probe.get_ok,
            "delete": probe.delete_ok,
        },
        "putOk": probe.put_ok,
        "getOk": probe.get_ok,
        "deleteOk": probe.delete_ok,
        "message": format!(
            "Verified write, read, and delete on {} ({} ms).",
            probe.bucket, probe.latency_ms
        )
    })))
}

pub async fn put_settings(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<StoragePayload>,
) -> Res {
    owner_request(&headers)?;
    let current = load(&app.cfg.data_dir);
    let candidate = resolve_candidate(&current, &body)?;

    let switching_away = current.provider != candidate.provider
        || (candidate.provider != "local"
            && (current.bucket != candidate.bucket || current.endpoint != candidate.endpoint));
    if switching_away && !body.force_disconnect {
        let usage = usage_stats(&app.db.conn());
        if usage.remote_only_count > 0 {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "Cannot switch or disconnect storage while {} offloaded file(s) ({:.1} MB) exist only in remote storage. Restore them to the server first.",
                    usage.remote_only_count,
                    usage.remote_only_bytes as f64 / (1024.0 * 1024.0)
                ),
            ));
        }
    }

    if candidate.provider != "local" {
        let client = build_client(&candidate).await.map_err(bad)?;
        client.probe().await.map_err(bad)?;
    }

    save_stored(&app.cfg.data_dir, &candidate).map_err(bad)?;
    Ok(Json(view_json(&app)))
}

pub async fn trigger_migrate(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let cfg = load(&app.cfg.data_dir);
    if !is_remote_enabled(&cfg) {
        return Err(bad("External storage is not configured"));
    }
    if job_status().lock().unwrap().state == "running" {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "A storage transfer job is already running".into(),
        ));
    }
    let app_bg = app.clone();
    tokio::spawn(async move {
        let _ = run_migration_sync(&app_bg, 0).await;
    });
    tokio::time::sleep(Duration::from_millis(25)).await;
    Ok(Json(view_json(&app)))
}

pub async fn trigger_recall(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let cfg = load(&app.cfg.data_dir);
    if !is_remote_enabled(&cfg) {
        return Err(bad("External storage is not configured"));
    }
    if job_status().lock().unwrap().state == "running" {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "A storage transfer job is already running".into(),
        ));
    }
    let app_bg = app.clone();
    tokio::spawn(async move {
        let _ = run_recall_all(&app_bg).await;
    });
    tokio::time::sleep(Duration::from_millis(25)).await;
    Ok(Json(view_json(&app)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvictRequest {
    #[serde(default)]
    pub dry_run: bool,
}

pub async fn trigger_evict(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<EvictRequest>,
) -> Res {
    owner_request(&headers)?;
    let result = run_eviction_pass(&app, body.dry_run, 300)
        .await
        .map_err(bad)?;
    Ok(Json(result))
}

pub async fn cancel_job(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    job_cancel().store(true, Ordering::SeqCst);
    Ok(Json(view_json(&app)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::runner::{App, Config};
    use axum::Router;
    use axum::body::Bytes;
    use axum::extract::{Path as AxPath, Query as AxQuery, State as AxState};
    use axum::http::{HeaderMap, Method, StatusCode, Uri};
    use axum::response::IntoResponse;
    use axum::routing::any;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    const TEST_KEY: &str = "AKIAZEVTESTKEY123";
    const TEST_SECRET: &str = "SuperSecretZevStorageKey9876543210";
    const TEST_BUCKET: &str = "zev-test-bucket";
    const TEST_REGION: &str = "us-west-004";

    #[derive(Default)]
    struct MockObj {
        bytes: Vec<u8>,
        content_type: String,
        etag: String,
        meta_sha256: Option<String>,
        version_id: String,
    }

    #[derive(Default)]
    struct MockS3State {
        objects: HashMap<String, MockObj>,
        multiparts: HashMap<String, (String, String, Option<String>, HashMap<u32, Vec<u8>>)>,
        fail_next_put: bool,
        corrupt_head_etag: bool,
        sigv4_checked: usize,
        deleted_versions: Vec<String>,
    }

    fn verify_sigv4(
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<(), String> {
        let auth = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or("Missing Authorization")?;
        let rest = auth
            .strip_prefix("AWS4-HMAC-SHA256 ")
            .ok_or("Bad auth scheme")?;
        let mut cred = "";
        let mut signed_hdrs = "";
        let mut sig = "";
        for part in rest.split(", ") {
            if let Some(v) = part.strip_prefix("Credential=") {
                cred = v;
            } else if let Some(v) = part.strip_prefix("SignedHeaders=") {
                signed_hdrs = v;
            } else if let Some(v) = part.strip_prefix("Signature=") {
                sig = v;
            }
        }
        let mut cred_parts = cred.split('/');
        let key_id = cred_parts.next().unwrap_or("");
        let date_stamp = cred_parts.next().unwrap_or("");
        let region = cred_parts.next().unwrap_or("");
        let service = cred_parts.next().unwrap_or("");
        let term = cred_parts.next().unwrap_or("");
        if key_id != TEST_KEY || service != "s3" || term != "aws4_request" {
            return Err("Invalid credentials".into());
        }

        let amz_date = headers
            .get("x-amz-date")
            .and_then(|v| v.to_str().ok())
            .ok_or("Missing x-amz-date")?;
        let payload_hash = headers
            .get("x-amz-content-sha256")
            .and_then(|v| v.to_str().ok())
            .ok_or("Missing x-amz-content-sha256")?;
        let actual_hash = crate::s3::sha256_hex(body);
        if payload_hash != actual_hash {
            return Err("Payload hash mismatch".into());
        }

        // Canonical query string
        let mut q: Vec<(String, String)> = uri
            .query()
            .unwrap_or("")
            .split('&')
            .filter(|s| !s.is_empty())
            .map(|kv| match kv.split_once('=') {
                Some((k, v)) => (k.to_string(), v.to_string()),
                None => (kv.to_string(), String::new()),
            })
            .collect();
        q.sort();
        let canonical_query = q
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");

        // Canonical headers
        let mut canonical_headers = String::new();
        for name in signed_hdrs.split(';') {
            let val = headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .trim();
            canonical_headers.push_str(&format!("{name}:{val}\n"));
        }

        let canonical_request = format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            method.as_str(),
            uri.path(),
            canonical_query,
            canonical_headers,
            signed_hdrs,
            payload_hash
        );
        let scope = format!("{date_stamp}/{region}/s3/aws4_request");
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            crate::s3::sha256_hex(canonical_request.as_bytes())
        );
        let k_date = crate::s3::hmac_sha256(
            format!("AWS4{TEST_SECRET}").as_bytes(),
            date_stamp.as_bytes(),
        );
        let k_region = crate::s3::hmac_sha256(&k_date, region.as_bytes());
        let k_service = crate::s3::hmac_sha256(&k_region, b"s3");
        let k_signing = crate::s3::hmac_sha256(&k_service, b"aws4_request");
        let expected_sig: String = crate::s3::hmac_sha256(&k_signing, string_to_sign.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if expected_sig != sig {
            return Err("SignatureDoesNotMatch".into());
        }
        Ok(())
    }

    async fn mock_s3_handler(
        AxState(state): AxState<Arc<Mutex<MockS3State>>>,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        if let Err(reason) = verify_sigv4(&method, &uri, &headers, &body) {
            return (
                StatusCode::FORBIDDEN,
                format!("<Error><Code>SignatureDoesNotMatch</Code><Message>{reason}</Message></Error>"),
            )
                .into_response();
        }
        let mut st = state.lock().unwrap();
        st.sigv4_checked += 1;
        let path_key = uri.path().trim_start_matches('/').to_string();
        let query = uri.query().unwrap_or("");

        // Multipart initiate: POST /bucket/key?uploads=
        if method == Method::POST && query.contains("uploads") {
            let uid = format!("up-{}", crate::short_id());
            let ct = headers
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/octet-stream")
                .to_string();
            let meta_sha = headers
                .get("x-amz-meta-zev-sha256")
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            st.multiparts.insert(uid.clone(), (path_key, ct, meta_sha, HashMap::new()));
            return (
                StatusCode::OK,
                format!("<InitiateMultipartUploadResult><UploadId>{uid}</UploadId></InitiateMultipartUploadResult>"),
            )
                .into_response();
        }

        // Multipart upload part: PUT /bucket/key?partNumber=N&uploadId=UID
        if method == Method::PUT && query.contains("uploadId=") {
            if st.fail_next_put {
                st.fail_next_put = false;
                return (StatusCode::INTERNAL_SERVER_ERROR, "<Error><Code>InternalError</Code></Error>").into_response();
            }
            let mut pn: u32 = 0;
            let mut uid = String::new();
            for kv in query.split('&') {
                if let Some((k, v)) = kv.split_once('=') {
                    if k == "partNumber" {
                        pn = v.parse().unwrap_or(0);
                    } else if k == "uploadId" {
                        uid = v.to_string();
                    }
                }
            }
            if let Some(entry) = st.multiparts.get_mut(&uid) {
                let etag = crate::s3::md5_hex(&body);
                entry.3.insert(pn, body.to_vec());
                return (StatusCode::OK, [("etag", format!("\"{etag}\""))]).into_response();
            }
            return StatusCode::NOT_FOUND.into_response();
        }

        // Multipart complete: POST /bucket/key?uploadId=UID
        if method == Method::POST && query.contains("uploadId=") {
            let uid = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("uploadId="))
                .unwrap_or("")
                .to_string();
            if let Some((k, ct, meta_sha, parts)) = st.multiparts.remove(&uid) {
                let mut nums: Vec<u32> = parts.keys().copied().collect();
                nums.sort();
                let mut assembled = Vec::new();
                let mut part_md5s = Vec::new();
                for n in &nums {
                    let p = &parts[n];
                    assembled.extend_from_slice(p);
                    part_md5s.extend_from_slice(&crate::s3::md5_digest(p));
                }
                let raw_etag = format!("{}-{}", crate::s3::md5_hex(&part_md5s), nums.len());
                let vid = format!("v-{}", crate::short_id());
                st.objects.insert(k, MockObj {
                    bytes: assembled,
                    content_type: ct,
                    etag: raw_etag.clone(),
                    meta_sha256: meta_sha,
                    version_id: vid.clone(),
                });
                return (
                    StatusCode::OK,
                    [("x-amz-version-id", vid.as_str())],
                    format!("<CompleteMultipartUploadResult><ETag>\"{raw_etag}\"</ETag></CompleteMultipartUploadResult>"),
                )
                    .into_response();
            }
            return StatusCode::NOT_FOUND.into_response();
        }

        // Multipart abort: DELETE /bucket/key?uploadId=UID
        if method == Method::DELETE && query.contains("uploadId=") {
            let uid = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("uploadId="))
                .unwrap_or("")
                .to_string();
            st.multiparts.remove(&uid);
            return StatusCode::NO_CONTENT.into_response();
        }

        match method {
            Method::PUT => {
                if st.fail_next_put {
                    st.fail_next_put = false;
                    return (StatusCode::INTERNAL_SERVER_ERROR, "<Error><Code>InternalError</Code></Error>").into_response();
                }
                let ct = headers
                    .get(axum::http::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("application/octet-stream")
                    .to_string();
                let raw_etag = crate::s3::md5_hex(&body);
                let meta_sha = headers
                    .get("x-amz-meta-zev-sha256")
                    .and_then(|v| v.to_str().ok())
                    .map(String::from);
                let vid = format!("v-{}", crate::short_id());
                st.objects.insert(path_key, MockObj {
                    bytes: body.to_vec(),
                    content_type: ct,
                    etag: raw_etag.clone(),
                    meta_sha256: meta_sha,
                    version_id: vid.clone(),
                });
                (StatusCode::OK, [("etag", format!("\"{raw_etag}\"")), ("x-amz-version-id", vid)]).into_response()
            }
            Method::HEAD => {
                if let Some(obj) = st.objects.get(&path_key) {
                    let etag = if st.corrupt_head_etag {
                        "deadbeefdeadbeefdeadbeefdeadbeef".to_string()
                    } else {
                        obj.etag.clone()
                    };
                    let mut resp = (
                        StatusCode::OK,
                        [
                            (header::CONTENT_LENGTH.as_str(), obj.bytes.len().to_string()),
                            (header::CONTENT_TYPE.as_str(), obj.content_type.clone()),
                            ("etag", format!("\"{etag}\"")),
                            ("x-amz-version-id", obj.version_id.clone()),
                        ],
                    )
                        .into_response();
                    if !st.corrupt_head_etag
                        && let Some(ref ms) = obj.meta_sha256
                        && let Ok(val) = axum::http::HeaderValue::from_str(ms)
                    {
                        resp.headers_mut().insert("x-amz-meta-zev-sha256", val);
                    }
                    resp
                } else {
                    StatusCode::NOT_FOUND.into_response()
                }
            }
            Method::GET => {
                if let Some(obj) = st.objects.get(&path_key) {
                    let (data, ct) = (&obj.bytes, &obj.content_type);
                    if let Some(range_hdr) = headers.get(header::RANGE).and_then(|v| v.to_str().ok())
                        && let Some(spec) = range_hdr.strip_prefix("bytes=")
                        && let Some((a, b)) = spec.split_once('-')
                    {
                        let start: usize = a.parse().unwrap_or(0);
                        let end: usize = b.parse().unwrap_or(data.len().saturating_sub(1)).min(data.len().saturating_sub(1));
                        let slice = data[start..=end].to_vec();
                        return (
                            StatusCode::PARTIAL_CONTENT,
                            [
                                (header::CONTENT_TYPE, ct.clone()),
                                (header::CONTENT_RANGE, format!("bytes {start}-{end}/{}", data.len())),
                                (header::CONTENT_LENGTH, slice.len().to_string()),
                            ],
                            slice,
                        )
                            .into_response();
                    }
                    (
                        StatusCode::OK,
                        [
                            (header::CONTENT_TYPE, ct.clone()),
                            (header::CONTENT_LENGTH, data.len().to_string()),
                        ],
                        data.clone(),
                    )
                        .into_response()
                } else {
                    StatusCode::NOT_FOUND.into_response()
                }
            }
            Method::DELETE => {
                if let Some(vid) = query.split('&').find_map(|kv| kv.strip_prefix("versionId=")) {
                    st.deleted_versions.push(vid.to_string());
                }
                st.objects.remove(&path_key);
                StatusCode::NO_CONTENT.into_response()
            }
            _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
        }
    }

    async fn start_mock_s3() -> (String, Arc<Mutex<MockS3State>>) {
        let state = Arc::new(Mutex::new(MockS3State::default()));
        let app = Router::new()
            .fallback(any(mock_s3_handler)).layer(axum::extract::DefaultBodyLimit::disable())
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://127.0.0.1:{}", addr.port()), state)
    }

    fn test_job_lock() -> &'static tokio::sync::Mutex<()> {
        static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
    }

    fn fixture() -> (AppState, String) {
        let dir = std::env::temp_dir().join(format!("zev-storage-test-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(Path::new(":memory:")).unwrap();
        let bot = db.create_bot("Test", "#abcdef", "orb", "pi", None, false);
        let app = App::new(
            db,
            Config {
                data_dir: dir.join("private"),
                workspace: dir.join("work"),
                user_name: "Owner".into(),
                bin_dir: dir.join("bin"),
                api_url: "http://localhost".into(),
                bot_token: "test-token".into(),
                run_timeout: Duration::from_secs(60),
                default_harness: "pi".into(),
            },
            None,
        );
        std::fs::create_dir_all(&app.cfg.data_dir).unwrap();
        std::fs::create_dir_all(&app.cfg.workspace).unwrap();
        (app, bot.id)
    }

    #[tokio::test]
    async fn full_s3_sigv4_connect_multipart_range_migrate_evict_restore_and_safety() {
        let _guard = test_job_lock().lock().await;
        let (endpoint, mock) = start_mock_s3().await;
        let (app, bot) = fixture();

        // 1. Bad credentials fail test connection
        let bad_payload = StoragePayload {
            provider: "backblaze".into(),
            key_id: TEST_KEY.into(),
            secret_key: "WrongSecretKey".into(),
            bucket: TEST_BUCKET.into(),
            region: TEST_REGION.into(),
            endpoint: endpoint.clone(),
            prefix: "zev-prod".into(),
            eviction_enabled: false,
            evict_after_days: 14,
            local_cache_max_gb: 10.0,
            force_disconnect: false,
        };
        assert!(
            test_connection(State(app.clone()), HeaderMap::new(), Json(bad_payload))
                .await
                .is_err()
        );

        // 2. Valid credentials pass probe & save sealed config
        let good_payload = StoragePayload {
            provider: "backblaze".into(),
            key_id: TEST_KEY.into(),
            secret_key: TEST_SECRET.into(),
            bucket: TEST_BUCKET.into(),
            region: TEST_REGION.into(),
            endpoint: endpoint.clone(),
            prefix: "zev-prod".into(),
            eviction_enabled: false,
            evict_after_days: 0,
            local_cache_max_gb: 0.0,
            force_disconnect: false,
        };
        let Json(probe) = test_connection(State(app.clone()), HeaderMap::new(), Json(good_payload))
            .await
            .unwrap();
        assert_eq!(probe["ok"], true);
        assert_eq!(probe["steps"]["put"], true);
        assert_eq!(probe["steps"]["get"], true);
        assert_eq!(probe["steps"]["delete"], true);

        let save_payload = StoragePayload {
            provider: "backblaze".into(),
            key_id: TEST_KEY.into(),
            secret_key: TEST_SECRET.into(),
            bucket: TEST_BUCKET.into(),
            region: TEST_REGION.into(),
            endpoint: endpoint.clone(),
            prefix: "zev-prod".into(),
            eviction_enabled: false,
            evict_after_days: 0,
            local_cache_max_gb: 0.0,
            force_disconnect: false,
        };
        let Json(saved) = put_settings(State(app.clone()), HeaderMap::new(), Json(save_payload))
            .await
            .unwrap();
        assert_eq!(saved["provider"], "backblaze");
        assert_eq!(saved["secretConfigured"], true);
        // Secret must NEVER appear in GET response
        let Json(got) = get_settings(State(app.clone()), HeaderMap::new()).await.unwrap();
        let got_str = serde_json::to_string(&got).unwrap();
        assert!(!got_str.contains(TEST_SECRET), "Secret leaked in GET response!");

        // Non-owner bearer token is rejected
        let mut bot_hdrs = HeaderMap::new();
        bot_hdrs.insert(header::AUTHORIZATION, "Bearer test-token".parse().unwrap());
        assert!(get_settings(State(app.clone()), bot_hdrs).await.is_err());

        // 3. Create files: a 9 MiB video (triggers multipart!), a bot output file, and excluded files
        let lib_id = "0123456789abcdef0123456789abcdef";
        let lib_dir = app.cfg.workspace.join(".zev-files").join(&bot).join("sent").join(lib_id);
        std::fs::create_dir_all(&lib_dir).unwrap();
        let big_len = 9 * 1024 * 1024 + 321;
        let big_data: Vec<u8> = (0..big_len).map(|i| ((i * 31) % 251) as u8).collect();
        let big_path = lib_dir.join("clip.mp4");
        std::fs::write(&big_path, &big_data).unwrap();

        let out_dir = app.cfg.data_dir.join("outputs").join(&bot);
        std::fs::create_dir_all(out_dir.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(out_dir.join("repo/.git")).unwrap();
        let pdf_bytes = vec![b'P'; 300 * 1024];
        std::fs::write(out_dir.join("report.pdf"), &pdf_bytes).unwrap();
        std::fs::write(out_dir.join("node_modules/pkg/index.js"), b"skip me").unwrap();
        std::fs::write(out_dir.join("repo/main.rs"), b"skip git repo").unwrap();
        std::fs::write(out_dir.join("scratch.tmp"), b"skip tmp").unwrap();

        // 4. Migration uploads eligible files (incl. 9 MiB multipart) and skips excluded dirs/files
        let job = run_migration_sync(&app, 0).await.unwrap();
        assert_eq!(job.state, "completed");
        assert_eq!(job.processed, 2, "Expected clip.mp4 + report.pdf only, got {job:?}");
        assert_eq!(job.failed, 0);

        // Idempotent second migration skips already-synced files
        let job2 = run_migration_sync(&app, 0).await.unwrap();
        assert_eq!(job2.processed, 0);
        assert_eq!(job2.skipped, 2);

        // 5. Eviction is OFF by default and refuses when disabled
        assert!(run_eviction_pass(&app, false, 0).await.is_err());

        // Enable eviction (keep local cache <= 0.00001 GB so clip.mp4 & report.pdf are eligible)
        let enable_evict = StoragePayload {
            provider: "backblaze".into(),
            key_id: TEST_KEY.into(),
            secret_key: String::new(), // blank keeps existing secret!
            bucket: TEST_BUCKET.into(),
            region: TEST_REGION.into(),
            endpoint: endpoint.clone(),
            prefix: "zev-prod".into(),
            eviction_enabled: true,
            evict_after_days: 0,
            local_cache_max_gb: 0.000001,
            force_disconnect: false,
        };
        let _ = put_settings(State(app.clone()), HeaderMap::new(), Json(enable_evict))
            .await
            .unwrap();

        // Safety check: if remote object is missing in bucket, eviction MUST NOT delete local file!
        let report_key = output_key(&bot, "report.pdf");
        let report_obj = get_object(&app.db.conn(), &report_key).unwrap();
        mock.lock().unwrap().objects.remove(&format!("{TEST_BUCKET}/{}", report_obj.remote_key));

        let evict_res = run_eviction_pass(&app, false, 0).await.unwrap();
        assert_eq!(evict_res["evictedCount"], 1, "Only clip.mp4 should be evicted: {evict_res}");
        assert!(!big_path.exists(), "clip.mp4 should be evicted locally");
        assert!(out_dir.join("report.pdf").exists(), "report.pdf MUST NOT be deleted when missing remotely!");

        // 6. Range read on evicted 9 MiB file through files::download streams 206 directly from S3!
        let mut range_hdrs = HeaderMap::new();
        range_hdrs.insert(header::RANGE, "bytes=5000000-5000999".parse().unwrap());
        let resp = crate::files::download(
            State(app.clone()),
            AxPath((bot.clone(), "sent".into(), lib_id.into())),
            AxQuery(crate::files::View { inline: true, poster: false }),
            range_hdrs,
        )
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        let range_bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&range_bytes[..], &big_data[5_000_000..=5_000_999]);
        // Range read did not need to re-download the entire 9 MiB file to disk
        assert!(!big_path.exists());

        // 7. Switching to local while remote_only_count > 0 is REFUSED with 409 Conflict!
        let switch_local = StoragePayload {
            provider: "local".into(),
            key_id: String::new(),
            secret_key: String::new(),
            bucket: String::new(),
            region: String::new(),
            endpoint: String::new(),
            prefix: String::new(),
            eviction_enabled: false,
            evict_after_days: 14,
            local_cache_max_gb: 10.0,
            force_disconnect: false,
        };
        let err = put_settings(State(app.clone()), HeaderMap::new(), Json(switch_local))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);

        // 8. Recall all remote-only files restores clip.mp4 with SHA-256 verification
        let recall = run_recall_all(&app).await.unwrap();
        assert_eq!(recall.state, "completed");
        assert_eq!(recall.processed, 1);
        assert!(big_path.exists());
        assert_eq!(std::fs::read(&big_path).unwrap(), big_data);

        // Now switching back to local succeeds!
        let switch_local2 = StoragePayload {
            provider: "local".into(),
            key_id: String::new(),
            secret_key: String::new(),
            bucket: String::new(),
            region: String::new(),
            endpoint: String::new(),
            prefix: String::new(),
            eviction_enabled: false,
            evict_after_days: 14,
            local_cache_max_gb: 10.0,
            force_disconnect: false,
        };
        let Json(back_local) = put_settings(State(app.clone()), HeaderMap::new(), Json(switch_local2))
            .await
            .unwrap();
        assert_eq!(back_local["provider"], "local");

        // Verify SigV4 was actually checked on every request
        assert!(mock.lock().unwrap().sigv4_checked >= 10);
    }

    #[test]
    fn output_allowlist_blocks_tools_models_repos_projects_and_frame_sequences() {
        // Eligible finished deliverables >= 256 KiB:
        assert!(is_eligible_output_rel("reels/final.mp4", 512 * 1024));
        assert!(is_eligible_output_rel("work/watch-film/out/final.mp4", 350 * 1024 * 1024));
        assert!(is_eligible_output_rel("work/watch-film/out/audio/mix.wav", 90 * 1024 * 1024));
        assert!(is_eligible_output_rel("screenshots/hero.png", 400 * 1024));
        assert!(is_eligible_output_rel("downloads/report.pdf", 300 * 1024));

        // Too small (< 256 KiB):
        assert!(!is_eligible_output_rel("reels/tiny.mp4", 100 * 1024));
        assert!(!is_eligible_output_rel("screenshots/icon.png", 12 * 1024));

        // Blocked extensions (models, native libs, git bundles, scripts, blend files, text):
        assert!(!is_eligible_output_rel("work/thumb/birefnet.onnx", 900 * 1024 * 1024));
        assert!(!is_eligible_output_rel("work/kit/lib.so", 200 * 1024 * 1024));
        assert!(!is_eligible_output_rel("repos/Bizlif.bundle", 250 * 1024 * 1024));
        assert!(!is_eligible_output_rel("work/scene.blend", 50 * 1024 * 1024));
        assert!(!is_eligible_output_rel("work/script.py", 500 * 1024));

        // Blocked directories (tools, models, browsers, pylib, repos, dbroot, frames, hidden):
        assert!(!is_eligible_output_rel("tools/pw/chromium/video.mp4", 10 * 1024 * 1024));
        assert!(!is_eligible_output_rel("work/tools/blender/demo.mp4", 10 * 1024 * 1024));
        assert!(!is_eligible_output_rel("work/models/demo.zip", 10 * 1024 * 1024));
        assert!(!is_eligible_output_rel("work/frames/0001.png", 500 * 1024));
        assert!(!is_eligible_output_rel("work/.hidden/final.mp4", 10 * 1024 * 1024));
        assert!(!is_eligible_output_rel("dbroot/dump.zip", 10 * 1024 * 1024));

        // Frame sequences in work/:
        assert!(!is_eligible_output_rel("work/render/frame_0001.png", 500 * 1024));
        assert!(!is_eligible_output_rel("work/render/00042.jpg", 500 * 1024));
        assert!(!is_eligible_output_rel("work/render/shot-0120.webp", 500 * 1024));
        // Non-sequence hero image in work/ is still allowed:
        assert!(is_eligible_output_rel("work/render/thumbnail_v2.png", 500 * 1024));
    }

    #[test]
    fn secret_not_reused_when_endpoint_or_provider_changes() {
        let current = StoredStorage {
            provider: "backblaze".into(),
            key_id: "key1".into(),
            secret_key: "super-secret".into(),
            bucket: "my-zev-bucket".into(),
            region: "us-west-004".into(),
            endpoint: "https://s3.us-west-004.backblazeb2.com".into(),
            ..Default::default()
        };
        // Same target, omitted secret -> allowed
        let same = StoragePayload {
            provider: "backblaze".into(),
            key_id: "key1".into(),
            secret_key: String::new(),
            bucket: "my-zev-bucket".into(),
            region: "us-west-004".into(),
            endpoint: "https://s3.us-west-004.backblazeb2.com".into(),
            prefix: String::new(),
            eviction_enabled: true,
            evict_after_days: 7,
            local_cache_max_gb: 5.0,
            force_disconnect: false,
        };
        assert_eq!(resolve_candidate(&current, &same).unwrap().secret_key, "super-secret");

        // Changed endpoint, omitted secret -> MUST FAIL
        let changed_ep = StoragePayload {
            endpoint: "https://attacker.example.com".into(),
            ..same
        };
        assert!(resolve_candidate(&current, &changed_ep).is_err());
    }

    #[tokio::test]
    async fn hardening_etag_mismatch_blocks_eviction_symlink_restore_blocked_and_same_size_edit_resyncs() {
        let _guard = test_job_lock().lock().await;
        let (endpoint, mock) = start_mock_s3().await;
        let (app, bot) = fixture();

        let payload = StoragePayload {
            provider: "backblaze".into(),
            key_id: TEST_KEY.into(),
            secret_key: TEST_SECRET.into(),
            bucket: TEST_BUCKET.into(),
            region: TEST_REGION.into(),
            endpoint: endpoint.clone(),
            prefix: "hardened".into(),
            eviction_enabled: true,
            evict_after_days: 0,
            local_cache_max_gb: 0.0001,
            force_disconnect: false,
        };
        let _ = put_settings(State(app.clone()), HeaderMap::new(), Json(payload))
            .await
            .expect("configure");

        // Probe on Backblaze used versionId delete
        assert!(!mock.lock().unwrap().deleted_versions.is_empty());

        let out_dir = app.cfg.data_dir.join("outputs").join(&bot);
        std::fs::create_dir_all(out_dir.join("work/project")).unwrap();
        std::fs::write(out_dir.join("work/project/package.json"), b"{}").unwrap();
        std::fs::write(out_dir.join("work/project/demo.mp4"), vec![1u8; 400 * 1024]).unwrap();
        std::fs::create_dir_all(out_dir.join("reels")).unwrap();
        let deliverable = out_dir.join("reels/deliverable.mp4");
        std::fs::write(&deliverable, vec![b'A'; 300 * 1024]).unwrap();

        let mig = run_migration_sync(&app, 0).await.unwrap();
        // Only deliverable.mp4 synced; work/project/demo.mp4 skipped because package.json marks a project tree!
        assert_eq!(mig.processed, 1);
        assert!(get_object(&app.db.conn(), &output_key(&bot, "reels/deliverable.mp4")).is_some());
        assert!(get_object(&app.db.conn(), &output_key(&bot, "work/project/demo.mp4")).is_none());

        // Same-size edit with newer mtime must NOT be skipped by migration!
        std::thread::sleep(std::time::Duration::from_secs(1));
        std::fs::write(&deliverable, vec![b'B'; 300 * 1024]).unwrap();
        let mig2 = run_migration_sync(&app, 0).await.unwrap();
        assert_eq!(mig2.processed, 1);
        let updated_obj = get_object(&app.db.conn(), &output_key(&bot, "reels/deliverable.mp4")).unwrap();
        assert_eq!(updated_obj.sha256, s3::sha256_hex(&vec![b'B'; 300 * 1024]));

        // Corrupt remote ETag/metadata -> eviction MUST refuse to delete local file!
        mock.lock().unwrap().corrupt_head_etag = true;
        let ev_bad = run_eviction_pass(&app, false, 0).await.unwrap();
        assert_eq!(ev_bad["evictedCount"], 0);
        assert!(deliverable.exists());

        // Restore valid remote ETag -> eviction succeeds
        mock.lock().unwrap().corrupt_head_etag = false;
        let ev_ok = run_eviction_pass(&app, false, 0).await.unwrap();
        assert_eq!(ev_ok["evictedCount"], 1);
        assert!(!deliverable.exists());

        // Symlink placed at evicted path -> ensure_local MUST refuse!
        #[cfg(unix)]
        {
            let target = app.cfg.data_dir.join("outside.txt");
            std::fs::write(&target, b"secret").unwrap();
            std::os::unix::fs::symlink(&target, &deliverable).unwrap();
            assert!(ensure_local(&app, &output_key(&bot, "reels/deliverable.mp4")).await.is_err());
            assert_eq!(std::fs::read(&target).unwrap(), b"secret");
            std::fs::remove_file(&deliverable).unwrap();
        }

        // Clean restore succeeds with 0o600 permissions
        let restored = ensure_output_local(&app, &bot, "reels/deliverable.mp4")
            .await
            .unwrap()
            .expect("restored");
        assert_eq!(std::fs::read(&restored).unwrap(), vec![b'B'; 300 * 1024]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&restored).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Bot deletion cleans up tracked + remote objects
        delete_bot_objects(&app, &bot).await;
        assert!(get_object(&app.db.conn(), &output_key(&bot, "reels/deliverable.mp4")).is_none());
    }
}
