//! Named multi-profile browser support (one per brand, client or purpose).
//!
//! - Stores profile metadata and the active profile id in `<data_dir>/browser-profiles.json`.
//! - Preserves existing logged-in Chrome profiles without moving or wiping data:
//!   the seeded `default` profile points directly to `<data_dir>/bots/<shared_owner>/browser`.
//! - Additional profiles get isolated Chrome `--user-data-dir` folders under
//!   `<data_dir>/browser-profiles/<slug>`.

use crate::{AppState, Res, bad};
use axum::Json;
use axum::extract::{Path as AxumPath, State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static IO: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub brands: Vec<String>,
    #[serde(default)]
    pub accounts: String,
    /// Path to Chrome `--user-data-dir` (absolute or relative to `data_dir`).
    pub dir: String,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileRegistry {
    pub active: String,
    pub profiles: Vec<BrowserProfile>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn registry_path(data_dir: &Path) -> PathBuf {
    data_dir.join("browser-profiles.json")
}

/// Sanitizes a profile slug to lowercase `[a-z0-9-]`.
pub fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

fn default_browser_owner(data_dir: &Path, fallback_bot: &str) -> String {
    let team = crate::team::load(data_dir);
    team.shared_browser
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| fallback_bot.to_string())
}

fn seeded_registry(data_dir: &Path, owner_bot: &str) -> ProfileRegistry {
    let _ = data_dir;
    let ts = now_ms();
    let default_dir = format!("bots/{owner_bot}/browser");
    ProfileRegistry {
        active: "default".into(),
        profiles: vec![BrowserProfile {
            id: "default".into(),
            name: "Default".into(),
            description: "The browser your bots use unless you pick another profile".into(),
            brands: vec![],
            accounts: String::new(),
            dir: default_dir,
            is_default: true,
            created_at: ts,
            updated_at: ts,
        }],
    }
}

fn save_locked(data_dir: &Path, reg: &ProfileRegistry) -> Result<(), String> {
    let path = registry_path(data_dir);
    let tmp = path.with_extension("json.tmp");
    let raw = serde_json::to_string_pretty(reg).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, raw).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// Loads (or seeds on first access) the named browser profile registry.
pub fn load(data_dir: &Path, fallback_bot: &str) -> ProfileRegistry {
    let _guard = IO.lock().unwrap();
    let path = registry_path(data_dir);
    if let Ok(raw) = std::fs::read_to_string(&path)
        && let Ok(mut reg) = serde_json::from_str::<ProfileRegistry>(&raw)
        && !reg.profiles.is_empty()
    {
        if !reg.profiles.iter().any(|p| p.id == reg.active) {
            reg.active = reg.profiles[0].id.clone();
        }
        return reg;
    }
    let owner = default_browser_owner(data_dir, fallback_bot);
    let reg = seeded_registry(data_dir, &owner);
    let _ = save_locked(data_dir, &reg);
    reg
}

/// Resolves a profile's Chrome `--user-data-dir` path on disk.
pub fn resolve_dir(data_dir: &Path, profile: &BrowserProfile) -> PathBuf {
    let p = Path::new(&profile.dir);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        data_dir.join(p)
    }
}

/// Returns the active profile and its resolved Chrome `--user-data-dir` path.
pub fn active_profile(data_dir: &Path, fallback_bot: &str) -> (BrowserProfile, PathBuf) {
    let reg = load(data_dir, fallback_bot);
    let prof = reg
        .profiles
        .iter()
        .find(|p| p.id == reg.active)
        .or_else(|| reg.profiles.first())
        .cloned()
        .unwrap_or_else(|| {
            let owner = default_browser_owner(data_dir, fallback_bot);
            seeded_registry(data_dir, &owner).profiles.remove(0)
        });
    let dir = resolve_dir(data_dir, &prof);
    let _ = std::fs::create_dir_all(&dir);
    (prof, dir)
}

/// Finds a profile by exact id/slug or case-insensitive name.
pub fn find_profile<'a>(reg: &'a ProfileRegistry, query: &str) -> Option<&'a BrowserProfile> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let slug = sanitize_slug(q);
    reg.profiles
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(q) || p.id == slug || p.name.eq_ignore_ascii_case(q))
}

pub fn create(
    data_dir: &Path,
    fallback_bot: &str,
    name: &str,
    id_override: Option<&str>,
    description: &str,
    brands: Vec<String>,
    accounts: &str,
) -> Result<BrowserProfile, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Profile name is required".into());
    }
    let slug = sanitize_slug(id_override.unwrap_or(name));
    if slug.is_empty() {
        return Err("Profile id must contain letters or numbers".into());
    }
    let _guard = IO.lock().unwrap();
    let path = registry_path(data_dir);
    let mut reg = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<ProfileRegistry>(&s).ok())
        .filter(|r| !r.profiles.is_empty())
        .unwrap_or_else(|| seeded_registry(data_dir, &default_browser_owner(data_dir, fallback_bot)));

    if reg.profiles.iter().any(|p| p.id == slug) {
        return Err(format!("Browser profile '{slug}' already exists"));
    }
    let rel_dir = format!("browser-profiles/{slug}");
    let abs_dir = data_dir.join(&rel_dir);
    std::fs::create_dir_all(&abs_dir).map_err(|e| e.to_string())?;
    let ts = now_ms();
    let prof = BrowserProfile {
        id: slug,
        name: name.chars().take(60).collect(),
        description: description.trim().chars().take(240).collect(),
        brands: brands
            .into_iter()
            .map(|b| b.trim().to_string())
            .filter(|b| !b.is_empty())
            .take(10)
            .collect(),
        accounts: accounts.trim().chars().take(160).collect(),
        dir: rel_dir,
        is_default: false,
        created_at: ts,
        updated_at: ts,
    };
    reg.profiles.push(prof.clone());
    save_locked(data_dir, &reg)?;
    Ok(prof)
}

pub fn update(
    data_dir: &Path,
    fallback_bot: &str,
    id: &str,
    name: Option<&str>,
    description: Option<&str>,
    brands: Option<Vec<String>>,
    accounts: Option<&str>,
) -> Result<BrowserProfile, String> {
    let _guard = IO.lock().unwrap();
    let path = registry_path(data_dir);
    let mut reg = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<ProfileRegistry>(&s).ok())
        .filter(|r| !r.profiles.is_empty())
        .unwrap_or_else(|| seeded_registry(data_dir, &default_browser_owner(data_dir, fallback_bot)));

    let Some(prof) = reg.profiles.iter_mut().find(|p| p.id == id) else {
        return Err(format!("Browser profile '{id}' not found"));
    };
    if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
        prof.name = n.chars().take(60).collect();
    }
    if let Some(d) = description {
        prof.description = d.trim().chars().take(240).collect();
    }
    if let Some(b) = brands {
        prof.brands = b
            .into_iter()
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .take(10)
            .collect();
    }
    if let Some(a) = accounts {
        prof.accounts = a.trim().chars().take(160).collect();
    }
    prof.updated_at = now_ms();
    let out = prof.clone();
    save_locked(data_dir, &reg)?;
    Ok(out)
}

pub fn delete(data_dir: &Path, fallback_bot: &str, id: &str) -> Result<(), String> {
    let _guard = IO.lock().unwrap();
    let path = registry_path(data_dir);
    let mut reg = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<ProfileRegistry>(&s).ok())
        .filter(|r| !r.profiles.is_empty())
        .unwrap_or_else(|| seeded_registry(data_dir, &default_browser_owner(data_dir, fallback_bot)));

    let Some(pos) = reg.profiles.iter().position(|p| p.id == id) else {
        return Err(format!("Browser profile '{id}' not found"));
    };
    if reg.profiles[pos].is_default {
        return Err("Cannot delete the default browser profile".into());
    }
    if reg.active == id {
        return Err("Switch to another profile before deleting the active profile".into());
    }
    reg.profiles.remove(pos);
    save_locked(data_dir, &reg)?;
    Ok(())
}

pub fn set_active(data_dir: &Path, fallback_bot: &str, query: &str) -> Result<(BrowserProfile, bool), String> {
    let _guard = IO.lock().unwrap();
    let path = registry_path(data_dir);
    let mut reg = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<ProfileRegistry>(&s).ok())
        .filter(|r| !r.profiles.is_empty())
        .unwrap_or_else(|| seeded_registry(data_dir, &default_browser_owner(data_dir, fallback_bot)));

    let Some(prof) = find_profile(&reg, query).cloned() else {
        let names = reg
            .profiles
            .iter()
            .map(|p| p.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("Browser profile '{query}' not found. Available: {names}"));
    };
    let changed = reg.active != prof.id;
    if changed {
        reg.active = prof.id.clone();
        save_locked(data_dir, &reg)?;
    }
    let dir = resolve_dir(data_dir, &prof);
    let _ = std::fs::create_dir_all(&dir);
    Ok((prof, changed))
}

pub fn registry_json(data_dir: &Path, fallback_bot: &str) -> Value {
    let reg = load(data_dir, fallback_bot);
    let items: Vec<Value> = reg
        .profiles
        .iter()
        .map(|p| {
            let dir = resolve_dir(data_dir, p);
            let initialized = dir.join("Default").exists() || dir.join("Local State").exists();
            json!({
                "id": p.id,
                "name": p.name,
                "description": p.description,
                "brands": p.brands,
                "accounts": p.accounts,
                "isDefault": p.is_default,
                "active": p.id == reg.active,
                "initialized": initialized,
                "createdAt": p.created_at,
                "updatedAt": p.updated_at,
            })
        })
        .collect();
    json!({
        "active": reg.active,
        "profiles": items,
    })
}

fn primary_bot_id(app: &AppState) -> String {
    let bots = app.db.bots();
    bots.iter()
        .find(|b| b.primary)
        .or_else(|| bots.first())
        .map(|b| b.id.clone())
        .unwrap_or_else(|| "default".into())
}

/// Switches the active browser profile cleanly: closes any running browser on the shared screen
/// so Chrome flushes cookies/state, updates `browser-profiles.json`, and optionally opens a
/// fresh browser window on the live screen so the owner can sign in immediately.
pub async fn switch_active_runtime(
    app: &AppState,
    bot_id: &str,
    query: &str,
    launch_url: Option<&str>,
) -> Result<Value, String> {
    let owner = crate::team::browser_owner(app, bot_id);
    let (prof, changed) = set_active(&app.cfg.data_dir, &owner, query)?;
    if changed {
        let _ = crate::broker::close_browser_session(app, &owner).await;
        app.send(json!({ "type": "workspace", "area": "browser_profiles", "active": prof.id }));
    }
    if let Some(url) = launch_url.filter(|u| !u.trim().is_empty()) {
        let _ = crate::broker::open_browser_url_for_owner(app, &owner, url).await;
    }
    Ok(json!({
        "ok": true,
        "switched": changed,
        "active": prof.id,
        "profile": {
            "id": prof.id,
            "name": prof.name,
            "description": prof.description,
            "brands": prof.brands,
            "accounts": prof.accounts,
            "isDefault": prof.is_default,
        }
    }))
}

// ---------------------------------------------------------------------------------------------
// REST API Handlers

pub async fn api_list(State(app): State<AppState>) -> Res {
    let bot = primary_bot_id(&app);
    Ok(Json(registry_json(&app.cfg.data_dir, &bot)))
}

pub async fn api_create(State(app): State<AppState>, Json(v): Json<Value>) -> Res {
    let bot = primary_bot_id(&app);
    let name = v["name"].as_str().unwrap_or("");
    let id = v["id"].as_str().filter(|s| !s.trim().is_empty());
    let desc = v["description"].as_str().unwrap_or("");
    let accounts = v["accounts"].as_str().unwrap_or("");
    let brands = v["brands"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    let prof = create(&app.cfg.data_dir, &bot, name, id, desc, brands, accounts).map_err(bad)?;
    app.send(json!({ "type": "workspace", "area": "browser_profiles" }));
    Ok(Json(json!({ "ok": true, "profile": prof })))
}

pub async fn api_update(
    State(app): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(v): Json<Value>,
) -> Res {
    let bot = primary_bot_id(&app);
    let brands = v["brands"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect());
    let prof = update(
        &app.cfg.data_dir,
        &bot,
        &id,
        v["name"].as_str(),
        v["description"].as_str(),
        brands,
        v["accounts"].as_str(),
    )
    .map_err(bad)?;
    app.send(json!({ "type": "workspace", "area": "browser_profiles" }));
    Ok(Json(json!({ "ok": true, "profile": prof })))
}

pub async fn api_delete(State(app): State<AppState>, AxumPath(id): AxumPath<String>) -> Res {
    let bot = primary_bot_id(&app);
    delete(&app.cfg.data_dir, &bot, &id).map_err(bad)?;
    app.send(json!({ "type": "workspace", "area": "browser_profiles" }));
    Ok(Json(json!({ "ok": true })))
}

pub async fn api_switch(
    State(app): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Res {
    let bot = primary_bot_id(&app);
    let launch = body
        .as_ref()
        .and_then(|Json(v)| v["launch"].as_bool())
        .unwrap_or(false);
    let launch_url = if launch {
        Some(
            body.as_ref()
                .and_then(|Json(v)| v["url"].as_str())
                .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                .unwrap_or("https://www.google.com"),
        )
    } else {
        None
    };
    let out = switch_active_runtime(&app, &bot, &id, launch_url)
        .await
        .map_err(bad)?;
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_default_and_crud_profiles_without_touching_existing_dir() {
        let dir = std::env::temp_dir().join(format!("zev-prof-test-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();

        let reg = load(&dir, "df4e7988");
        assert_eq!(reg.active, "default");
        assert_eq!(reg.profiles.len(), 1);
        create(&dir, "df4e7988", "Research", None, "", vec![], "").unwrap();
        assert_eq!(reg.profiles[0].dir, "bots/df4e7988/browser");

        let created = create(
            &dir,
            "df4e7988",
            "Client X",
            None,
            "Client X accounts",
            vec!["clientx.com".into()],
            "client@x.com",
        )
        .unwrap();
        assert_eq!(created.id, "client-x");
        assert!(dir.join("browser-profiles/client-x").is_dir());

        let (switched, changed) = set_active(&dir, "df4e7988", "research").unwrap();
        assert!(changed);
        assert_eq!(switched.id, "research");

        assert!(delete(&dir, "df4e7988", "default").is_err());
        assert!(delete(&dir, "df4e7988", "research").is_err());

        assert!(delete(&dir, "df4e7988", "client-x").is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
