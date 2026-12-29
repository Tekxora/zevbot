//! Authenticated Android in-app updater endpoints.
//!
//! Disabled by default. Set `ZEV_ANDROID_UPDATE_DIR` to a directory outside the repository
//! containing `latest.json` and the referenced signed `.apk` file.

use std::path::{Path, PathBuf};

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use serde::Deserialize;
use serde_json::json;

use crate::http::{ApiError, Res, not_found};

const ENV_UPDATE_DIR: &str = "ZEV_ANDROID_UPDATE_DIR";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawManifest {
    package_name: String,
    version_code: u64,
    version_name: String,
    file: String,
    sha256: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    notes: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedUpdate {
    pub package_name: String,
    pub version_code: u64,
    pub version_name: String,
    pub file_name: String,
    pub apk_path: PathBuf,
    pub size: u64,
    pub sha256: String,
    pub notes: String,
}

fn update_dir_from_env() -> Option<PathBuf> {
    let raw = std::env::var(ENV_UPDATE_DIR).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(PathBuf::from(trimmed))
}

fn valid_package_name(pkg: &str) -> bool {
    !pkg.is_empty()
        && pkg.contains('.')
        && !pkg.starts_with('.')
        && !pkg.ends_with('.')
        && pkg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
}

fn valid_apk_filename(name: &str) -> bool {
    !name.is_empty()
        && name.ends_with(".apk")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn normalize_sha256(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(s)
    } else {
        None
    }
}

pub(crate) fn load_update(dir: &Path) -> Result<Option<ResolvedUpdate>, String> {
    let manifest_path = dir.join("latest.json");
    if !manifest_path.exists() {
        return Ok(None);
    }
    let raw_bytes = std::fs::read(&manifest_path)
        .map_err(|e| format!("could not read latest.json: {e}"))?;
    let manifest: RawManifest = serde_json::from_slice(&raw_bytes)
        .map_err(|e| format!("invalid latest.json: {e}"))?;

    if !valid_package_name(&manifest.package_name) {
        return Err("invalid packageName in latest.json".into());
    }
    if manifest.version_code == 0 || manifest.version_name.trim().is_empty() {
        return Err("invalid versionCode or versionName in latest.json".into());
    }
    if !valid_apk_filename(&manifest.file) {
        return Err("invalid APK file name in latest.json".into());
    }
    let sha256 = normalize_sha256(&manifest.sha256)
        .ok_or_else(|| "invalid sha256 in latest.json".to_string())?;

    let canon_dir = std::fs::canonicalize(dir)
        .map_err(|e| format!("invalid update dir: {e}"))?;
    let candidate = dir.join(&manifest.file);
    let canon_apk = std::fs::canonicalize(&candidate)
        .map_err(|e| format!("APK file missing: {e}"))?;
    if !canon_apk.starts_with(&canon_dir) {
        return Err("APK path escapes update directory".into());
    }
    let meta = std::fs::metadata(&canon_apk)
        .map_err(|e| format!("could not stat APK: {e}"))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err("APK must be a non-empty regular file".into());
    }
    if let Some(expected_size) = manifest.size
        && expected_size != meta.len()
    {
        return Err(format!(
            "APK size mismatch: manifest says {expected_size}, file is {}",
            meta.len()
        ));
    }

    Ok(Some(ResolvedUpdate {
        package_name: manifest.package_name,
        version_code: manifest.version_code,
        version_name: manifest.version_name.trim().to_string(),
        file_name: manifest.file,
        apk_path: canon_apk,
        size: meta.len(),
        sha256,
        notes: manifest.notes.trim().to_string(),
    }))
}

pub async fn metadata(headers: HeaderMap) -> Res {
    crate::owner_request(&headers)?;
    let Some(dir) = update_dir_from_env() else {
        return Ok(axum::Json(json!({ "enabled": false })));
    };
    let resolved = tokio::task::spawn_blocking(move || load_update(&dir))
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("update check failed: {e}")))?;
    match resolved {
        Ok(Some(u)) => Ok(axum::Json(json!({
            "enabled": true,
            "packageName": u.package_name,
            "versionCode": u.version_code,
            "versionName": u.version_name,
            "size": u.size,
            "sha256": u.sha256,
            "notes": u.notes,
            "downloadUrl": "/api/app/android/apk",
        }))),
        Ok(None) => Ok(axum::Json(json!({ "enabled": false }))),
        Err(why) => {
            eprintln!("app_update: ignoring invalid update manifest: {why}");
            Ok(axum::Json(json!({ "enabled": false })))
        }
    }
}

pub async fn download_apk(headers: HeaderMap) -> Res<Response> {
    crate::owner_request(&headers)?;
    let Some(dir) = update_dir_from_env() else {
        return Err(not_found("Android update"));
    };
    let resolved = tokio::task::spawn_blocking(move || load_update(&dir))
        .await
        .map_err(|_| not_found("Android update"))?
        .map_err(|_| not_found("Android update"))?
        .ok_or_else(|| not_found("Android update"))?;

    let file = tokio::fs::File::open(&resolved.apk_path)
        .await
        .map_err(|_| not_found("Android update"))?;
    let body = crate::files::file_body(file, 0, resolved.size - 1);

    let mut resp = Response::new(body);
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.android.package-archive"),
    );
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from(resolved.size),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}\"",
        resolved.file_name
    )) {
        h.insert(header::CONTENT_DISPOSITION, disp);
    }
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn tmp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "zev-app-update-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn missing_manifest_returns_none() {
        let dir = tmp_dir("empty");
        assert!(load_update(&dir).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn valid_manifest_and_apk_loads() {
        let dir = tmp_dir("valid");
        let payload = b"PK\x03\x04fake-apk-bytes";
        let apk = dir.join("zevbot-1.0.64.apk");
        std::fs::write(&apk, payload).unwrap();
        let digest = Sha256::digest(payload);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        std::fs::write(
            dir.join("latest.json"),
            serde_json::to_vec(&json!({
                "packageName": "com.zevbot.app",
                "versionCode": 30000064,
                "versionName": "1.0.64",
                "file": "zevbot-1.0.64.apk",
                "size": payload.len(),
                "sha256": hex,
                "notes": "Bug fixes"
            }))
            .unwrap(),
        )
        .unwrap();

        let u = load_update(&dir).unwrap().expect("resolved update");
        assert_eq!(u.package_name, "com.zevbot.app");
        assert_eq!(u.version_code, 30000064);
        assert_eq!(u.size, payload.len() as u64);
        assert_eq!(u.sha256, hex);
        assert_eq!(u.notes, "Bug fixes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_path_traversal_and_size_mismatch() {
        let dir = tmp_dir("bad");
        std::fs::write(dir.join("ok.apk"), b"12345").unwrap();
        let fake_sha = "a".repeat(64);
        std::fs::write(
            dir.join("latest.json"),
            serde_json::to_vec(&json!({
                "packageName": "com.zevbot.app",
                "versionCode": 2,
                "versionName": "1.0.1",
                "file": "../evil.apk",
                "sha256": fake_sha,
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(load_update(&dir).is_err());

        std::fs::write(
            dir.join("latest.json"),
            serde_json::to_vec(&json!({
                "packageName": "com.zevbot.app",
                "versionCode": 2,
                "versionName": "1.0.1",
                "file": "ok.apk",
                "size": 999,
                "sha256": fake_sha,
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(load_update(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
