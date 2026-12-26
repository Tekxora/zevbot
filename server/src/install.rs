//! What is particular to one installation and belongs in no public code: words dictation should
//! know, bots whose computer stays on, preview recipes and hosts a preview must never reach.
//! All of it is optional and lives in `<data>/install.json` (see docs/configuration.md).
use serde::Deserialize;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static DATA: OnceLock<PathBuf> = OnceLock::new();

/// Called once at startup, before any request is served.
pub fn set_data_dir(dir: &Path) {
    let _ = DATA.set(dir.to_path_buf());
}

/// A file in the data folder; None in tests, which use fixtures instead.
pub fn data_file(name: &str) -> Option<PathBuf> {
    DATA.get().map(|d| d.join(name))
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Install {
    /// Names dictation tends to mishear: products, people, places.
    pub vocabulary: Vec<String>,
    /// Ids of bots whose computer is not stopped when idle, for long background renders.
    pub keep_computers: Vec<String>,
    /// Hosts a preview may never call, besides the connected websites.
    pub live_hosts: Vec<String>,
    /// How to preview particular repositories.
    pub previews: Vec<PreviewRecipe>,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct PreviewRecipe {
    /// owner/name; the working copy is /outputs/work/<name>.
    pub repository: String,
    /// Stub answers, such as {"GET /me": {...}}.
    pub fixtures: Map<String, Value>,
    /// Cookies the preview gateway adds, such as "session=preview".
    pub cookies: String,
    /// Added to the repository's code map.
    pub note: String,
}

impl PreviewRecipe {
    fn folder(&self) -> &str {
        self.repository.rsplit('/').next().unwrap_or("")
    }
}

#[cfg(not(test))]
pub fn load() -> Install {
    data_file("install.json")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).map_err(|e| eprintln!("install.json is not valid and is ignored: {e}")).ok())
        .unwrap_or_default()
}

#[cfg(test)]
pub fn load() -> Install {
    serde_json::from_value(serde_json::json!({
        "vocabulary": ["Acme"],
        "keepComputers": ["render-bot"],
        "previews": [{
            "repository": "acme-inc/Acme",
            "fixtures": {"GET /me": {"user": {"id": "preview-user"}}},
            "cookies": "session=zev-preview",
            "note": "## Preview\n- cwd /outputs/work/Acme/dashboard"
        }]
    }))
    .unwrap()
}

pub fn keeps_computer(bot: &str) -> bool {
    load().keep_computers.iter().any(|b| b == bot)
}

/// Keeps a bot's computer on when idle (bot templates that render in the background ask for it).
pub fn keep_computer(data_dir: &Path, bot: &str) -> Result<(), String> {
    let path = data_dir.join("install.json");
    let mut all: Value = match std::fs::read_to_string(&path) {
        Ok(s) => serde_json::from_str(&s).map_err(|_| "install.json is not valid JSON")?,
        Err(_) => serde_json::json!({}),
    };
    let list = all.as_object_mut().ok_or("install.json must hold an object")?.entry("keepComputers").or_insert_with(|| serde_json::json!([]));
    let list = list.as_array_mut().ok_or("keepComputers must be a list")?;
    if !list.iter().any(|b| b == bot) {
        list.push(bot.into());
        crate::vault::private_write(&path, serde_json::to_string_pretty(&all).unwrap_or_default().as_bytes())?;
    }
    Ok(())
}

pub fn preview_of_folder(cwd: &str) -> Option<PreviewRecipe> {
    let folder = cwd.strip_prefix("/outputs/work/")?.split('/').next()?.to_lowercase();
    load().previews.into_iter().find(|p| !p.folder().is_empty() && folder.starts_with(&p.folder().to_lowercase()))
}

pub fn preview_of_repository(repository: &str) -> Option<PreviewRecipe> {
    load().previews.into_iter().find(|p| p.repository.eq_ignore_ascii_case(repository))
}

/// Hosts that hold real user data: the connected websites and the owner's own list.
pub fn live_hosts() -> Vec<String> {
    let mut hosts: Vec<String> = crate::sites::all().into_iter().map(|s| s.domain).chain(load().live_hosts).map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty()).collect();
    hosts.sort();
    hosts.dedup();
    hosts
}
