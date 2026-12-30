//! TikTok Content Posting API v2: Login Kit OAuth with PKCE, creator video/photo posts, and stats.
//!
//! Follows the same sealed-token model as `youtube.rs` and `meta.rs`: tokens stay encrypted in
//! `<data_dir>/tiktok.json` via `vault::seal` and never reach any bot or model.

use crate::{ApiError, AppState, Res, bad, owner_auth, owner_request, vault};
use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

const COOKIE: &str = "zev_tiktok_oauth";
const SCOPES: &[&str] = &[
    "user.info.basic",
    "user.info.profile",
    "user.info.stats",
    "video.upload",
    "video.publish",
    "video.list",
];
const MEDIA_SECONDS: u64 = 6 * 3600;
const CHUNK: u64 = 10 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Creator {
    open_id: String,
    display_name: String,
    username: String,
    avatar: String,
    followers: Option<i64>,
    following: Option<i64>,
    likes: Option<i64>,
    videos: Option<i64>,
}

impl Creator {
    fn key(&self) -> String {
        format!("tiktok:user:{}", self.open_id)
    }

    fn url(&self) -> String {
        if self.username.is_empty() {
            "https://www.tiktok.com/".into()
        } else {
            format!(
                "https://www.tiktok.com/@{}",
                self.username.trim_start_matches('@')
            )
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Credentials {
    client_key: String,
    client_secret: String,
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    refresh_expires_at: u64,
    granted: Vec<String>,
    creator: Creator,
}

struct Pending {
    session: String,
    expires: u64,
    client_key: String,
    verifier: String,
}

static PENDING: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
static IO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn pending() -> &'static Mutex<HashMap<String, Pending>> {
    PENDING.get_or_init(Default::default)
}

fn api_base() -> String {
    #[cfg(test)]
    if let Some(base) = tests::BASE.with(|b| b.borrow().clone()) {
        return base;
    }
    "https://open.tiktokapis.com".into()
}

fn auth_base() -> String {
    #[cfg(test)]
    if let Some(base) = tests::AUTH.with(|b| b.borrow().clone()) {
        return base;
    }
    "https://www.tiktok.com".into()
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| "Cannot create TikTok HTTP client".into())
}

fn load(data: &Path) -> Result<Credentials, String> {
    let path = data.join("tiktok.json");
    let mut c = if !path.exists() {
        Credentials::default()
    } else {
        let sealed: vault::Sealed = serde_json::from_slice(
            &std::fs::read(path).map_err(|_| "Cannot read TikTok connection")?,
        )
        .map_err(|_| "Invalid TikTok connection")?;
        serde_json::from_slice(&vault::unseal(data, "tiktok-oauth", &sealed)?)
            .map_err(|_| "Invalid TikTok configuration".to_string())?
    };
    if let Some((key, sec)) = crate::integrations::tiktok_oauth(data) {
        if !c.client_key.is_empty() && c.client_key != key {
            c.access_token.clear();
            c.refresh_token.clear();
            c.expires_at = 0;
            c.creator = Creator::default();
            c.granted.clear();
        }
        c.client_key = key;
        c.client_secret = sec;
    }
    Ok(c)
}

fn save(data: &Path, c: &Credentials) -> Result<(), String> {
    let sealed = vault::seal(
        data,
        "tiktok-oauth",
        &serde_json::to_vec(c).map_err(|_| "Cannot encode TikTok connection")?,
    )?;
    vault::private_write(
        &data.join("tiktok.json"),
        &serde_json::to_vec(&sealed).map_err(|_| "Cannot encode TikTok connection")?,
    )
}

fn origin() -> Option<String> {
    std::env::var("ZEV_OWNER_ORIGIN")
        .ok()
        .and_then(|s| vault::origin(&s).ok())
}

fn redirect_uri() -> Result<String, ApiError> {
    origin()
        .map(|o| format!("{o}/oauth/tiktok/callback"))
        .ok_or_else(|| bad("Configure the owner's HTTPS origin first"))
}

/// TikTok PKCE uses hex(SHA256(verifier)), not the RFC 7636 base64url form.
pub fn pkce_challenge(verifier: &str) -> String {
    Sha256::digest(verifier.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn connected(data: &Path) -> bool {
    load(data).is_ok_and(|c| !c.refresh_token.is_empty() || !c.access_token.is_empty())
}

/// Connected creator name for Settings, without tokens.
pub fn connected_label(data: &Path) -> Option<String> {
    let c = load(data).ok()?;
    if c.creator.open_id.is_empty() {
        return None;
    }
    let name = if c.creator.display_name.is_empty() {
        c.creator.username.clone()
    } else {
        c.creator.display_name.clone()
    };
    if name.is_empty() {
        return None;
    }
    Some(if c.creator.username.is_empty() {
        name
    } else {
        format!("{} (@{})", name, c.creator.username.trim_start_matches('@'))
    })
}

pub fn parse_user_key(api: &str) -> Option<&str> {
    api.strip_prefix("tiktok:user:").filter(|s| !s.is_empty())
}

fn token_payload(v: &Value) -> &Value {
    if v.get("access_token").is_some() {
        v
    } else {
        &v["data"]
    }
}

fn api_ok(v: &Value) -> bool {
    v["error"]["code"].as_str().is_none_or(|c| c == "ok")
}

fn api_error(v: &Value, fallback: &str) -> String {
    v["error"]["message"]
        .as_str()
        .or_else(|| v["error_description"].as_str())
        .or_else(|| v["message"].as_str())
        .unwrap_or(fallback)
        .chars()
        .take(240)
        .collect()
}

// ---------------------------------------------------------------------------------------------
// HTTP: /api/connections/tiktok

pub async fn status(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let c = {
        let _guard = IO.lock().await;
        load(&app.cfg.data_dir).map_err(bad)?
    };
    let linked = crate::planner::api_profiles(&app.db.conn());
    let accounts = if c.creator.open_id.is_empty() {
        vec![]
    } else {
        let key = c.creator.key();
        vec![json!({
            "key": key,
            "id": c.creator.open_id,
            "name": c.creator.display_name,
            "handle": c.creator.username,
            "avatar": c.creator.avatar,
            "followers": c.creator.followers,
            "videos": c.creator.videos,
            "url": c.creator.url(),
            "linked": linked.iter().filter(|l| l["api"] == key.as_str()).collect::<Vec<_>>(),
        })]
    };
    Ok(Json(json!({
        "configured": !c.client_key.is_empty(),
        "connected": !c.refresh_token.is_empty() || !c.access_token.is_empty(),
        "clientKey": c.client_key,
        "profile": (!c.creator.open_id.is_empty()).then(|| json!({
            "openId": c.creator.open_id,
            "displayName": c.creator.display_name,
            "username": c.creator.username,
            "avatar": c.creator.avatar,
            "followers": c.creator.followers,
            "following": c.creator.following,
            "likes": c.creator.likes,
            "videos": c.creator.videos,
            "url": c.creator.url(),
        })),
        "accounts": accounts,
        "scopes": SCOPES,
        "redirectUri": redirect_uri().ok(),
        "expiresAt": (c.expires_at > 0).then_some(c.expires_at),
    })))
}

pub async fn profile(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let mut c = ensure_token(&app.cfg.data_dir).await.map_err(bad)?;
    refresh_creator(&mut c)
        .await
        .map_err(|e| bad(format!("TikTok: {e}")))?;
    let _guard = IO.lock().await;
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    Ok(Json(json!({
        "connected": true,
        "profile": {
            "openId": c.creator.open_id,
            "displayName": c.creator.display_name,
            "username": c.creator.username,
            "avatar": c.creator.avatar,
            "followers": c.creator.followers,
            "following": c.creator.following,
            "likes": c.creator.likes,
            "videos": c.creator.videos,
            "url": c.creator.url(),
        }
    })))
}

pub async fn configure(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let key = body["clientKey"]
        .as_str()
        .or_else(|| body["clientId"].as_str())
        .unwrap_or("")
        .trim();
    let secret = body["clientSecret"].as_str().unwrap_or("").trim();
    if key.len() < 5 || key.len() > 128 || key.contains(char::is_whitespace) {
        return Err(bad("Enter a valid TikTok Client Key"));
    }
    let old = load(&app.cfg.data_dir).map_err(bad)?;
    let secret = if secret.is_empty() && old.client_key == key {
        old.client_secret.clone()
    } else {
        secret.to_string()
    };
    if secret.is_empty() || secret.len() > 256 {
        return Err(bad("Enter the TikTok Client Secret"));
    }
    crate::integrations::store_tiktok(&app.cfg.data_dir, key, &secret).map_err(bad)?;
    let c = if old.client_key == key && old.client_secret == secret {
        old
    } else {
        Credentials {
            client_key: key.into(),
            client_secret: secret,
            ..Default::default()
        }
    };
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    pending().lock().unwrap().clear();
    Ok(Json(json!({ "ok": true })))
}

pub async fn connect(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    owner_request(&headers)?;
    if !owner_auth::enabled() || !owner_auth::authorized(&headers, true) {
        return Err(bad("Complete owner Authenticator setup first"));
    }
    let _guard = IO.lock().await;
    let c = load(&app.cfg.data_dir).map_err(bad)?;
    if c.client_key.is_empty() {
        return Err(bad("Save the TikTok Client Key and secret first"));
    }
    let state = owner_auth::token();
    let verifier = owner_auth::token();
    let challenge = pkce_challenge(&verifier);
    let mut url = reqwest::Url::parse(&format!("{}/v2/auth/authorize/", auth_base())).unwrap();
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("client_key", &c.client_key)
            .append_pair("redirect_uri", &redirect_uri()?)
            .append_pair("response_type", "code")
            .append_pair("scope", &SCOPES.join(","))
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
    }
    let mut states = pending().lock().unwrap();
    states.retain(|_, p| p.expires > owner_auth::now());
    if states.len() >= 16 {
        return Err(bad("Too many pending TikTok connections"));
    }
    states.insert(
        state.clone(),
        Pending {
            session: owner_auth::session_id(&headers).unwrap_or_default(),
            expires: owner_auth::now() + 600,
            client_key: c.client_key,
            verifier,
        },
    );
    let mut r = Json(json!({ "url": url.as_str() })).into_response();
    r.headers_mut().insert(
        header::SET_COOKIE,
        owner_auth::set_cookie(COOKIE, &state, 600, "Lax")
            .parse()
            .unwrap(),
    );
    Ok(r)
}

#[derive(Deserialize)]
pub struct Callback {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

pub async fn callback(
    State(app): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<Callback>,
) -> Response {
    let result = complete(&app, &headers, q).await;
    let body = match &result {
        Ok(()) => "TikTok is connected. You can close this window and return to ZevBot to link the account to a brand.".to_string(),
        Err(e) => format!(
            "TikTok connection was not completed: {}. Return to ZevBot and start Connect again.",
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
        owner_auth::set_cookie(COOKIE, "", 0, "Lax")
            .parse()
            .unwrap(),
    );
    r
}

async fn complete(app: &AppState, headers: &HeaderMap, q: Callback) -> Result<(), String> {
    let state = q
        .state
        .filter(|s| s.len() == 64)
        .ok_or("the sign-in state is missing")?;
    if !owner_auth::cookie(headers, COOKIE)
        .is_some_and(|v| crate::same(v.as_bytes(), state.as_bytes()))
    {
        return Err("this browser did not start the connection".into());
    }
    let p = pending()
        .lock()
        .unwrap()
        .remove(&state)
        .filter(|p| p.expires > owner_auth::now() && owner_auth::authorized_id(&p.session, true))
        .ok_or("the connection expired")?;
    if q.error.is_some() {
        return Err("TikTok sign-in was cancelled or declined".into());
    }
    let code = q
        .code
        .filter(|s| s.len() < 4096)
        .ok_or("TikTok sent no code")?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir)?;
    if c.client_key != p.client_key {
        return Err("the TikTok app changed during sign-in".into());
    }
    let redirect = redirect_uri().map_err(|_| "the redirect address is not set")?;
    let resp = client()?
        .post(format!("{}/v2/oauth/token/", api_base()))
        .form(&[
            ("client_key", c.client_key.as_str()),
            ("client_secret", c.client_secret.as_str()),
            ("code", code.as_str()),
            ("grant_type", "authorization_code"),
            ("redirect_uri", redirect.as_str()),
            ("code_verifier", p.verifier.as_str()),
        ])
        .send()
        .await
        .map_err(|_| "TikTok OAuth could not be reached")?;
    let ok = resp.status().is_success();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    let tok = token_payload(&v);
    if !ok || tok["access_token"].as_str().is_none() {
        return Err(api_error(&v, "TikTok rejected the OAuth code"));
    }
    apply_token(&mut c, tok);
    refresh_creator(&mut c).await?;
    save(&app.cfg.data_dir, &c)
}

fn apply_token(c: &mut Credentials, v: &Value) {
    c.access_token = v["access_token"].as_str().unwrap_or("").into();
    if let Some(rt) = v["refresh_token"].as_str().filter(|s| !s.is_empty()) {
        c.refresh_token = rt.into();
    }
    c.expires_at = v["expires_in"]
        .as_u64()
        .map(|s| owner_auth::now() + s)
        .unwrap_or(0);
    c.refresh_expires_at = v["refresh_expires_in"]
        .as_u64()
        .map(|s| owner_auth::now() + s)
        .unwrap_or(c.refresh_expires_at);
    if let Some(id) = v["open_id"].as_str().filter(|s| !s.is_empty()) {
        c.creator.open_id = id.into();
    }
    c.granted = v["scope"]
        .as_str()
        .map(|s| {
            s.split(|ch: char| ch == ',' || ch.is_whitespace())
                .filter(|p| !p.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
}

async fn ensure_token(data: &Path) -> Result<Credentials, String> {
    let _guard = IO.lock().await;
    let mut c = load(data)?;
    if c.access_token.is_empty() && c.refresh_token.is_empty() {
        return Err("TikTok is not connected".into());
    }
    if c.expires_at > 0 && owner_auth::now() + 120 >= c.expires_at && !c.refresh_token.is_empty() {
        let resp = client()?
            .post(format!("{}/v2/oauth/token/", api_base()))
            .form(&[
                ("client_key", c.client_key.as_str()),
                ("client_secret", c.client_secret.as_str()),
                ("grant_type", "refresh_token"),
                ("refresh_token", c.refresh_token.as_str()),
            ])
            .send()
            .await
            .map_err(|_| "TikTok OAuth refresh failed")?;
        if resp.status().is_success() {
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            let tok = token_payload(&v);
            if tok["access_token"].as_str().is_some() {
                apply_token(&mut c, tok);
                let _ = save(data, &c);
            }
        }
    }
    Ok(c)
}

async fn refresh_creator(c: &mut Credentials) -> Result<(), String> {
    let resp = client()?
        .get(format!("{}/v2/user/info/", api_base()))
        .bearer_auth(&c.access_token)
        .query(&[(
            "fields",
            "open_id,union_id,avatar_url,display_name,username,follower_count,following_count,likes_count,video_count",
        )])
        .send()
        .await
        .map_err(|_| "TikTok API could not be reached")?;
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !api_ok(&v) {
        return Err(api_error(&v, "TikTok user info failed"));
    }
    let u = &v["data"]["user"];
    if let Some(id) = u["open_id"].as_str().filter(|s| !s.is_empty()) {
        c.creator.open_id = id.into();
    }
    if c.creator.open_id.is_empty() {
        return Err("TikTok sent no open_id".into());
    }
    c.creator.display_name = u["display_name"]
        .as_str()
        .unwrap_or(&c.creator.open_id)
        .chars()
        .take(120)
        .collect();
    c.creator.username = u["username"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(80)
        .collect();
    c.creator.avatar = u["avatar_url"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(400)
        .collect();
    c.creator.followers = u["follower_count"].as_i64();
    c.creator.following = u["following_count"].as_i64();
    c.creator.likes = u["likes_count"].as_i64();
    c.creator.videos = u["video_count"].as_i64();
    Ok(())
}

pub async fn refresh(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let mut c = ensure_token(&app.cfg.data_dir).await.map_err(bad)?;
    refresh_creator(&mut c)
        .await
        .map_err(|e| bad(format!("TikTok: {e}")))?;
    let _guard = IO.lock().await;
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn disconnect(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir).map_err(bad)?;
    let token = c.access_token.clone();
    let key = c.client_key.clone();
    let secret = c.client_secret.clone();
    c.access_token.clear();
    c.refresh_token.clear();
    c.expires_at = 0;
    c.refresh_expires_at = 0;
    c.granted.clear();
    c.creator = Creator::default();
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    pending().lock().unwrap().clear();
    if !token.is_empty() {
        let _ = client()
            .map_err(bad)?
            .post(format!("{}/v2/oauth/revoke/", api_base()))
            .form(&[
                ("client_key", key.as_str()),
                ("client_secret", secret.as_str()),
                ("token", token.as_str()),
            ])
            .send()
            .await;
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn link(State(app): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Res {
    owner_request(&headers)?;
    let key = body["key"]
        .as_str()
        .or_else(|| body["account"].as_str())
        .unwrap_or("");
    let brand = body["brandId"].as_str().unwrap_or("");
    let _guard = IO.lock().await;
    let c = load(&app.cfg.data_dir).map_err(bad)?;
    if c.creator.key() != key {
        return Err(bad("TikTok account not found"));
    }
    let handle = if c.creator.username.is_empty() {
        c.creator.display_name.clone()
    } else {
        format!("@{}", c.creator.username.trim_start_matches('@'))
    };
    let id =
        crate::planner::link_api_profile(&app, brand, "tiktok", &handle, &c.creator.url(), key)
            .map_err(bad)?;
    Ok(Json(json!({ "ok": true, "profileId": id })))
}

// ---------------------------------------------------------------------------------------------
// Publishing

pub enum Outcome {
    Posted { url: String, external_id: String },
    Browser(String),
    Failed(String),
}

fn is_video(name: &str) -> bool {
    let path = name
        .split(['?', '#'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    path.ends_with(".mp4")
        || path.ends_with(".mov")
        || path.ends_with(".webm")
        || path.ends_with(".m4v")
}

fn is_image(name: &str) -> bool {
    let path = name
        .split(['?', '#'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    path.ends_with(".jpg")
        || path.ends_with(".jpeg")
        || path.ends_with(".png")
        || path.ends_with(".webp")
}

fn mime_of(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => "video/mp4",
    }
}

pub fn chunk_plan(size: u64) -> (u64, u64) {
    if size == 0 {
        (0, 0)
    } else if size <= 64 * 1024 * 1024 {
        (size, 1)
    } else {
        (CHUNK, size.div_ceil(CHUNK))
    }
}

pub fn pick_privacy(options: &[String]) -> String {
    for want in [
        "PUBLIC_TO_EVERYONE",
        "FOLLOWER_OF_CREATOR",
        "MUTUAL_FOLLOW_FRIENDS",
        "SELF_ONLY",
    ] {
        if options.iter().any(|o| o == want) {
            return want.into();
        }
    }
    options
        .first()
        .cloned()
        .unwrap_or_else(|| "SELF_ONLY".into())
}

fn resolve_local(app: &AppState, m: &str) -> Option<PathBuf> {
    let p = PathBuf::from(m);
    if p.is_absolute() && p.exists() {
        return Some(p);
    }
    let in_data = app.cfg.data_dir.join(m.trim_start_matches('/'));
    if in_data.exists() {
        return Some(in_data);
    }
    let in_ws = app
        .cfg
        .workspace
        .join(m.trim_start_matches('/').trim_start_matches("workspace/"));
    if in_ws.is_file() {
        return Some(in_ws);
    }
    let rel = m
        .strip_prefix("/outputs/")
        .or_else(|| m.strip_prefix("outputs/"))
        .unwrap_or_else(|| m.trim_start_matches('/').trim_start_matches("workspace/"));
    for b in app.db.bots() {
        if let Ok(path) = crate::broker_files::resolve_named(app, &b.id, rel, true) {
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn media_dir(data: &Path) -> PathBuf {
    data.join("public-media")
}

async fn stage_public(app: &AppState, path: &Path) -> Result<String, String> {
    let base =
        origin().ok_or("the owner's HTTPS address is not set, so TikTok can't fetch the photos")?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file.bin");
    let ext = name
        .rsplit('.')
        .next()
        .filter(|e| e.len() <= 5 && *e != name)
        .unwrap_or("bin")
        .to_ascii_lowercase();
    let dir = media_dir(&app.cfg.data_dir);
    let _ = std::fs::create_dir_all(&dir);
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if e.metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|a| a.as_secs() > MEDIA_SECONDS)
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let token = owner_auth::token();
    let staged = dir.join(format!("{token}.{ext}"));
    tokio::fs::copy(path, &staged)
        .await
        .map_err(|_| "could not stage the photo")?;
    Ok(format!("{base}/media/{token}.{ext}"))
}

async fn creator_info(token: &str) -> Result<Value, String> {
    let resp = client()?
        .post(format!(
            "{}/v2/post/publish/creator_info/query/",
            api_base()
        ))
        .bearer_auth(token)
        .header(header::CONTENT_TYPE, "application/json; charset=UTF-8")
        .json(&json!({}))
        .send()
        .await
        .map_err(|_| "TikTok creator info could not be reached")?;
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !api_ok(&v) {
        return Err(api_error(&v, "TikTok creator info failed"));
    }
    Ok(v["data"].clone())
}

async fn upload_chunks(url: &str, path: &Path, mime: &str, chunk: u64, size: u64) -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|_| "Cannot read video file")?;
    let mut start = 0u64;
    while start < size {
        let end = (start + chunk).min(size);
        let len = (end - start) as usize;
        let mut slice = vec![0u8; len];
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(|_| "Cannot read video file")?;
        file.read_exact(&mut slice)
            .await
            .map_err(|_| "Cannot read video file")?;
        let put = client()?
            .put(url)
            .header(header::CONTENT_TYPE, mime)
            .header(header::CONTENT_LENGTH, slice.len().to_string())
            .header("Content-Range", format!("bytes {start}-{}/{size}", end - 1))
            .body(slice)
            .send()
            .await
            .map_err(|_| "TikTok file upload interrupted")?;
        if !put.status().is_success() {
            return Err(format!("TikTok file upload failed ({})", put.status()));
        }
        start = end;
    }
    Ok(())
}

async fn wait_published(token: &str, publish_id: &str) -> Result<String, String> {
    let tries = if cfg!(test) { 8 } else { 60 };
    for _ in 0..tries {
        let resp = client()?
            .post(format!("{}/v2/post/publish/status/fetch/", api_base()))
            .bearer_auth(token)
            .header(header::CONTENT_TYPE, "application/json; charset=UTF-8")
            .json(&json!({ "publish_id": publish_id }))
            .send()
            .await
            .map_err(|_| "TikTok publish status could not be reached")?;
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        if !api_ok(&v) {
            return Err(api_error(&v, "TikTok publish status failed"));
        }
        match v["data"]["status"].as_str().unwrap_or("") {
            "PUBLISH_COMPLETE" => {
                let id = v["data"]["publicaly_available_post_id"]
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(|x| {
                        x.as_str()
                            .map(String::from)
                            .or_else(|| x.as_i64().map(|n| n.to_string()))
                    })
                    .or_else(|| {
                        v["data"]["publicly_available_post_id"]
                            .as_str()
                            .map(String::from)
                    })
                    .unwrap_or_else(|| publish_id.to_string());
                return Ok(id);
            }
            "FAILED" => {
                return Err(v["data"]["fail_reason"]
                    .as_str()
                    .unwrap_or("TikTok could not publish the post")
                    .chars()
                    .take(240)
                    .collect());
            }
            _ => {
                tokio::time::sleep(if cfg!(test) {
                    Duration::from_millis(5)
                } else {
                    Duration::from_secs(3)
                })
                .await
            }
        }
    }
    Err("TikTok took too long to publish the post".into())
}

pub fn build_post_info(
    title: &str,
    caption: &str,
    is_photo: bool,
    default_privacy: &str,
    allowed_privacy: &[String],
    settings: &Value,
) -> Value {
    let valid_privacy = [
        "PUBLIC_TO_EVERYONE",
        "MUTUAL_FOLLOW_FRIENDS",
        "FOLLOWER_OF_CREATOR",
        "SELF_ONLY",
    ];
    let requested_privacy = settings["privacyLevel"].as_str().map(str::trim);
    let privacy = match requested_privacy {
        Some(p) if valid_privacy.contains(&p) && (allowed_privacy.is_empty() || allowed_privacy.iter().any(|o| o == p)) => p,
        _ => default_privacy,
    };
    let text: String = if caption.trim().is_empty() {
        title.chars().take(2200).collect()
    } else {
        caption.chars().take(2200).collect()
    };
    let mut info = if is_photo {
        json!({
            "title": title.chars().take(90).collect::<String>(),
            "description": text,
            "privacy_level": privacy,
            "disable_comment": settings["disableComment"].as_bool().unwrap_or(false),
            "auto_add_music": settings["autoAddMusic"].as_bool().unwrap_or(false),
        })
    } else {
        json!({
            "title": text,
            "privacy_level": privacy,
            "disable_duet": settings["disableDuet"].as_bool().unwrap_or(false),
            "disable_comment": settings["disableComment"].as_bool().unwrap_or(false),
            "disable_stitch": settings["disableStitch"].as_bool().unwrap_or(false),
        })
    };
    if !is_photo {
        if let Some(ms) = settings["videoCoverTimestampMs"].as_u64() {
            info["video_cover_timestamp_ms"] = json!(ms);
        }
    }
    if let Some(aigc) = settings["isAigc"].as_bool() {
        info["is_aigc"] = json!(aigc);
    }
    if let Some(bc) = settings["brandContentToggle"].as_bool() {
        info["brand_content_toggle"] = json!(bc);
    }
    if let Some(bo) = settings["brandOrganicToggle"].as_bool() {
        info["brand_organic_toggle"] = json!(bo);
    }
    info
}

/// Publishes a video or photo post through TikTok Content Posting API v2.
pub async fn publish(
    app: &AppState,
    api: &str,
    title: &str,
    caption: &str,
    media: &[String],
) -> Outcome {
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
    if parse_user_key(api).is_none() {
        return Outcome::Browser("Invalid TikTok account link".into());
    }
    let creds = match ensure_token(&app.cfg.data_dir).await {
        Ok(c) => c,
        Err(why) => return Outcome::Browser(why),
    };
    if creds.creator.key() != api
        && !creds.creator.open_id.is_empty()
        && parse_user_key(api) != Some(creds.creator.open_id.as_str())
    {
        return Outcome::Browser("This TikTok account is no longer connected".into());
    }
    if media.is_empty() {
        return Outcome::Failed("TikTok needs a video or photo".into());
    }
    let info = match creator_info(&creds.access_token).await {
        Ok(v) => v,
        Err(why) => return Outcome::Browser(why),
    };
    let options: Vec<String> = info["privacy_level_options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    let default_privacy = pick_privacy(&options);

    let video = media.iter().find(|m| is_video(m));
    let init = if let Some(video) = video {
        let post_info = build_post_info(title, caption, false, &default_privacy, &options, settings);
        if video.starts_with("https://") {
            json!({
                "post_info": post_info,
                "source_info": { "source": "PULL_FROM_URL", "video_url": video }
            })
        } else {
            let _ = crate::storage::ensure_any_bot_output_local(app, &[], video).await;
            let Some(path) = resolve_local(app, video) else {
                return Outcome::Browser(format!("Could not find the video file {video}"));
            };
            let size = match tokio::fs::metadata(&path).await {
                Ok(m) if m.is_file() => m.len(),
                Ok(_) => return Outcome::Failed("Video path is not a file".into()),
                Err(e) => return Outcome::Failed(format!("Cannot read video file: {e}")),
            };
            let (chunk, count) = chunk_plan(size);
            let body = json!({
                "post_info": post_info,
                "source_info": {
                    "source": "FILE_UPLOAD",
                    "video_size": size,
                    "chunk_size": chunk,
                    "total_chunk_count": count
                }
            });
            match post_json(&creds.access_token, "/v2/post/publish/video/init/", &body).await {
                Ok(v) => {
                    let publish_id = v["data"]["publish_id"].as_str().unwrap_or("").to_string();
                    let upload = v["data"]["upload_url"].as_str().unwrap_or("").to_string();
                    if publish_id.is_empty() || upload.is_empty() {
                        return Outcome::Failed("TikTok did not return an upload URL".into());
                    }
                    if let Err(why) = upload_chunks(&upload, &path, mime_of(video), chunk, size).await {
                        return Outcome::Failed(why);
                    }
                    return finish_publish(&creds, &publish_id).await;
                }
                Err((why, access)) => {
                    return if access {
                        Outcome::Browser(why)
                    } else {
                        Outcome::Failed(why)
                    };
                }
            }
        }
    } else {
        let mut photos = vec![];
        for m in media
            .iter()
            .filter(|m| is_image(m) || m.starts_with("https://"))
        {
            if m.starts_with("https://") {
                photos.push(m.clone());
            } else if let Some(path) = {
                let _ = crate::storage::ensure_any_bot_output_local(app, &[], m).await;
                resolve_local(app, m)
            } {
                match stage_public(app, &path).await {
                    Ok(url) => photos.push(url),
                    Err(why) => return Outcome::Browser(why),
                }
            }
        }
        if photos.is_empty() {
            return Outcome::Failed(
                "TikTok photo posts need image files or https image URLs".into(),
            );
        }
        if photos.len() > 35 {
            return Outcome::Failed("TikTok takes up to 35 photos in one post".into());
        }
        let post_info = build_post_info(title, caption, true, &default_privacy, &options, settings);
        json!({
            "post_info": post_info,
            "source_info": {
                "source": "PULL_FROM_URL",
                "photo_cover_index": 0,
                "photo_images": photos
            },
            "post_mode": "DIRECT_POST",
            "media_type": "PHOTO"
        })
    };

    let path = if video.is_some() {
        "/v2/post/publish/video/init/"
    } else {
        "/v2/post/publish/content/init/"
    };
    match post_json(&creds.access_token, path, &init).await {
        Ok(v) => {
            let publish_id = v["data"]["publish_id"].as_str().unwrap_or("").to_string();
            if publish_id.is_empty() {
                return Outcome::Failed("TikTok did not return a publish id".into());
            }
            finish_publish(&creds, &publish_id).await
        }
        Err((why, access)) => {
            if access {
                Outcome::Browser(why)
            } else {
                Outcome::Failed(why)
            }
        }
    }
}

async fn post_json(token: &str, path: &str, body: &Value) -> Result<Value, (String, bool)> {
    let resp = client()
        .map_err(|e| (e, false))?
        .post(format!("{}{path}", api_base()))
        .bearer_auth(token)
        .header(header::CONTENT_TYPE, "application/json; charset=UTF-8")
        .json(body)
        .send()
        .await
        .map_err(|e| (format!("Could not reach TikTok: {e}"), true))?;
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if status.is_success() && api_ok(&v) {
        return Ok(v);
    }
    let access = status.as_u16() == 401
        || matches!(
            v["error"]["code"].as_str(),
            Some("access_token_invalid" | "scope_not_authorized" | "scope_permission_missed")
        );
    Err((
        format!("TikTok: {}", api_error(&v, "request failed")),
        access,
    ))
}

async fn finish_publish(creds: &Credentials, publish_id: &str) -> Outcome {
    match wait_published(&creds.access_token, publish_id).await {
        Ok(id) => {
            let handle = creds.creator.username.trim_start_matches('@');
            let url = if handle.is_empty() || id == publish_id {
                creds.creator.url()
            } else {
                format!("https://www.tiktok.com/@{handle}/video/{id}")
            };
            Outcome::Posted {
                url,
                external_id: id,
            }
        }
        Err(why) => Outcome::Failed(why),
    }
}

/// Reads creator-level figures for a linked TikTok account.
pub async fn stats(app: &AppState, api: &str) -> Result<Value, String> {
    let open_id = parse_user_key(api).ok_or("Invalid TikTok account key")?;
    let mut creds = ensure_token(&app.cfg.data_dir).await?;
    if creds.creator.open_id != open_id {
        return Err("TikTok account not connected".into());
    }
    refresh_creator(&mut creds).await?;
    let _ = save(&app.cfg.data_dir, &creds);
    let mut out = json!({
        "followers": creds.creator.followers,
        "posts": creds.creator.videos,
    });
    if let Ok(list) = video_list(&creds.access_token).await {
        let views: i64 = list.iter().filter_map(|v| v["view_count"].as_i64()).sum();
        out["views"] = json!(views);
        let mut top = list;
        top.sort_by_key(|v| {
            -(v["like_count"].as_i64().unwrap_or(0) + v["comment_count"].as_i64().unwrap_or(0))
        });
        out["top"] = json!(top
            .iter()
            .take(5)
            .map(|v| json!({
                "url": v["share_url"],
                "title": v["title"].as_str().unwrap_or("Video").chars().take(100).collect::<String>(),
                "views": v["view_count"],
                "likes": v["like_count"],
                "comments": v["comment_count"],
            }))
            .collect::<Vec<_>>());
    }
    Ok(out)
}

async fn video_list(token: &str) -> Result<Vec<Value>, String> {
    let resp = client()?
        .post(format!(
            "{}/v2/video/list/?fields=id,title,cover_image_url,share_url,view_count,like_count,comment_count,share_count,create_time",
            api_base()
        ))
        .bearer_auth(token)
        .header(header::CONTENT_TYPE, "application/json; charset=UTF-8")
        .json(&json!({ "max_count": 20 }))
        .send()
        .await
        .map_err(|_| "TikTok video list could not be reached")?;
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !api_ok(&v) {
        return Err(api_error(&v, "TikTok video list failed"));
    }
    Ok(v["data"]["videos"].as_array().cloned().unwrap_or_default())
}

/// Reads per-video metrics for a published TikTok video.
pub async fn video_stats(app: &AppState, video_id: &str) -> Result<Value, String> {
    let creds = ensure_token(&app.cfg.data_dir).await?;
    let resp = client()?
        .post(format!(
            "{}/v2/video/query/?fields=id,title,share_url,view_count,like_count,comment_count,share_count",
            api_base()
        ))
        .bearer_auth(&creds.access_token)
        .header(header::CONTENT_TYPE, "application/json; charset=UTF-8")
        .json(&json!({ "filters": { "video_ids": [video_id] } }))
        .send()
        .await
        .map_err(|_| "TikTok video query could not be reached")?;
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !api_ok(&v) {
        return Err(api_error(&v, "TikTok video query failed"));
    }
    let item = &v["data"]["videos"][0];
    Ok(json!({
        "views": item["view_count"],
        "likes": item["like_count"],
        "comments": item["comment_count"],
        "shares": item["share_count"],
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::Arc;

    thread_local! {
        pub(crate) static BASE: RefCell<Option<String>> = const { RefCell::new(None) };
        pub(crate) static AUTH: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    pub(crate) fn connect_for_test(data: &Path) {
        let c = Credentials {
            client_key: "tt-key".into(),
            client_secret: "tt-secret".into(),
            access_token: "tt-token".into(),
            refresh_token: "tt-refresh".into(),
            creator: Creator {
                open_id: "oid-1".into(),
                display_name: "Creator".into(),
                username: "creator".into(),
                followers: Some(12),
                videos: Some(3),
                ..Default::default()
            },
            ..Default::default()
        };
        save(data, &c).unwrap();
    }

    pub(crate) async fn mock() -> Arc<Mutex<Vec<(String, String)>>> {
        use axum::{Router, extract::Request, routing::any};
        let calls: Arc<Mutex<Vec<(String, String)>>> = Default::default();
        let log = calls.clone();
        let router = Router::new().fallback(any(move |req: Request| {
            let log = log.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap_or_default();
                log.lock().unwrap().push((format!("{method} {path}"), String::from_utf8_lossy(&body).into()));
                let ok = |data: Value| Json(json!({"data": data, "error": {"code": "ok", "message": ""}}));
                match (method.as_str(), path.as_str()) {
                    ("POST", "/v2/post/publish/creator_info/query/") => {
                        ok(json!({"privacy_level_options": ["PUBLIC_TO_EVERYONE", "SELF_ONLY"], "creator_username": "creator"}))
                    }
                    ("POST", "/v2/post/publish/video/init/") => ok(json!({"publish_id": "pub-1"})),
                    ("POST", "/v2/post/publish/content/init/") => ok(json!({"publish_id": "pub-p"})),
                    ("POST", "/v2/post/publish/status/fetch/") => {
                        ok(json!({"status": "PUBLISH_COMPLETE", "publicaly_available_post_id": ["vid-9"]}))
                    }
                    ("GET", "/v2/user/info/") => ok(json!({"user": {
                        "open_id": "oid-1", "display_name": "Creator", "username": "creator",
                        "follower_count": 12, "video_count": 3, "likes_count": 40
                    }})),
                    ("POST", "/v2/video/list/") => ok(json!({"videos": [
                        {"id": "vid-9", "title": "Clip", "share_url": "https://www.tiktok.com/@creator/video/vid-9", "view_count": 80, "like_count": 5, "comment_count": 1}
                    ]})),
                    ("POST", "/v2/video/query/") => ok(json!({"videos": [
                        {"id": "vid-9", "view_count": 80, "like_count": 5, "comment_count": 1, "share_count": 2}
                    ]})),
                    _ => Json(json!({"error": {"code": "invalid_params", "message": "unknown"}})),
                }
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        BASE.with(|b| *b.borrow_mut() = Some(format!("http://{addr}")));
        calls
    }

    fn app() -> AppState {
        let dir = std::env::temp_dir().join(format!("zev-tiktok-test-{}", crate::short_id()));
        crate::ai::tests::app(&dir)
    }

    #[test]
    fn pkce_is_hex_sha256() {
        assert_eq!(pkce_challenge("abc").len(), 64);
        assert!(pkce_challenge("abc").chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(pkce_challenge("abc"), pkce_challenge("abd"));
    }

    #[test]
    fn parses_user_key_and_chunks() {
        assert_eq!(parse_user_key("tiktok:user:oid-1"), Some("oid-1"));
        assert_eq!(parse_user_key("tiktok:user:"), None);
        assert_eq!(chunk_plan(1_000), (1_000, 1));
        assert_eq!(chunk_plan(70 * 1024 * 1024).1, 7);
        assert_eq!(pick_privacy(&["SELF_ONLY".into()]), "SELF_ONLY");
        assert_eq!(
            pick_privacy(&["SELF_ONLY".into(), "PUBLIC_TO_EVERYONE".into()]),
            "PUBLIC_TO_EVERYONE"
        );
    }

    #[tokio::test]
    async fn video_url_posts_go_through_content_posting_api() {
        let app = app();
        connect_for_test(&app.cfg.data_dir);
        mock().await;
        let Outcome::Posted { url, external_id } = publish(
            &app,
            "tiktok:user:oid-1",
            "Clip",
            "Hello TikTok",
            &["https://cdn.test/a.mp4".into()],
        )
        .await
        else {
            panic!("not posted")
        };
        assert_eq!(external_id, "vid-9");
        assert_eq!(url, "https://www.tiktok.com/@creator/video/vid-9");
        assert!(matches!(
            publish(&app, "tiktok:user:oid-1", "Hi", "Hello", &[]).await,
            Outcome::Failed(_)
        ));
    }

    #[tokio::test]
    async fn stats_come_from_user_info_and_video_list() {
        let app = app();
        connect_for_test(&app.cfg.data_dir);
        mock().await;
        let s = stats(&app, "tiktok:user:oid-1").await.unwrap();
        assert_eq!(s["followers"], 12);
        assert_eq!(s["views"], 80);
        let v = video_stats(&app, "vid-9").await.unwrap();
        assert_eq!(v["likes"], 5);
    }
}
