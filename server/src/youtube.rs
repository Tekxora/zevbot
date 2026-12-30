//! YouTube Data API v3 OAuth connect, resumable video/Shorts upload, and channel/video stats (Phase 2).
//!
//! Follows the same sealed-token model as `meta.rs` and `gmail.rs`: tokens stay encrypted in
//! `<data_dir>/youtube.json` via `vault::seal` and never reach any bot or model.

use crate::{ApiError, AppState, Res, bad, owner_auth, owner_request, vault};
use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

const COOKIE: &str = "zev_youtube_oauth";
const SCOPES: &[&str] = &[
    "https://www.googleapis.com/auth/youtube.upload",
    "https://www.googleapis.com/auth/youtube.force-ssl",
    "https://www.googleapis.com/auth/youtube.readonly",
    "https://www.googleapis.com/auth/yt-analytics.readonly",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Channel {
    id: String,
    title: String,
    handle: String,
}

impl Channel {
    fn key(&self) -> String {
        format!("youtube:channel:{}", self.id)
    }

    fn url(&self) -> String {
        if self.handle.starts_with('@') {
            format!("https://www.youtube.com/{}", self.handle)
        } else {
            format!("https://www.youtube.com/channel/{}", self.id)
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Credentials {
    client_id: String,
    client_secret: String,
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    granted: Vec<String>,
    channels: Vec<Channel>,
}

struct Pending {
    session: String,
    expires: u64,
    client_id: String,
}

static PENDING: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
static IO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn pending() -> &'static Mutex<HashMap<String, Pending>> {
    PENDING.get_or_init(Default::default)
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| "Cannot create YouTube HTTP client".into())
}

fn load(data: &Path) -> Result<Credentials, String> {
    let path = data.join("youtube.json");
    let mut c = if !path.exists() {
        Credentials::default()
    } else {
        let sealed: vault::Sealed =
            serde_json::from_slice(&std::fs::read(path).map_err(|_| "Cannot read YouTube connection")?)
                .map_err(|_| "Invalid YouTube connection")?;
        serde_json::from_slice(&vault::unseal(data, "youtube-oauth", &sealed)?)
            .map_err(|_| "Invalid YouTube configuration".to_string())?
    };
    if (c.client_id.is_empty() || c.client_secret.is_empty())
        && let Some((id, sec)) = crate::integrations::google_oauth(data)
    {
        c.client_id = id;
        c.client_secret = sec;
    }
    Ok(c)
}

fn save(data: &Path, c: &Credentials) -> Result<(), String> {
    let sealed = vault::seal(
        data,
        "youtube-oauth",
        &serde_json::to_vec(c).map_err(|_| "Cannot encode YouTube connection")?,
    )?;
    vault::private_write(
        &data.join("youtube.json"),
        &serde_json::to_vec(&sealed).map_err(|_| "Cannot encode YouTube connection")?,
    )
}

fn origin() -> Option<String> {
    std::env::var("ZEV_OWNER_ORIGIN")
        .ok()
        .and_then(|s| vault::origin(&s).ok())
}

fn redirect_uri() -> Result<String, ApiError> {
    origin()
        .map(|o| format!("{o}/oauth/youtube/callback"))
        .ok_or_else(|| bad("Configure the owner's HTTPS origin first"))
}

pub fn connected(data: &Path) -> bool {
    load(data).is_ok_and(|c| !c.refresh_token.is_empty() || !c.access_token.is_empty())
}

pub fn parse_channel_key(api: &str) -> Option<&str> {
    api.strip_prefix("youtube:channel:").filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------------------------
// HTTP: /api/connections/youtube

pub async fn status(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let c = {
        let _guard = IO.lock().await;
        load(&app.cfg.data_dir).map_err(bad)?
    };
    let linked = crate::planner::api_profiles(&app.db.conn());
    let channels: Vec<Value> = c
        .channels
        .iter()
        .map(|ch| {
            let key = ch.key();
            json!({
                "key": key,
                "id": ch.id,
                "title": ch.title,
                "handle": ch.handle,
                "url": ch.url(),
                "linked": linked.iter().filter(|l| l["api"] == key.as_str()).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Json(json!({
        "configured": !c.client_id.is_empty(),
        "connected": !c.refresh_token.is_empty() || !c.access_token.is_empty(),
        "clientId": c.client_id,
        "channels": channels,
        "scopes": SCOPES,
        "redirectUri": redirect_uri().ok(),
    })))
}

pub async fn configure(State(app): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let id = body["clientId"].as_str().unwrap_or("").trim();
    let secret = body["clientSecret"].as_str().unwrap_or("").trim();
    if id.len() < 10 || id.len() > 256 || !id.contains(".apps.googleusercontent.com") {
        return Err(bad("Enter a valid Google OAuth Client ID (*.apps.googleusercontent.com)"));
    }
    let old = load(&app.cfg.data_dir).map_err(bad)?;
    let secret = if secret.is_empty() && old.client_id == id {
        old.client_secret.clone()
    } else {
        secret.to_string()
    };
    if secret.is_empty() || secret.len() > 256 {
        return Err(bad("Enter the Google OAuth Client Secret"));
    }
    let c = if old.client_id == id && old.client_secret == secret {
        old
    } else {
        Credentials {
            client_id: id.into(),
            client_secret: secret,
            ..Default::default()
        }
    };
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    pending().lock().unwrap().clear();
    Ok(Json(json!({ "ok": true })))
}

pub async fn connect(State(app): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    owner_request(&headers)?;
    if !owner_auth::enabled() || !owner_auth::authorized(&headers, true) {
        return Err(bad("Complete owner Authenticator setup first"));
    }
    let _guard = IO.lock().await;
    let c = load(&app.cfg.data_dir).map_err(bad)?;
    if c.client_id.is_empty() {
        return Err(bad("Save the Google OAuth Client ID and secret first"));
    }
    let state = owner_auth::token();
    let mut url = reqwest::Url::parse("https://accounts.google.com/o/oauth2/v2/auth").unwrap();
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("client_id", &c.client_id)
            .append_pair("redirect_uri", &redirect_uri()?)
            .append_pair("response_type", "code")
            .append_pair("scope", &SCOPES.join(" "))
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent")
            .append_pair("state", &state);
    }
    let mut states = pending().lock().unwrap();
    states.retain(|_, p| p.expires > owner_auth::now());
    if states.len() >= 16 {
        return Err(bad("Too many pending YouTube connections"));
    }
    states.insert(
        state.clone(),
        Pending {
            session: owner_auth::session_id(&headers).unwrap_or_default(),
            expires: owner_auth::now() + 600,
            client_id: c.client_id,
        },
    );
    let mut r = Json(json!({ "url": url.as_str() })).into_response();
    r.headers_mut().insert(
        header::SET_COOKIE,
        owner_auth::set_cookie(COOKIE, &state, 600, "Lax").parse().unwrap(),
    );
    Ok(r)
}

#[derive(Deserialize)]
pub struct Callback {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

pub async fn callback(State(app): State<AppState>, headers: HeaderMap, Query(q): Query<Callback>) -> Response {
    let result = complete(&app, &headers, q).await;
    let body = match &result {
        Ok(()) => "YouTube is connected. You can close this window and return to ZevBot to link your channel to a brand.".to_string(),
        Err(e) => format!(
            "YouTube connection was not completed: {}. Return to ZevBot and start Connect again.",
            e.replace('<', "").replace('&', "and")
        ),
    };
    let mut r = (
        if result.is_ok() { StatusCode::OK } else { StatusCode::BAD_REQUEST },
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        format!(r#"<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex,nofollow"><title>ZevBot</title><style>body{{background:#171716;color:#f5f5f5;font:18px system-ui;max-width:34rem;margin:18vh auto;padding:24px;line-height:1.6}}a{{color:inherit}}</style><p>{body}</p><a href="/app">Return to ZevBot</a>"#),
    )
        .into_response();
    r.headers_mut().insert(
        header::SET_COOKIE,
        owner_auth::set_cookie(COOKIE, "", 0, "Lax").parse().unwrap(),
    );
    r
}

async fn complete(app: &AppState, headers: &HeaderMap, q: Callback) -> Result<(), String> {
    let state = q.state.filter(|s| s.len() == 64).ok_or("the sign-in state is missing")?;
    if !owner_auth::cookie(headers, COOKIE).is_some_and(|v| crate::same(v.as_bytes(), state.as_bytes())) {
        return Err("this browser did not start the connection".into());
    }
    let p = pending()
        .lock()
        .unwrap()
        .remove(&state)
        .filter(|p| p.expires > owner_auth::now() && owner_auth::authorized_id(&p.session, true))
        .ok_or("the connection expired")?;
    if q.error.is_some() {
        return Err("Google sign-in was cancelled or declined".into());
    }
    let code = q.code.filter(|s| s.len() < 4096).ok_or("Google sent no code")?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir)?;
    if c.client_id != p.client_id {
        return Err("the Google OAuth client changed during sign-in".into());
    }
    let redirect = redirect_uri().map_err(|_| "the redirect address is not set")?;
    let resp = client()?
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("code", code.as_str()),
            ("client_id", c.client_id.as_str()),
            ("client_secret", c.client_secret.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await
        .map_err(|_| "Google OAuth could not be reached")?;
    let ok = resp.status().is_success();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !ok || v["access_token"].as_str().is_none() {
        let m = v["error_description"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .unwrap_or("Google rejected the OAuth code");
        return Err(m.chars().take(200).collect());
    }
    c.access_token = v["access_token"].as_str().unwrap_or("").into();
    if let Some(rt) = v["refresh_token"].as_str().filter(|s| !s.is_empty()) {
        c.refresh_token = rt.into();
    }
    c.expires_at = v["expires_in"].as_u64().map(|s| owner_auth::now() + s).unwrap_or(0);
    c.granted = v["scope"]
        .as_str()
        .map(|s| s.split_whitespace().map(String::from).collect())
        .unwrap_or_default();
    refresh_channels(&mut c).await?;
    save(&app.cfg.data_dir, &c)
}

async fn ensure_token(data: &Path) -> Result<Credentials, String> {
    let _guard = IO.lock().await;
    let mut c = load(data)?;
    if c.access_token.is_empty() && c.refresh_token.is_empty() {
        return Err("YouTube is not connected".into());
    }
    if c.expires_at > 0 && owner_auth::now() + 120 >= c.expires_at && !c.refresh_token.is_empty() {
        let resp = client()?
            .post("https://oauth2.googleapis.com/token")
            .form(&[
                ("client_id", c.client_id.as_str()),
                ("client_secret", c.client_secret.as_str()),
                ("refresh_token", c.refresh_token.as_str()),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .map_err(|_| "Google OAuth refresh failed")?;
        if resp.status().is_success() {
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            if let Some(tok) = v["access_token"].as_str().filter(|s| !s.is_empty()) {
                c.access_token = tok.into();
                c.expires_at = v["expires_in"].as_u64().map(|s| owner_auth::now() + s).unwrap_or(0);
                let _ = save(data, &c);
            }
        }
    }
    Ok(c)
}

async fn refresh_channels(c: &mut Credentials) -> Result<(), String> {
    let resp = client()?
        .get("https://www.googleapis.com/youtube/v3/channels")
        .bearer_auth(&c.access_token)
        .query(&[("part", "snippet"), ("mine", "true"), ("maxResults", "25")])
        .send()
        .await
        .map_err(|_| "YouTube API could not be reached")?;
    if !resp.status().is_success() {
        return Err(format!("YouTube channels request returned {}", resp.status()));
    }
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    c.channels = v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let id = item["id"].as_str()?.to_string();
            let title: String = item["snippet"]["title"].as_str().unwrap_or(&id).chars().take(120).collect();
            let handle: String = item["snippet"]["customUrl"]
                .as_str()
                .unwrap_or(&title)
                .chars()
                .take(80)
                .collect();
            Some(Channel { id, title, handle })
        })
        .collect();
    Ok(())
}

pub async fn refresh(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let mut c = ensure_token(&app.cfg.data_dir).await.map_err(bad)?;
    refresh_channels(&mut c).await.map_err(|e| bad(format!("YouTube: {e}")))?;
    let _guard = IO.lock().await;
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    Ok(Json(json!({ "ok": true, "channels": c.channels.len() })))
}

pub async fn disconnect(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir).map_err(bad)?;
    c.access_token.clear();
    c.refresh_token.clear();
    c.expires_at = 0;
    c.channels.clear();
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn link(State(app): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Res {
    owner_request(&headers)?;
    let key = body["key"].as_str().unwrap_or("");
    let brand = body["brandId"].as_str().unwrap_or("");
    let _guard = IO.lock().await;
    let c = load(&app.cfg.data_dir).map_err(bad)?;
    let ch = c
        .channels
        .iter()
        .find(|a| a.key() == key)
        .ok_or_else(|| bad("YouTube channel not found"))?;
    let id = crate::planner::link_api_profile(&app, brand, "youtube", &ch.handle, &ch.url(), key).map_err(bad)?;
    Ok(Json(json!({ "ok": true, "profileId": id })))
}

// ---------------------------------------------------------------------------------------------
// Resumable Upload & Stats

pub enum Outcome {
    Posted { url: String, external_id: String },
    Browser(String),
    Failed(String),
}

fn api_base() -> String {
    #[cfg(test)]
    if let Some(u) = tests::API_BASE.with(|b| b.borrow().clone()) {
        return u;
    }
    "https://www.googleapis.com".to_string()
}

pub fn parse_tags(v: &Value) -> Vec<String> {
    let mut out = vec![];
    let mut total_chars = 0usize;
    let push_tag = |raw: &str, out: &mut Vec<String>, total: &mut usize| {
        let t = raw.trim().trim_start_matches('#').trim();
        if t.is_empty() || out.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            return;
        }
        let len = t.chars().count();
        if *total + len > 480 || out.len() >= 50 {
            return;
        }
        *total += len + 1;
        out.push(t.to_string());
    };
    if let Some(arr) = v.as_array() {
        for item in arr {
            if let Some(s) = item.as_str() {
                push_tag(s, &mut out, &mut total_chars);
            }
        }
    } else if let Some(s) = v.as_str() {
        for part in s.split(',') {
            push_tag(part, &mut out, &mut total_chars);
        }
    }
    out
}

pub fn build_upload_metadata(title: &str, caption: &str) -> Value {
    build_upload_metadata_with_settings(title, caption, &json!({}))
}

pub fn build_upload_metadata_with_settings(title: &str, caption: &str, settings: &Value) -> Value {
    let clean_title: String = if title.trim().is_empty() {
        caption.lines().next().unwrap_or("New video").trim().chars().take(100).collect()
    } else {
        title.trim().chars().take(100).collect()
    };
    let category = settings["categoryId"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or("22");
    let mut snippet = json!({
        "title": clean_title,
        "description": caption.chars().take(5000).collect::<String>(),
        "categoryId": category,
    });
    let tags = parse_tags(&settings["tags"]);
    if !tags.is_empty() {
        snippet["tags"] = json!(tags);
    }
    if let Some(lang) = settings["defaultLanguage"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        snippet["defaultLanguage"] = json!(lang.chars().take(20).collect::<String>());
    }
    if let Some(alang) = settings["defaultAudioLanguage"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        snippet["defaultAudioLanguage"] = json!(alang.chars().take(20).collect::<String>());
    }

    let publish_at = settings["publishAt"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let mut privacy = match settings["privacyStatus"].as_str().map(str::trim) {
        Some("public") => "public",
        Some("unlisted") => "unlisted",
        Some("private") => "private",
        _ => "public",
    };
    // YouTube Data API v3 requires privacyStatus="private" when publishAt is specified.
    if publish_at.is_some() {
        privacy = "private";
    }
    let made_for_kids = settings["selfDeclaredMadeForKids"].as_bool().unwrap_or(false);
    let mut status = json!({
        "privacyStatus": privacy,
        "selfDeclaredMadeForKids": made_for_kids,
    });
    if let Some(ai) = settings["containsSyntheticMedia"].as_bool() {
        status["containsSyntheticMedia"] = json!(ai);
    }
    if let Some(lic) = settings["license"].as_str().map(str::trim) {
        if matches!(lic, "youtube" | "creativeCommon") {
            status["license"] = json!(lic);
        }
    }
    if let Some(emb) = settings["embeddable"].as_bool() {
        status["embeddable"] = json!(emb);
    }
    if let Some(stats_vis) = settings["publicStatsViewable"].as_bool() {
        status["publicStatsViewable"] = json!(stats_vis);
    }
    if let Some(pa) = publish_at {
        status["publishAt"] = json!(pa);
    }

    json!({
        "snippet": snippet,
        "status": status,
    })
}

pub fn upload_init_url(settings: &Value) -> String {
    let mut url = format!("{}/upload/youtube/v3/videos?uploadType=resumable&part=snippet,status", api_base());
    if let Some(notify) = settings["notifySubscribers"].as_bool() {
        url.push_str(if notify { "&notifySubscribers=true" } else { "&notifySubscribers=false" });
    }
    url
}

pub fn build_update_metadata(
    video_id: &str,
    existing: Option<&Value>,
    title: Option<&str>,
    caption: Option<&str>,
    settings: &Value,
) -> Value {
    let mut snippet = existing
        .and_then(|v| v.get("snippet"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        snippet.insert("title".into(), json!(t.chars().take(100).collect::<String>()));
    } else if !snippet.contains_key("title") {
        snippet.insert("title".into(), json!("Untitled video"));
    }
    if let Some(desc) = caption {
        snippet.insert("description".into(), json!(desc.chars().take(5000).collect::<String>()));
    }
    if let Some(cat) = settings["categoryId"].as_str().map(str::trim).filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())) {
        snippet.insert("categoryId".into(), json!(cat));
    } else if !snippet.contains_key("categoryId") {
        snippet.insert("categoryId".into(), json!("22"));
    }
    if settings.get("tags").is_some() {
        let tags = parse_tags(&settings["tags"]);
        snippet.insert("tags".into(), json!(tags));
    }
    if let Some(lang) = settings["defaultLanguage"].as_str().map(str::trim) {
        if !lang.is_empty() {
            snippet.insert("defaultLanguage".into(), json!(lang.chars().take(20).collect::<String>()));
        }
    }
    if let Some(alang) = settings["defaultAudioLanguage"].as_str().map(str::trim) {
        if !alang.is_empty() {
            snippet.insert("defaultAudioLanguage".into(), json!(alang.chars().take(20).collect::<String>()));
        }
    }

    let mut status = existing
        .and_then(|v| v.get("status"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    // Strip read-only fields from status before PUT /videos
    for ro in ["uploadStatus", "failureReason", "rejectionReason", "madeForKids"] {
        status.remove(ro);
    }
    if let Some(priv_s) = settings["privacyStatus"].as_str().map(str::trim) {
        if matches!(priv_s, "public" | "unlisted" | "private") {
            status.insert("privacyStatus".into(), json!(priv_s));
        }
    }
    if let Some(pa) = settings["publishAt"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        status.insert("publishAt".into(), json!(pa));
        status.insert("privacyStatus".into(), json!("private"));
    }
    if let Some(ai) = settings["containsSyntheticMedia"].as_bool() {
        status.insert("containsSyntheticMedia".into(), json!(ai));
    }
    if let Some(kids) = settings["selfDeclaredMadeForKids"].as_bool() {
        status.insert("selfDeclaredMadeForKids".into(), json!(kids));
    }
    if let Some(lic) = settings["license"].as_str().map(str::trim) {
        if matches!(lic, "youtube" | "creativeCommon") {
            status.insert("license".into(), json!(lic));
        }
    }
    if let Some(emb) = settings["embeddable"].as_bool() {
        status.insert("embeddable".into(), json!(emb));
    }
    if let Some(stats_vis) = settings["publicStatsViewable"].as_bool() {
        status.insert("publicStatsViewable".into(), json!(stats_vis));
    }

    json!({
        "id": video_id,
        "snippet": Value::Object(snippet),
        "status": Value::Object(status),
    })
}

fn resolve_in_bot_outputs(app: &AppState, rel: &str) -> Option<PathBuf> {
    for b in app.db.bots() {
        if let Ok(path) = crate::broker_files::resolve_named(app, &b.id, rel, true) {
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn resolve_local_file(app: &AppState, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() && p.is_file() {
        return Some(p);
    }
    if let Some(stripped) = trimmed
        .strip_prefix("/outputs/")
        .or_else(|| trimmed.strip_prefix("outputs/"))
    {
        if let Some(bot_path) = resolve_in_bot_outputs(app, stripped) {
            return Some(bot_path);
        }
        let out_data = app.cfg.data_dir.join("outputs").join(stripped);
        if out_data.is_file() {
            return Some(out_data);
        }
        let out_ws = app.cfg.workspace.join("outputs").join(stripped);
        if out_ws.is_file() {
            return Some(out_ws);
        }
    }
    let rel = trimmed.trim_start_matches('/').trim_start_matches("workspace/");
    let in_data = app.cfg.data_dir.join(rel);
    if in_data.is_file() {
        return Some(in_data);
    }
    let in_ws = app.cfg.workspace.join(rel);
    if in_ws.is_file() {
        return Some(in_ws);
    }
    resolve_in_bot_outputs(app, rel)
}

fn find_video_file(app: &AppState, media: &[String]) -> Option<PathBuf> {
    for m in media {
        let low = m.to_lowercase();
        if !(low.ends_with(".mp4") || low.ends_with(".mov") || low.ends_with(".webm")) {
            continue;
        }
        if let Some(p) = resolve_local_file(app, m) {
            return Some(p);
        }
    }
    None
}

fn image_mime(path: &str) -> &'static str {
    let low = path.to_lowercase();
    if low.ends_with(".png") {
        "image/png"
    } else if low.ends_with(".webp") {
        "image/webp"
    } else {
        "image/jpeg"
    }
}

async fn upload_thumbnail(
    http: &reqwest::Client,
    token: &str,
    video_id: &str,
    thumb: &str,
    app: &AppState,
) -> Result<(), String> {
    let (bytes, mime) = if thumb.starts_with("https://") || thumb.starts_with("http://") {
        let r = http.get(thumb).send().await.map_err(|e| format!("Could not fetch thumbnail URL: {e}"))?;
        if !r.status().is_success() {
            return Err(format!("Thumbnail URL returned {}", r.status()));
        }
        let ct = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("image/jpeg").to_string();
        let b = r.bytes().await.map_err(|e| format!("Could not read thumbnail bytes: {e}"))?.to_vec();
        (b, ct)
    } else if let Some(path) = {
        let _ = crate::storage::ensure_any_bot_output_local(app, &[], thumb).await;
        resolve_local_file(app, thumb)
    } {
        let b = tokio::fs::read(&path).await.map_err(|e| format!("Cannot read thumbnail file: {e}"))?;
        (b, image_mime(thumb).to_string())
    } else {
        return Err(format!("Thumbnail file not found: {thumb}"));
    };
    if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
        return Err("YouTube custom thumbnails must be under 2 MB".into());
    }
    let url = format!("{}/upload/youtube/v3/thumbnails/set?videoId={video_id}", api_base());
    let resp = http
        .post(&url)
        .bearer_auth(token)
        .header(header::CONTENT_TYPE, mime)
        .body(bytes)
        .send()
        .await
        .map_err(|e| format!("Thumbnail upload failed: {e}"))?;
    if !resp.status().is_success() {
        let code = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return Err(format!("YouTube rejected thumbnail ({code}): {}", txt.chars().take(200).collect::<String>()));
    }
    Ok(())
}

async fn add_to_playlist(
    http: &reqwest::Client,
    token: &str,
    video_id: &str,
    playlist_id: &str,
) -> Result<(), String> {
    let url = format!("{}/youtube/v3/playlistItems?part=snippet", api_base());
    let body = json!({
        "snippet": {
            "playlistId": playlist_id,
            "resourceId": {
                "kind": "youtube#video",
                "videoId": video_id,
            }
        }
    });
    let resp = http
        .post(&url)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Playlist add failed: {e}"))?;
    if !resp.status().is_success() {
        let code = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        if code.as_u16() == 403 && txt.contains("insufficientPermissions") {
            return Err("YouTube needs updated playlist permissions — reconnect YouTube in Apps.".into());
        }
        return Err(format!("YouTube rejected playlist add ({code}): {}", txt.chars().take(200).collect::<String>()));
    }
    Ok(())
}

async fn post_first_comment(
    http: &reqwest::Client,
    token: &str,
    video_id: &str,
    comment: &str,
) -> Result<(), String> {
    let url = format!("{}/youtube/v3/commentThreads?part=snippet", api_base());
    let body = json!({
        "snippet": {
            "videoId": video_id,
            "topLevelComment": {
                "snippet": {
                    "textOriginal": comment.chars().take(10000).collect::<String>(),
                }
            }
        }
    });
    let resp = http
        .post(&url)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("First comment request failed: {e}"))?;
    if !resp.status().is_success() {
        let code = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        if code.as_u16() == 403 && txt.contains("insufficientPermissions") {
            return Err("YouTube needs comment permissions — reconnect YouTube in Apps.".into());
        }
        return Err(format!("YouTube rejected first comment ({code}): {}", txt.chars().take(200).collect::<String>()));
    }
    Ok(())
}

/// Publishes a video or Short to YouTube using the YouTube Data API v3 resumable upload protocol.
#[allow(dead_code)]
pub async fn publish(app: &AppState, api: &str, title: &str, caption: &str, media: &[String]) -> Outcome {
    publish_with_settings(app, api, title, caption, media, &json!({})).await
}

pub async fn publish_with_settings(
    app: &AppState,
    api: &str,
    title: &str,
    caption: &str,
    media: &[String],
    settings: &Value,
) -> Outcome {
    if parse_channel_key(api).is_none() {
        return Outcome::Browser("Invalid YouTube channel link".into());
    }
    let creds = match ensure_token(&app.cfg.data_dir).await {
        Ok(c) => c,
        Err(why) => return Outcome::Browser(why),
    };
    for m in media {
        let low = m.to_lowercase();
        if low.ends_with(".mp4") || low.ends_with(".mov") || low.ends_with(".webm") {
            let _ = crate::storage::ensure_any_bot_output_local(app, &[], m).await;
        }
    }
    let Some(video_path) = find_video_file(app, media) else {
        return Outcome::Browser("YouTube upload requires a local .mp4/.mov/.webm video file".into());
    };
    let size = match tokio::fs::metadata(&video_path).await {
        Ok(m) if m.is_file() => m.len(),
        Ok(_) => return Outcome::Failed("Video path is not a file".into()),
        Err(e) => return Outcome::Failed(format!("Cannot read video file: {e}")),
    };
    let file = match tokio::fs::File::open(&video_path).await {
        Ok(f) => f,
        Err(e) => return Outcome::Failed(format!("Cannot read video file: {e}")),
    };
    let http = match client() {
        Ok(c) => c,
        Err(e) => return Outcome::Failed(e),
    };
    let metadata = build_upload_metadata_with_settings(title, caption, settings);
    let init_url = upload_init_url(settings);
    let init = match http
        .post(&init_url)
        .bearer_auth(&creds.access_token)
        .header("X-Upload-Content-Length", size.to_string())
        .header("X-Upload-Content-Type", "video/mp4")
        .json(&metadata)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return Outcome::Browser(format!("Could not reach YouTube upload endpoint: {e}")),
    };
    if !init.status().is_success() {
        let code = init.status();
        let txt = init.text().await.unwrap_or_default();
        return Outcome::Failed(format!("YouTube rejected upload init ({code}): {}", txt.chars().take(200).collect::<String>()));
    }
    let Some(upload_url) = init
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(String::from)
    else {
        return Outcome::Failed("YouTube did not return a resumable upload URL".into());
    };
    let uploaded = match http
        .put(&upload_url)
        .bearer_auth(&creds.access_token)
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::CONTENT_LENGTH, size.to_string())
        .body(file)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return Outcome::Failed(format!("YouTube video upload interrupted: {e}")),
    };
    if !uploaded.status().is_success() {
        let code = uploaded.status();
        let txt = uploaded.text().await.unwrap_or_default();
        return Outcome::Failed(format!("YouTube upload failed ({code}): {}", txt.chars().take(200).collect::<String>()));
    }
    let v: Value = uploaded.json().await.unwrap_or(Value::Null);
    let Some(vid) = v["id"].as_str().filter(|s| !s.is_empty()) else {
        return Outcome::Failed("YouTube uploaded the video but returned no video id".into());
    };
    if let Some(thumb) = settings["thumbnail"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = upload_thumbnail(&http, &creds.access_token, vid, thumb, app).await {
            eprintln!("YouTube thumbnail upload warning for {vid}: {e}");
        }
    }
    if let Some(pl) = settings["playlistId"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = add_to_playlist(&http, &creds.access_token, vid, pl).await {
            eprintln!("YouTube playlist add warning for {vid}: {e}");
        }
    }
    if let Some(comment) = settings["firstComment"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = post_first_comment(&http, &creds.access_token, vid, comment).await {
            eprintln!("YouTube firstComment warning for {vid}: {e}");
        }
    }
    Outcome::Posted {
        url: format!("https://www.youtube.com/watch?v={vid}"),
        external_id: vid.to_string(),
    }
}

/// Updates an already-published YouTube video's live metadata, privacy status, AI disclosure,
/// tags, languages, category, and/or custom thumbnail via YouTube Data API v3.
pub async fn update_video(
    app: &AppState,
    api: &str,
    video_id: &str,
    title: Option<&str>,
    caption: Option<&str>,
    settings: &Value,
) -> Result<Value, String> {
    if parse_channel_key(api).is_none() {
        return Err("Invalid YouTube channel link".into());
    }
    if video_id.trim().is_empty() {
        return Err("Missing YouTube video id".into());
    }
    let creds = ensure_token(&app.cfg.data_dir).await?;
    let http = client()?;

    // Fetch current snippet/status so required fields are preserved on PUT.
    let get_url = format!("{}/youtube/v3/videos?part=snippet,status&id={video_id}", api_base());
    let existing = match http.get(&get_url).bearer_auth(&creds.access_token).send().await {
        Ok(r) if r.status().is_success() => {
            let v: Value = r.json().await.unwrap_or(Value::Null);
            v["items"].as_array().and_then(|a| a.first()).cloned()
        }
        _ => None,
    };

    let payload = build_update_metadata(video_id, existing.as_ref(), title, caption, settings);
    let put_url = format!("{}/youtube/v3/videos?part=snippet,status", api_base());
    let resp = http
        .put(&put_url)
        .bearer_auth(&creds.access_token)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("Could not reach YouTube update endpoint: {e}"))?;
    if !resp.status().is_success() {
        let code = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        if code.as_u16() == 403 && (txt.contains("insufficientPermissions") || txt.contains("forbidden")) {
            return Err("YouTube needs updated edit permissions — reconnect YouTube in Apps to enable live video updates.".into());
        }
        return Err(format!("YouTube rejected video update ({code}): {}", txt.chars().take(240).collect::<String>()));
    }

    let mut thumbnail_updated = false;
    if let Some(thumb) = settings["thumbnail"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        upload_thumbnail(&http, &creds.access_token, video_id, thumb, app).await?;
        thumbnail_updated = true;
    }
    let mut playlist_added = false;
    if let Some(pl) = settings["playlistId"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        add_to_playlist(&http, &creds.access_token, video_id, pl).await?;
        playlist_added = true;
    }

    Ok(json!({
        "platform": "youtube",
        "videoId": video_id,
        "updated": true,
        "thumbnailUpdated": thumbnail_updated,
        "playlistAdded": playlist_added,
        "privacyStatus": payload["status"]["privacyStatus"],
    }))
}

/// Reads channel-level daily statistics for a linked YouTube profile.
pub async fn channel_stats(app: &AppState, api: &str) -> Result<Value, String> {
    let channel_id = parse_channel_key(api).ok_or("Invalid YouTube channel key")?;
    let creds = ensure_token(&app.cfg.data_dir).await?;
    let resp = client()?
        .get("https://www.googleapis.com/youtube/v3/channels")
        .bearer_auth(&creds.access_token)
        .query(&[("part", "statistics"), ("id", channel_id)])
        .send()
        .await
        .map_err(|_| "YouTube API could not be reached")?;
    if !resp.status().is_success() {
        return Err(format!("YouTube statistics returned {}", resp.status()));
    }
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    let st = &v["items"][0]["statistics"];
    let num = |k: &str| st[k].as_str().and_then(|s| s.parse::<i64>().ok());
    Ok(json!({
        "followers": num("subscriberCount"),
        "views": num("viewCount"),
        "posts": num("videoCount"),
    }))
}

/// Reads per-video metrics (views, likes, comments) for a published YouTube video.
pub async fn video_stats(app: &AppState, video_id: &str) -> Result<Value, String> {
    let creds = ensure_token(&app.cfg.data_dir).await?;
    let resp = client()?
        .get("https://www.googleapis.com/youtube/v3/videos")
        .bearer_auth(&creds.access_token)
        .query(&[("part", "statistics"), ("id", video_id)])
        .send()
        .await
        .map_err(|_| "YouTube API could not be reached")?;
    if !resp.status().is_success() {
        return Err(format!("YouTube video stats returned {}", resp.status()));
    }
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    let st = &v["items"][0]["statistics"];
    let num = |k: &str| st[k].as_str().and_then(|s| s.parse::<i64>().ok());
    Ok(json!({
        "views": num("viewCount"),
        "likes": num("likeCount"),
        "comments": num("commentCount"),
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        pub(crate) static API_BASE: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    #[test]
    fn parses_channel_key() {
        assert_eq!(parse_channel_key("youtube:channel:UC12345"), Some("UC12345"));
        assert_eq!(parse_channel_key("meta:facebook:123"), None);
        assert_eq!(parse_channel_key("youtube:channel:"), None);
    }

    #[test]
    fn builds_upload_metadata_cleanly() {
        let meta = build_upload_metadata("Acme Launch", "Full store in 5 minutes #Shorts");
        assert_eq!(meta["snippet"]["title"], "Acme Launch");
        assert_eq!(meta["status"]["privacyStatus"], "public");
        assert_eq!(meta["status"]["selfDeclaredMadeForKids"], false);
    }

    #[test]
    fn builds_full_upload_metadata_with_all_settings() {
        let settings = json!({
            "privacyStatus": "unlisted",
            "tags": "ai, rust, #shorts, rust",
            "containsSyntheticMedia": false,
            "defaultLanguage": "ur",
            "defaultAudioLanguage": "ur",
            "categoryId": "28",
            "selfDeclaredMadeForKids": false,
            "license": "creativeCommon",
            "embeddable": false,
            "publicStatsViewable": false,
            "notifySubscribers": false
        });
        let meta = build_upload_metadata_with_settings("My Video", "Description here", &settings);
        assert_eq!(meta["snippet"]["title"], "My Video");
        assert_eq!(meta["snippet"]["categoryId"], "28");
        assert_eq!(meta["snippet"]["defaultLanguage"], "ur");
        assert_eq!(meta["snippet"]["defaultAudioLanguage"], "ur");
        assert_eq!(meta["snippet"]["tags"], json!(["ai", "rust", "shorts"]));
        assert_eq!(meta["status"]["privacyStatus"], "unlisted");
        assert_eq!(meta["status"]["containsSyntheticMedia"], false);
        assert_eq!(meta["status"]["selfDeclaredMadeForKids"], false);
        assert_eq!(meta["status"]["license"], "creativeCommon");
        assert_eq!(meta["status"]["embeddable"], false);
        assert_eq!(meta["status"]["publicStatsViewable"], false);
        let url = upload_init_url(&settings);
        assert!(url.contains("notifySubscribers=false"));

        // Explicit true for containsSyntheticMedia + publishAt forces privacyStatus=private
        let sched = json!({
            "privacyStatus": "public",
            "containsSyntheticMedia": true,
            "publishAt": "2026-12-30T10:00:00Z",
            "notifySubscribers": true
        });
        let meta2 = build_upload_metadata_with_settings("Sched", "Cap", &sched);
        assert_eq!(meta2["status"]["containsSyntheticMedia"], true);
        assert_eq!(meta2["status"]["privacyStatus"], "private");
        assert_eq!(meta2["status"]["publishAt"], "2026-12-30T10:00:00Z");
        assert!(upload_init_url(&sched).contains("notifySubscribers=true"));
    }

    #[test]
    fn builds_update_metadata_preserving_existing_and_stripping_readonly() {
        let existing = json!({
            "snippet": { "title": "Old", "description": "Old desc", "categoryId": "22" },
            "status": { "uploadStatus": "processed", "privacyStatus": "private", "madeForKids": false }
        });
        let payload = build_update_metadata(
            "vid123",
            Some(&existing),
            Some("New Title"),
            Some("New desc"),
            &json!({
                "privacyStatus": "public",
                "containsSyntheticMedia": false,
                "tags": ["launch", "demo"],
                "defaultLanguage": "en",
                "defaultAudioLanguage": "ur",
                "categoryId": "27"
            }),
        );
        assert_eq!(payload["id"], "vid123");
        assert_eq!(payload["snippet"]["title"], "New Title");
        assert_eq!(payload["snippet"]["categoryId"], "27");
        assert_eq!(payload["snippet"]["tags"], json!(["launch", "demo"]));
        assert_eq!(payload["snippet"]["defaultLanguage"], "en");
        assert_eq!(payload["snippet"]["defaultAudioLanguage"], "ur");
        assert_eq!(payload["status"]["privacyStatus"], "public");
        assert_eq!(payload["status"]["containsSyntheticMedia"], false);
        assert!(payload["status"].get("uploadStatus").is_none());
        assert!(payload["status"].get("madeForKids").is_none());
    }

    #[tokio::test]
    async fn updates_live_video_and_thumbnail_via_mock_api() {
        use axum::{Router, routing::{get, post}};
        use std::sync::Arc;
        use tokio::net::TcpListener;

        let calls: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(vec![]));
        let c1 = calls.clone();
        let c2 = calls.clone();
        let c3 = calls.clone();
        let router = Router::new()
            .route(
                "/youtube/v3/videos",
                get(move || {
                    let c1 = c1.clone();
                    async move {
                        c1.lock().unwrap().push(("GET".into(), "/youtube/v3/videos".into()));
                        Json(json!({"items":[{"id":"yt99","snippet":{"title":"Old","categoryId":"22"},"status":{"privacyStatus":"private"}}]}))
                    }
                })
                .put(move |Json(body): Json<Value>| {
                    let c2 = c2.clone();
                    async move {
                        c2.lock().unwrap().push(("PUT".into(), body.to_string()));
                        Json(body)
                    }
                }),
            )
            .route(
                "/upload/youtube/v3/thumbnails/set",
                post(move || {
                    let c3 = c3.clone();
                    async move {
                        c3.lock().unwrap().push(("POST".into(), "/upload/youtube/v3/thumbnails/set".into()));
                        Json(json!({"items":[{"default":{"url":"https://img.test/t.jpg"}}]}))
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { let _ = axum::serve(listener, router).await; });

        let dir = std::env::temp_dir().join(format!("zev-yt-test-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let creds = Credentials {
            client_id: "cid".into(),
            client_secret: "csec".into(),
            access_token: "tok".into(),
            expires_at: u64::MAX / 2,
            channels: vec![Channel { id: "ch1".into(), title: "Chan".into(), handle: "@chan".into() }],
            ..Default::default()
        };
        save(&app.cfg.data_dir, &creds).unwrap();
        let thumb_path = app.cfg.data_dir.join("thumb.jpg");
        std::fs::write(&thumb_path, b"fakejpgbytes").unwrap();

        API_BASE.with(|b| *b.borrow_mut() = Some(format!("http://{addr}")));
        let res = update_video(
            &app,
            "youtube:channel:ch1",
            "yt99",
            Some("Updated Title"),
            Some("Updated Caption"),
            &json!({
                "privacyStatus": "unlisted",
                "containsSyntheticMedia": false,
                "tags": ["alpha", "beta"],
                "thumbnail": thumb_path.to_string_lossy().to_string()
            }),
        )
        .await;
        API_BASE.with(|b| *b.borrow_mut() = None);

        let res = res.expect("update_video should succeed");
        assert_eq!(res["updated"], true);
        assert_eq!(res["thumbnailUpdated"], true);
        assert_eq!(res["privacyStatus"], "unlisted");

        let log = calls.lock().unwrap();
        assert!(log.iter().any(|(m, _)| m == "GET"));
        assert!(log.iter().any(|(m, body)| m == "PUT" && body.contains("\"privacyStatus\":\"unlisted\"") && body.contains("\"containsSyntheticMedia\":false")));
        assert!(log.iter().any(|(m, p)| m == "POST" && p == "/upload/youtube/v3/thumbnails/set"));
    }

    #[test]
    fn resolve_local_file_finds_per_bot_outputs_and_bare_relative_paths() {
        let dir = std::env::temp_dir().join(format!("zev-yt-resolve-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Social", "#abcdef", "waddle", "pi", None, false);
        let video = crate::broker_files::scratch_root(&app, &bot.id)
            .join("acme-schedule")
            .join("clip.mp4");
        std::fs::create_dir_all(video.parent().unwrap()).unwrap();
        std::fs::write(&video, b"mp4bytes").unwrap();

        assert_eq!(
            resolve_local_file(&app, "/outputs/acme-schedule/clip.mp4"),
            Some(video.clone())
        );
        assert_eq!(
            resolve_local_file(&app, "acme-schedule/clip.mp4"),
            Some(video.clone())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn publish_with_settings_posts_first_comment_via_mock_api() {
        use axum::{Router, http::{HeaderMap, StatusCode}, routing::{post, put}};
        use std::sync::Arc;
        use tokio::net::TcpListener;

        let comments: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(vec![]));
        let c_ref = comments.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let upload_loc = format!("http://{addr}/resumable-put");
        let router = Router::new()
            .route(
                "/upload/youtube/v3/videos",
                post(move || {
                    let loc = upload_loc.clone();
                    async move {
                        let mut h = HeaderMap::new();
                        h.insert(header::LOCATION, loc.parse().unwrap());
                        (StatusCode::OK, h, "")
                    }
                }),
            )
            .route(
                "/resumable-put",
                put(|| async { Json(json!({"id": "vid-cmt-1"})) }),
            )
            .route(
                "/youtube/v3/commentThreads",
                post(move |Json(body): Json<Value>| {
                    let c_ref = c_ref.clone();
                    async move {
                        c_ref.lock().unwrap().push(body);
                        Json(json!({"id": "cmt-1"}))
                    }
                }),
            );
        tokio::spawn(async move { let _ = axum::serve(listener, router).await; });

        let dir = std::env::temp_dir().join(format!("zev-yt-cmt-{}", crate::short_id()));
        let app = crate::ai::tests::app(&dir);
        let bot = app.db.create_bot("Social", "#abcdef", "waddle", "pi", None, false);
        let video = crate::broker_files::scratch_root(&app, &bot.id).join("demo.mp4");
        std::fs::create_dir_all(video.parent().unwrap()).unwrap();
        std::fs::write(&video, b"fake-mp4-data").unwrap();
        save(
            &app.cfg.data_dir,
            &Credentials {
                client_id: "cid".into(),
                client_secret: "csec".into(),
                access_token: "tok".into(),
                expires_at: u64::MAX / 2,
                channels: vec![Channel { id: "ch1".into(), title: "Chan".into(), handle: "@chan".into() }],
                ..Default::default()
            },
        )
        .unwrap();

        API_BASE.with(|b| *b.borrow_mut() = Some(format!("http://{addr}")));
        let outcome = publish_with_settings(
            &app,
            "youtube:channel:ch1",
            "Demo Video",
            "Caption",
            &["/outputs/demo.mp4".into()],
            &json!({"firstComment": "Start free at https://acme.example"}),
        )
        .await;
        API_BASE.with(|b| *b.borrow_mut() = None);

        match outcome {
            Outcome::Posted { url, external_id } => {
                assert_eq!(external_id, "vid-cmt-1");
                assert_eq!(url, "https://www.youtube.com/watch?v=vid-cmt-1");
            }
            other => panic!("expected Posted, got {:?}", match other {
                Outcome::Browser(e) => format!("Browser({e})"),
                Outcome::Failed(e) => format!("Failed({e})"),
                _ => "Posted".into(),
            }),
        }
        let posted = comments.lock().unwrap();
        assert_eq!(posted.len(), 1);
        assert_eq!(posted[0]["snippet"]["videoId"], "vid-cmt-1");
        assert_eq!(
            posted[0]["snippet"]["topLevelComment"]["snippet"]["textOriginal"],
            "Start free at https://acme.example"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
