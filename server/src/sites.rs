//! The owner's own websites that ZevBot writes for. Each has an id, a domain and a Content API
//! (docs/content-api.md). They live in `<data>/content-sites.json`, are added in Settings, and
//! their tokens never reach the model or the browser.
//!
//! `{"shop": {"api": "https://shop.example/api/content/v1", "token": "…", "name": "Shop",
//!   "domain": "shop.example", "author": "Shop Team", "color": "#4f7cff", "scheduling": true}}`
//! Only `api` and `token` are required.
use crate::{ApiError, AppState, Res, bad, owner_request};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use serde_json::{Map, Value, json};

const FILE: &str = "content-sites.json";
const COLORS: &[&str] = &["#4f7cff", "#10b981", "#f59e0b", "#a855f7", "#ef4444", "#14b8a6"];
static IO: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub author: String,
    pub color: String,
    /// The website keeps drafts and publishes scheduled posts itself.
    pub scheduling: bool,
    pub api: String,
    pub token: String,
}

/// app.shop.example and www.shop.example belong to shop.example.
fn domain_of(api: &str) -> String {
    let host = api.split("://").nth(1).unwrap_or(api).split(['/', ':', '?']).next().unwrap_or("").to_lowercase();
    ["app.", "api.", "www."].iter().find_map(|p| host.strip_prefix(p)).filter(|h| h.contains('.')).unwrap_or(&host).to_string()
}

fn title(id: &str) -> String {
    id.split('-')
        .filter(|w| !w.is_empty())
        .map(|w| w[..1].to_uppercase() + &w[1..])
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse(all: &Map<String, Value>) -> Vec<Site> {
    all.iter()
        .filter(|(id, v)| valid_id(id) && v.is_object())
        .enumerate()
        .map(|(i, (id, v))| {
            let text = |k: &str| v[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            let api = text("api").unwrap_or_default().trim_end_matches('/').to_string();
            let name = text("name").unwrap_or_else(|| title(id));
            Site {
                domain: text("domain").map(|d| d.to_lowercase()).unwrap_or_else(|| domain_of(&api)),
                author: text("author").unwrap_or_else(|| format!("{name} Team")),
                color: text("color").unwrap_or_else(|| COLORS[i % COLORS.len()].into()),
                scheduling: v["scheduling"] == true,
                token: text("token").unwrap_or_default(),
                id: id.clone(),
                name,
                api,
            }
        })
        .collect()
}

#[cfg(not(test))]
pub fn all() -> Vec<Site> {
    crate::install::data_file(FILE).map(|p| parse(&read(&p).unwrap_or_default())).unwrap_or_default()
}

#[cfg(test)]
pub fn all() -> Vec<Site> {
    let v = json!({
        "acme": {"api": "https://app.acme.example/api/content/v1", "token": "t1", "scheduling": true},
        "beacon": {"api": "https://beacon.example/api/content/v1", "token": "t2"}
    });
    parse(v.as_object().unwrap())
}

fn read(path: &std::path::Path) -> Result<Map<String, Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(s) => serde_json::from_str(&s).map_err(|_| format!("{FILE} is not valid JSON")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(_) => Err(format!("Cannot read {FILE}")),
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id != "all" && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The site with this id, name or domain.
pub fn find(key: &str) -> Option<Site> {
    let key = key.trim().to_lowercase();
    all().into_iter().find(|s| s.id == key || s.domain == key || s.name.to_lowercase() == key)
}

pub fn ids() -> Vec<String> {
    all().into_iter().map(|s| s.id).collect()
}

/// "shop (shop.example), blog (blog.example)", for tool descriptions and errors.
pub fn listed() -> String {
    let all: Vec<String> = all().into_iter().map(|s| format!("{} ({})", s.id, s.domain)).collect();
    if all.is_empty() { "none connected yet; the owner adds one in Settings, Websites".into() } else { all.join(", ") }
}

/// The JSON schema of a tool's `site` field. No enum without sites: an empty one is not valid.
pub fn schema(extra: &[&str]) -> Value {
    let mut ids = ids();
    if ids.is_empty() {
        return json!({"type": "string"});
    }
    ids.extend(extra.iter().map(|s| s.to_string()));
    json!({"type": "string", "enum": ids})
}

/// Whether a host belongs to the site, or to any connected site when none is named.
pub fn owns(site: Option<&str>, host: &str) -> bool {
    let within = |s: &Site| !s.domain.is_empty() && (host == s.domain || host.ends_with(&format!(".{}", s.domain)));
    let all = all();
    match site.and_then(|k| all.iter().find(|s| s.id == k)) {
        Some(s) => within(s),
        None => all.iter().any(within),
    }
}

/// What the web and phone apps may know: never the token.
fn view(s: &Site) -> Value {
    json!({"id": s.id, "name": s.name, "domain": s.domain, "author": s.author, "color": s.color, "scheduling": s.scheduling, "api": s.api, "connected": !s.token.is_empty()})
}

pub fn views() -> Vec<Value> {
    all().iter().map(view).collect()
}

pub async fn list() -> Res {
    Ok(Json(json!({"sites": views()})))
}

fn apply(all: &mut Map<String, Value>, id: &str, v: &Value) -> Result<(), String> {
    if !valid_id(id) {
        return Err("The id may hold lowercase letters, digits and hyphens".into());
    }
    let mut site = all.get(id).and_then(Value::as_object).cloned().unwrap_or_default();
    for (key, max) in [("api", 300), ("token", 2000), ("name", 60), ("domain", 180), ("author", 80), ("color", 7)] {
        let Some(text) = v[key].as_str().map(str::trim) else { continue };
        if text.len() > max || text.chars().any(char::is_control) {
            return Err(format!("{key} is too long or has characters that are not allowed"));
        }
        match key {
            // An empty token field in the form keeps the saved one.
            "token" if text.is_empty() => {}
            "api" if !text.starts_with("https://") => return Err("The API address must start with https://".into()),
            "color" if !text.is_empty() && !(text.len() == 7 && text.starts_with('#') && text[1..].bytes().all(|b| b.is_ascii_hexdigit())) => return Err("Give the color as #rrggbb".into()),
            "domain" => {
                let host = text.split("://").last().unwrap_or("").split('/').next().unwrap_or("").trim_start_matches("www.").to_lowercase();
                site.insert(key.into(), json!(host));
            }
            _ => {
                // A token belongs to the address it was given for: never send it to another one.
                if key == "api" && site.get("api").is_some_and(|old| old.as_str() != Some(text)) && v["token"].as_str().is_none_or(|t| t.trim().is_empty()) {
                    return Err("Give the token again when the API address changes".into());
                }
                site.insert(key.into(), json!(text));
            }
        }
    }
    if let Some(on) = v["scheduling"].as_bool() {
        site.insert("scheduling".into(), json!(on));
    }
    if ["api", "token"].iter().any(|k| site.get(*k).and_then(Value::as_str).is_none_or(str::is_empty)) {
        return Err("A website needs its API address and token".into());
    }
    all.insert(id.into(), Value::Object(site));
    Ok(())
}

fn change(app: &AppState, f: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>) -> Result<(), String> {
    let _one = IO.lock().unwrap();
    let path = app.cfg.data_dir.join(FILE);
    let mut all = read(&path)?;
    f(&mut all)?;
    let bytes = serde_json::to_vec_pretty(&all).map_err(|_| "Cannot save the website")?;
    crate::vault::private_write(&path, &bytes)?;
    crate::article_planner::sites_changed();
    app.send(json!({"type": "workspace", "area": "articles"}));
    Ok(())
}

pub async fn put(State(app): State<AppState>, headers: HeaderMap, Path(id): Path<String>, Json(v): Json<Value>) -> Res {
    owner_request(&headers)?;
    change(&app, |all| apply(all, &id, &v)).map_err(bad)?;
    list().await
}

pub async fn remove(State(app): State<AppState>, headers: HeaderMap, Path(id): Path<String>) -> Res {
    owner_request(&headers)?;
    let mut found = false;
    change(&app, |all| {
        found = all.remove(&id).is_some();
        Ok(())
    })
    .map_err(bad)?;
    if !found {
        return Err(ApiError(StatusCode::NOT_FOUND, "Website not found".into()));
    }
    list().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_entry_gets_its_name_domain_and_author() {
        let s = find("acme").unwrap();
        assert_eq!((s.domain.as_str(), s.name.as_str(), s.author.as_str(), s.scheduling), ("acme.example", "Acme", "Acme Team", true));
        assert_eq!(find("beacon.example").unwrap().id, "beacon");
        assert!(find("other").is_none());
        assert!(owns(Some("acme"), "app.acme.example") && !owns(Some("acme"), "notacme.example") && !owns(Some("acme"), "beacon.example"));
        assert!(owns(None, "beacon.example") && !owns(None, "acme.example.evil.net"));
        assert!(!views()[0].to_string().contains("t1"), "the token stays on the server");
    }

    #[test]
    fn a_saved_token_never_goes_to_a_new_address() {
        let mut all = Map::new();
        assert!(apply(&mut all, "shop", &json!({"api": "https://shop.example/api"})).is_err());
        apply(&mut all, "shop", &json!({"api": "https://shop.example/api", "token": "a", "domain": "https://www.shop.example/"})).unwrap();
        assert_eq!(all["shop"]["domain"], "shop.example");
        apply(&mut all, "shop", &json!({"api": "https://shop.example/api", "token": "", "name": "My Shop"})).unwrap();
        assert_eq!(all["shop"]["token"], "a");
        assert!(apply(&mut all, "shop", &json!({"api": "https://evil.example/api"})).is_err());
        assert!(apply(&mut all, "shop", &json!({"api": "http://shop.example/api", "token": "b"})).is_err());
        assert!(apply(&mut all, "../x", &json!({"api": "https://x.example", "token": "b"})).is_err());
    }
}
