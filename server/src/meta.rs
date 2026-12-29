//! Facebook Pages and Instagram professional accounts through Meta's Graph API (ADR 0029).
//!
//! The owner saves their Meta app's ID and secret in Apps, connects once with Facebook Login and
//! picks which Pages and Instagram accounts belong to which brand. The tokens stay sealed on the
//! server: no bot or model ever sees them. A scheduled planner post to such a profile is published
//! here, and the profile's daily figures are read here; every other profile still goes to the
//! social bot's browser. When a post could not reach Meta at all (not connected, a missing
//! permission) it goes to the browser instead; once a request that can publish has been sent, a
//! failure is reported as it is, so a post is never published twice.
use crate::{ApiError, AppState, Res, bad, owner_auth, owner_request, vault};
use axum::{
    Json,
    body::Body,
    extract::{Path as UrlPath, Query, State},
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

const VERSION: &str = "v27.0";
/// What ZevBot asks for when no Facebook Login for Business configuration is saved.
const SCOPES: &[&str] = &[
    "pages_show_list",
    "pages_read_engagement",
    "pages_manage_posts",
    "pages_manage_engagement",
    "read_insights",
    "business_management",
    "instagram_basic",
    "instagram_content_publish",
    "instagram_manage_comments",
    "instagram_manage_insights",
];
/// Staged media stays reachable this long: Meta fetches it within minutes.
const MEDIA_SECONDS: u64 = 6 * 3600;
const COOKIE: &str = "__Host-zev_meta";

#[derive(Default, Clone, Serialize, Deserialize)]
struct Credentials {
    app_id: String,
    app_secret: String,
    #[serde(default)]
    config_id: String,
    /// The long-lived user token; Page tokens made from it do not expire.
    #[serde(default)]
    user: String,
    #[serde(default)]
    user_expires: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    granted: Vec<String>,
    #[serde(default)]
    accounts: Vec<Account>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Account {
    /// "facebook" (a Page) or "instagram" (the professional account linked to a Page).
    kind: String,
    id: String,
    name: String,
    /// The Page this account belongs to (itself for a Page).
    page: String,
    token: String,
}

impl Account {
    fn key(&self) -> String {
        format!("meta:{}:{}", self.kind, self.id)
    }
    fn url(&self) -> String {
        if self.kind == "instagram" {
            format!("https://www.instagram.com/{}/", self.name)
        } else {
            format!("https://www.facebook.com/{}", self.id)
        }
    }
}

struct Pending {
    session: String,
    expires: u64,
    app: String,
    ads_reporting: bool,
    ads_management: bool,
}
static PENDING: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
static IO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
fn pending() -> &'static Mutex<HashMap<String, Pending>> {
    PENDING.get_or_init(Default::default)
}

fn graph() -> String {
    #[cfg(test)]
    if let Some(base) = tests::BASE.with(|b| b.borrow().clone()) {
        return base;
    }
    format!("https://graph.facebook.com/{VERSION}")
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|_| "Cannot create Meta client".into())
}

fn load(data: &Path) -> Result<Credentials, String> {
    let path = data.join("meta.json");
    let mut c = if !path.exists() {
        Credentials::default()
    } else {
        let sealed: vault::Sealed =
            serde_json::from_slice(&std::fs::read(path).map_err(|_| "Cannot read Meta connection")?)
                .map_err(|_| "Invalid Meta connection")?;
        serde_json::from_slice(&vault::unseal(data, "meta-oauth", &sealed)?)
            .map_err(|_| "Invalid Meta configuration".to_string())?
    };
    if (c.app_id.is_empty() || c.app_secret.is_empty())
        && let Some((id, sec)) = crate::integrations::meta_oauth(data)
    {
        c.app_id = id;
        c.app_secret = sec;
    }
    Ok(c)
}

fn save(data: &Path, c: &Credentials) -> Result<(), String> {
    let sealed = vault::seal(
        data,
        "meta-oauth",
        &serde_json::to_vec(c).map_err(|_| "Cannot encode Meta connection")?,
    )?;
    vault::private_write(
        &data.join("meta.json"),
        &serde_json::to_vec(&sealed).map_err(|_| "Cannot encode Meta connection")?,
    )
}

fn origin() -> Option<String> {
    std::env::var("ZEV_OWNER_ORIGIN").ok().and_then(|s| vault::origin(&s).ok())
}

fn redirect_uri() -> Result<String, ApiError> {
    origin()
        .map(|o| format!("{o}/oauth/meta/callback"))
        .ok_or_else(|| bad("Configure the owner's HTTPS origin first"))
}

/// HMAC-SHA256 of the token with the app secret, which Meta can require on every call.
fn proof(secret: &str, token: &str) -> String {
    let mut key = [0u8; 64];
    if secret.len() > 64 {
        key[..32].copy_from_slice(&Sha256::digest(secret.as_bytes()));
    } else {
        key[..secret.len()].copy_from_slice(secret.as_bytes());
    }
    let pad = |b: u8| key.iter().map(|k| k ^ b).collect::<Vec<u8>>();
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(token.as_bytes()).finalize();
    let outer = Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn connected(data: &Path) -> bool {
    load(data).is_ok_and(|c| !c.user.is_empty())
}

// ---------------------------------------------------------------------------------------------
// Graph calls

#[derive(Debug)]
struct GraphError {
    message: String,
    /// Meta answered that the token or a permission is missing: nothing was published.
    access: bool,
}

impl GraphError {
    fn text(self) -> String {
        self.message
    }
}

async fn call(
    post: bool,
    path: &str,
    params: &[(&str, String)],
    token: &str,
    secret: &str,
) -> Result<Value, GraphError> {
    let net = |_| GraphError { message: "Meta could not be reached".into(), access: false };
    let mut all: Vec<(&str, String)> = params.to_vec();
    all.push(("access_token", token.to_string()));
    all.push(("appsecret_proof", proof(secret, token)));
    let url = format!("{}/{}", graph(), path.trim_start_matches('/'));
    let c = client().map_err(|m| GraphError { message: m, access: false })?;
    let request = if post { c.post(url).form(&all) } else { c.get(url).query(&all) };
    let response = request.send().await.map_err(net)?;
    let ok = response.status().is_success();
    let v: Value = response.json().await.unwrap_or(Value::Null);
    if ok && v.get("error").is_none() {
        return Ok(v);
    }
    let e = &v["error"];
    let code = e["code"].as_i64().unwrap_or(0);
    let message = e["error_user_msg"]
        .as_str()
        .or_else(|| e["message"].as_str())
        .unwrap_or("Meta refused the request")
        .chars()
        .take(300)
        .collect();
    Err(GraphError { message, access: matches!(code, 3 | 10 | 102 | 190 | 200..=299) })
}

// ---------------------------------------------------------------------------------------------
// HTTP: /api/connections/meta

fn needed(c: &Credentials) -> Vec<&'static str> {
    SCOPES.iter().copied().filter(|s| !c.granted.iter().any(|g| g == s)).collect()
}

pub async fn status(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let c = {
        let _guard = IO.lock().await;
        load(&app.cfg.data_dir).map_err(bad)?
    };
    let linked = crate::planner::api_profiles(&app.db.conn());
    let accounts: Vec<Value> = c
        .accounts
        .iter()
        .map(|a| {
            let key = a.key();
            json!({
                "key": key,
                "kind": a.kind,
                "id": a.id,
                "name": a.name,
                "url": a.url(),
                "linked": linked.iter().filter(|l| l["api"] == key.as_str()).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Json(json!({
        "configured": !c.app_id.is_empty(),
        "connected": !c.user.is_empty(),
        "appId": c.app_id,
        "configId": c.config_id,
        "name": c.name,
        "missing": if c.user.is_empty() { vec![] } else { needed(&c) },
        "accounts": accounts,
        "expiresAt": (c.user_expires > 0).then_some(c.user_expires),
        "redirectUri": redirect_uri().ok(),
    })))
}

pub async fn configure(State(app): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let id = body["appId"].as_str().unwrap_or("").trim();
    let secret = body["appSecret"].as_str().unwrap_or("").trim();
    let config = body["configId"].as_str().unwrap_or("").trim();
    let digits = |s: &str, max: usize| s.len() <= max && s.bytes().all(|b| b.is_ascii_digit());
    if id.len() < 5 || !digits(id, 30) || !digits(config, 30) {
        return Err(bad("Enter the Meta App ID (numbers only) and, if you made one, the Configuration ID"));
    }
    let old = load(&app.cfg.data_dir).map_err(bad)?;
    let secret = if secret.is_empty() && old.app_id == id {
        old.app_secret.clone()
    } else {
        secret.to_string()
    };
    if secret.is_empty() || secret.len() > 128 || !secret.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(bad("Enter the App secret from App settings > Basic"));
    }
    // Another app's tokens can't be used with this one.
    let c = if old.app_id == id && old.app_secret == secret {
        Credentials { config_id: config.into(), ..old }
    } else {
        Credentials { app_id: id.into(), app_secret: secret, config_id: config.into(), ..Default::default() }
    };
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    pending().lock().unwrap().clear();
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct ConnectOptions {
    #[serde(default)]
    ads_reporting: bool,
    #[serde(default)]
    ads_management: bool,
}

pub async fn connect(State(app): State<AppState>, Query(options): Query<ConnectOptions>, headers: HeaderMap) -> Result<Response, ApiError> {
    owner_request(&headers)?;
    if !owner_auth::enabled() || !owner_auth::authorized(&headers, true) {
        return Err(bad("Complete owner Authenticator setup first"));
    }
    let _guard = IO.lock().await;
    let c = load(&app.cfg.data_dir).map_err(bad)?;
    if c.app_id.is_empty() {
        return Err(bad("Save the Meta App ID and secret first"));
    }
    let state = owner_auth::token();
    let mut url = reqwest::Url::parse(&format!("https://www.facebook.com/{VERSION}/dialog/oauth")).unwrap();
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("client_id", &c.app_id)
            .append_pair("redirect_uri", &redirect_uri()?)
            .append_pair("state", &state)
            .append_pair("response_type", "code");
        if c.config_id.is_empty() {
            let mut scopes = SCOPES.to_vec();
            let mut rerequest = !c.user.is_empty() && !needed(&c).is_empty();
            if options.ads_reporting || options.ads_management {
                scopes.push("ads_read");
                if options.ads_management || c.granted.iter().any(|scope| scope == "ads_management") {
                    scopes.push("ads_management");
                }
                rerequest = true;
            }
            if rerequest {
                q.append_pair("auth_type", "rerequest");
            }
            q.append_pair("scope", &scopes.join(","));
        } else {
            q.append_pair("config_id", &c.config_id);
        }
    }
    let mut states = pending().lock().unwrap();
    states.retain(|_, p| p.expires > owner_auth::now());
    if states.len() >= 16 {
        return Err(bad("Too many pending Meta connections"));
    }
    states.insert(
        state.clone(),
        Pending { session: owner_auth::session_id(&headers).unwrap_or_default(), expires: owner_auth::now() + 600, app: c.app_id, ads_reporting: options.ads_reporting || options.ads_management, ads_management: options.ads_management },
    );
    let mut r = Json(json!({"url": url.as_str()})).into_response();
    r.headers_mut().insert(header::SET_COOKIE, owner_auth::set_cookie(COOKIE, &state, 600, "Lax").parse().unwrap());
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
        Ok(()) => "Facebook and Instagram are connected. You can close this window and return to ZevBot to choose which Pages and accounts go to which brand.".to_string(),
        Err(e) => format!(
            "Meta connection was not completed: {}. Return to ZevBot and start Connect again.",
            e.replace('<', "").replace('&', "and")
        ),
    };
    let mut r = (
        if result.is_ok() { StatusCode::OK } else { StatusCode::BAD_REQUEST },
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        format!("<!doctype html><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex,nofollow\"><title>ZevBot</title><style>body{{background:#171716;color:#f5f5f5;font:18px system-ui;max-width:34rem;margin:18vh auto;padding:24px;line-height:1.6}}a{{color:inherit}}</style><p>{body}</p><a href=\"/app\">Return to ZevBot</a>"),
    )
        .into_response();
    r.headers_mut().insert(header::SET_COOKIE, owner_auth::set_cookie(COOKIE, "", 0, "Lax").parse().unwrap());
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
        return Err("Facebook Login was cancelled or declined".into());
    }
    let code = q.code.filter(|s| s.len() < 4096).ok_or("Facebook sent no code")?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir)?;
    if c.app_id != p.app {
        return Err("the Meta app changed during sign-in".into());
    }
    let redirect = redirect_uri().map_err(|_| "the redirect address is not set")?;
    let short = exchange(&[
        ("client_id", c.app_id.clone()),
        ("client_secret", c.app_secret.clone()),
        ("redirect_uri", redirect),
        ("code", code),
    ])
    .await?;
    let long = exchange(&[
        ("grant_type", "fb_exchange_token".into()),
        ("client_id", c.app_id.clone()),
        ("client_secret", c.app_secret.clone()),
        ("fb_exchange_token", short["access_token"].as_str().unwrap_or("").into()),
    ])
    .await?;
    let previous_grants = c.granted.clone();
    c.user = long["access_token"].as_str().filter(|t| !t.is_empty()).ok_or("Meta sent no token")?.into();
    c.user_expires = long["expires_in"].as_u64().map(|s| owner_auth::now() + s).unwrap_or(0);
    refresh_accounts(&mut c).await?;
    if p.ads_reporting && !c.granted.iter().any(|s| s == "ads_read") {
        return Err("Meta did not grant ads_read. Check the app's Marketing API permissions and Login for Business configuration.".into());
    }
    if p.ads_management && !c.granted.iter().any(|s| s == "ads_management") {
        return Err("Meta did not grant ads_management. Check the Marketing API permission in Meta Developer settings.".into());
    }
    if p.ads_reporting && previous_grants.iter().any(|s| (SCOPES.contains(&s.as_str()) || s == "ads_management") && !c.granted.contains(s)) {
        return Err("Meta omitted previously granted social permissions. Keep your existing connection and use a read-only System User Token for Ads.".into());
    }
    save(&app.cfg.data_dir, &c)
}

async fn exchange(params: &[(&str, String)]) -> Result<Value, String> {
    let r = client()?
        .get(format!("{}/oauth/access_token", graph()))
        .query(params)
        .send()
        .await
        .map_err(|_| "Meta could not be reached")?;
    let ok = r.status().is_success();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if !ok || v["access_token"].as_str().is_none() {
        let m = v["error"]["message"].as_str().unwrap_or("Meta rejected the code, the App ID or the App secret");
        return Err(m.chars().take(200).collect());
    }
    Ok(v)
}

/// Reads the owner's name, their granted permissions, their Pages and their Instagram accounts.
async fn refresh_accounts(c: &mut Credentials) -> Result<(), String> {
    let me = call(false, "me", &[("fields", "id,name".into())], &c.user, &c.app_secret).await.map_err(GraphError::text)?;
    c.name = me["name"].as_str().unwrap_or("").chars().take(120).collect();
    let perms = call(false, "me/permissions", &[], &c.user, &c.app_secret).await.map_err(GraphError::text)?;
    c.granted = perms["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["status"] == "granted")
        .filter_map(|p| p["permission"].as_str().map(String::from))
        .collect();
    let pages = call(
        false,
        "me/accounts",
        &[("fields", "id,name,access_token,instagram_business_account{id,username}".into()), ("limit", "100".into())],
        &c.user,
        &c.app_secret,
    )
    .await
    .map_err(GraphError::text)?;
    let mut accounts = vec![];
    for p in pages["data"].as_array().into_iter().flatten() {
        let (Some(id), Some(token)) = (p["id"].as_str(), p["access_token"].as_str()) else { continue };
        let name: String = p["name"].as_str().unwrap_or(id).chars().take(120).collect();
        accounts.push(Account { kind: "facebook".into(), id: id.into(), name, page: id.into(), token: token.into() });
        let ig = &p["instagram_business_account"];
        if let Some(ig_id) = ig["id"].as_str() {
            accounts.push(Account {
                kind: "instagram".into(),
                id: ig_id.into(),
                name: ig["username"].as_str().unwrap_or(ig_id).chars().take(120).collect(),
                page: id.into(),
                token: token.into(),
            });
        }
    }
    c.accounts = accounts;
    Ok(())
}

pub async fn refresh(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir).map_err(bad)?;
    if c.user.is_empty() {
        return Err(bad("Connect Facebook first"));
    }
    refresh_accounts(&mut c).await.map_err(|e| bad(format!("Meta: {e}")))?;
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    Ok(Json(json!({"ok": true, "accounts": c.accounts.len()})))
}

pub async fn disconnect(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir).map_err(bad)?;
    let user = std::mem::take(&mut c.user);
    let secret = c.app_secret.clone();
    c.user_expires = 0;
    c.name.clear();
    c.granted.clear();
    c.accounts.clear();
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    pending().lock().unwrap().clear();
    // Removes ZevBot's access in Facebook too, so nothing is left behind there.
    let revoked = user.is_empty()
        || client()
            .map_err(bad)?
            .delete(format!("{}/me/permissions", graph()))
            .query(&[("access_token", user.as_str()), ("appsecret_proof", &proof(&secret, &user))])
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
    Ok(Json(json!({"ok": true, "revoked": revoked})))
}

/// Adds a connected Page or Instagram account to a brand as a planner profile that posts through
/// the API (or marks the brand's existing profile with the same name).
pub async fn link(State(app): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Res {
    owner_request(&headers)?;
    let key = body["account"].as_str().unwrap_or("");
    let brand = body["brandId"].as_str().ok_or_else(|| bad("Pick a brand"))?;
    let a = {
        let _guard = IO.lock().await;
        load(&app.cfg.data_dir).map_err(bad)?.accounts.into_iter().find(|a| a.key() == key)
    }
    .ok_or_else(|| bad("That account is not connected; refresh the list"))?;
    let handle = if a.kind == "instagram" { format!("@{}", a.name) } else { a.name.clone() };
    let id = crate::planner::link_api_profile(&app, brand, &a.kind, &handle, &a.url(), &key).map_err(bad)?;
    Ok(Json(json!({"ok": true, "profileId": id})))
}

// ---------------------------------------------------------------------------------------------
// Media Meta fetches: copies of the post's files under unguessable names, for a few hours.

fn media_dir(data: &Path) -> PathBuf {
    data.join("meta-media")
}

fn kind_of(name: &str) -> (&'static str, bool) {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => ("image/jpeg", false),
        "png" => ("image/png", false),
        "webp" => ("image/webp", false),
        "gif" => ("image/gif", false),
        "mp4" | "m4v" => ("video/mp4", true),
        "mov" => ("video/quicktime", true),
        "webm" => ("video/webm", true),
        _ => ("application/octet-stream", false),
    }
}

fn is_video(name: &str) -> bool {
    let path = name.split(['?', '#']).next().unwrap_or(name);
    kind_of(path).1
}

pub async fn media(State(app): State<AppState>, UrlPath(name): UrlPath<String>) -> Response {
    let (stem, ext) = name.split_once('.').unwrap_or((&name, ""));
    let valid = stem.len() == 64
        && stem.bytes().all(|b| b.is_ascii_hexdigit())
        && (1..=5).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_alphanumeric());
    let path = {
        let primary = media_dir(&app.cfg.data_dir).join(&name);
        if primary.exists() {
            primary
        } else {
            app.cfg.data_dir.join("public-media").join(&name)
        }
    };
    let fresh = |m: &std::fs::Metadata| {
        m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() < MEDIA_SECONDS)
    };
    let Some(meta) = valid.then(|| std::fs::symlink_metadata(&path).ok()).flatten().filter(|m| m.is_file() && fresh(m)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(file) = tokio::fs::File::open(&path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let size = meta.len();
    let body = if size == 0 { Body::empty() } else { crate::files::file_body(file, 0, size - 1) };
    (
        [
            (header::CONTENT_TYPE, kind_of(&name).0.to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
            (header::HeaderName::from_static("x-robots-tag"), "noindex".to_string()),
        ],
        body,
    )
        .into_response()
}

/// Finds a post's media file: an /outputs file of the social bot (or any bot), or a workspace file.
fn open_local(app: &AppState, bots: &[String], m: &str) -> Option<(std::fs::File, String)> {
    let name = m.trim();
    let mut all: Vec<String> = bots.to_vec();
    all.extend(app.db.bots().into_iter().map(|b| b.id));
    if let Some(rest) = name.strip_prefix("/outputs/").or_else(|| name.strip_prefix("outputs/")) {
        return all.iter().find_map(|b| crate::broker_files::open_named(app, b, rest, true).ok()).map(|(f, _)| (f, rest.to_string()));
    }
    let rest = name.trim_start_matches('/').trim_start_matches("workspace/");
    if let Ok((f, _)) = crate::broker_files::open_named(app, "", rest, false) {
        return Some((f, rest.to_string()));
    }
    all.iter().find_map(|b| crate::broker_files::open_named(app, b, rest, true).ok()).map(|(f, _)| (f, rest.to_string()))
}

struct Item {
    url: String,
    video: bool,
}

/// Public URLs for the post's media. Instagram takes only JPEG pictures, so others are converted.
async fn stage(app: &AppState, bots: &[String], media: &[String], instagram: bool) -> Result<Vec<Item>, String> {
    let dir = media_dir(&app.cfg.data_dir);
    let _ = std::fs::create_dir_all(&dir);
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() > MEDIA_SECONDS) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let mut out = vec![];
    for m in media {
        if m.starts_with("https://") {
            out.push(Item { url: m.clone(), video: is_video(m) });
            continue;
        }
        let base = origin().ok_or("the owner's HTTPS address is not set, so Meta can't fetch the files")?;
        let _ = crate::storage::ensure_any_bot_output_local(app, bots, m).await;
        let (mut file, name) = open_local(app, bots, m).ok_or_else(|| format!("could not find the file {m}"))?;
        let (_, video) = kind_of(&name);
        let ext = name.rsplit('.').next().filter(|e| e.len() <= 5 && *e != name).unwrap_or("bin").to_ascii_lowercase();
        let token = owner_auth::token();
        let staged = dir.join(format!("{token}.{ext}"));
        let mut target = std::fs::OpenOptions::new().write(true).create_new(true).open(&staged).map_err(|_| "could not stage the media")?;
        std::io::copy(&mut file, &mut target).map_err(|_| "could not stage the media")?;
        drop(target);
        let mut public = format!("{token}.{ext}");
        if instagram && !video && !matches!(ext.as_str(), "jpg" | "jpeg") {
            let jpeg = dir.join(format!("{token}.jpg"));
            let mut c = tokio::process::Command::new("ffmpeg");
            c.env_clear()
                .env("PATH", "/usr/bin:/bin")
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&staged)
                .args(["-frames:v", "1", "-q:v", "2", "-map_metadata", "-1"])
                .arg(&jpeg);
            let ok = crate::broker::captured(c, 60).await.is_ok_and(|s| s.starts_with("Exit: 0"));
            let _ = std::fs::remove_file(&staged);
            if !ok || !jpeg.exists() {
                return Err(format!("could not turn {m} into a JPEG for Instagram"));
            }
            public = format!("{token}.jpg");
        }
        out.push(Item { url: format!("{base}/media/{public}"), video });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Publishing

pub enum Outcome {
    Posted(String),
    /// Nothing reached Meta: the social bot's browser may publish it instead.
    Browser(String),
    Failed(String),
}

/// Publishes one planner target through the API. `api` is the profile's link, `meta:<kind>:<id>`.
pub async fn publish(app: &AppState, bots: &[String], api: &str, caption: &str, media: &[String]) -> Outcome {
    publish_with_settings(app, bots, api, caption, media, &json!({})).await.0
}

pub fn build_instagram_single_params(
    url: &str,
    video: bool,
    caption: &str,
    settings: &Value,
    cover_url: Option<&str>,
) -> Vec<(String, String)> {
    let media_type_opt = settings["mediaType"].as_str().map(|s| s.trim().to_ascii_uppercase());
    let mut params: Vec<(String, String)> = if matches!(media_type_opt.as_deref(), Some("STORIES")) {
        if video {
            vec![("media_type".into(), "STORIES".into()), ("video_url".into(), url.into())]
        } else {
            vec![("media_type".into(), "STORIES".into()), ("image_url".into(), url.into())]
        }
    } else if video {
        let mut p = vec![
            ("media_type".into(), "REELS".into()),
            ("video_url".into(), url.into()),
            ("caption".into(), caption.into()),
        ];
        let share = settings["shareToFeed"].as_bool().unwrap_or(true);
        p.push(("share_to_feed".into(), if share { "true" } else { "false" }.into()));
        if let Some(cov) = cover_url.filter(|s| !s.is_empty()) {
            p.push(("cover_url".into(), cov.into()));
        } else if let Some(off) = settings["thumbOffset"].as_u64() {
            p.push(("thumb_offset".into(), off.to_string()));
        }
        if let Some(audio) = settings["audioName"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            p.push(("audio_name".into(), audio.chars().take(120).collect()));
        }
        p
    } else {
        let mut p = vec![("image_url".into(), url.into()), ("caption".into(), caption.into())];
        if let Some(alt) = settings["altText"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            p.push(("alt_text".into(), alt.chars().take(500).collect()));
        }
        p
    };
    if let Some(loc) = settings["locationId"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        params.push(("location_id".into(), loc.chars().take(64).collect()));
    }
    let collabs: Vec<String> = if let Some(arr) = settings["collaborators"].as_array() {
        arr.iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().trim_start_matches('@').to_string())
            .filter(|s| !s.is_empty())
            .take(3)
            .collect()
    } else if let Some(s) = settings["collaborators"].as_str() {
        s.split(',')
            .map(|x| x.trim().trim_start_matches('@').to_string())
            .filter(|x| !x.is_empty())
            .take(3)
            .collect()
    } else {
        vec![]
    };
    if !collabs.is_empty() && !matches!(media_type_opt.as_deref(), Some("STORIES")) {
        params.push(("collaborators".into(), json!(collabs).to_string()));
    }
    params
}

fn parse_unix_schedule(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(ts) = s.parse::<i64>() {
        return Some(ts);
    }
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.timestamp())
}

pub fn build_facebook_extra_params(settings: &Value, is_video_post: bool, thumb_url: Option<&str>) -> Vec<(String, String)> {
    let mut out = vec![];
    if is_video_post {
        if let Some(t) = settings["title"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            out.push(("title".into(), t.chars().take(255).collect()));
        }
        if let Some(th) = thumb_url.filter(|s| !s.is_empty()) {
            out.push(("thumb".into(), th.into()));
        }
    }
    let sched = settings["scheduledPublishTime"].as_str().and_then(parse_unix_schedule);
    if let Some(ts) = sched {
        out.push(("published".into(), "false".into()));
        out.push(("scheduled_publish_time".into(), ts.to_string()));
    } else if let Some(pub_flag) = settings["published"].as_bool() {
        if !pub_flag {
            out.push(("published".into(), "false".into()));
        }
    }
    out
}

pub async fn publish_with_settings(
    app: &AppState,
    bots: &[String],
    api: &str,
    caption: &str,
    media: &[String],
    settings: &Value,
) -> (Outcome, Option<String>) {
    let account = {
        let _guard = IO.lock().await;
        load(&app.cfg.data_dir).ok().filter(|c| !c.user.is_empty()).and_then(|c| {
            let secret = c.app_secret.clone();
            c.accounts.into_iter().find(|a| a.key() == api).map(|a| (a, secret))
        })
    };
    let Some((a, secret)) = account else {
        return (Outcome::Browser("Facebook and Instagram are not connected in Apps, or this account is no longer in the list".into()), None);
    };
    if a.kind == "instagram" {
        if media.is_empty() {
            return (Outcome::Failed("Instagram needs a picture or a video".into()), None);
        }
        if media.len() > 10 {
            return (Outcome::Failed("Instagram takes up to 10 pictures or videos in one post".into()), None);
        }
        if caption.chars().count() > 2200 {
            return (Outcome::Failed("Instagram captions can be up to 2,200 characters".into()), None);
        }
    } else if media.len() > 1 && media.iter().any(|m| is_video(m)) {
        return (Outcome::Failed("A Facebook post can have one video, or pictures without a video".into()), None);
    }
    let items = match stage(app, bots, media, a.kind == "instagram").await {
        Ok(items) => items,
        Err(e) => return (Outcome::Browser(e), None),
    };
    let cover_or_thumb_raw = if a.kind == "instagram" {
        settings["coverUrl"].as_str().map(str::trim).filter(|s| !s.is_empty())
    } else {
        settings["thumbnail"].as_str().map(str::trim).filter(|s| !s.is_empty())
    };
    let staged_cover: Option<String> = if let Some(raw) = cover_or_thumb_raw {
        if raw.starts_with("https://") {
            Some(raw.to_string())
        } else {
            stage(app, bots, &[raw.to_string()], false)
                .await
                .ok()
                .and_then(|v| v.into_iter().next().map(|i| i.url))
        }
    } else {
        None
    };
    let result = if a.kind == "instagram" {
        instagram(&a, &secret, caption, &items, settings, staged_cover.as_deref()).await
    } else {
        facebook(&a, &secret, caption, &items, settings, staged_cover.as_deref()).await
    };
    match result {
        Ok((url, ext_id)) => (Outcome::Posted(url), Some(ext_id)),
        Err((e, false)) if e.access => (Outcome::Browser(format!("Meta: {}", e.message)), None),
        Err((e, _)) => (Outcome::Failed(format!("Meta: {}", e.message)), None),
    }
}

/// The error and whether something may already be public.
type Step<T> = Result<T, (GraphError, bool)>;

fn absolute(link: &str) -> String {
    if link.starts_with('/') { format!("https://www.facebook.com{link}") } else { link.to_string() }
}

async fn facebook(
    a: &Account,
    secret: &str,
    caption: &str,
    items: &[Item],
    settings: &Value,
    thumb_url: Option<&str>,
) -> Step<(String, String)> {
    let t = a.token.as_str();
    let id = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let is_video_post = matches!(items, [one] if one.video);
    let extra = build_facebook_extra_params(settings, is_video_post, thumb_url);
    let object = match items {
        [] => {
            let mut params: Vec<(&str, String)> = vec![("message", caption.into())];
            params.extend(extra.iter().map(|(k, v)| (k.as_str(), v.clone())));
            let v = call(true, &format!("{}/feed", a.id), &params, t, secret).await.map_err(|e| (e, false))?;
            id(&v, "id")
        }
        [one] if one.video => {
            let mut params: Vec<(&str, String)> = vec![("file_url", one.url.clone()), ("description", caption.into())];
            params.extend(extra.iter().map(|(k, v)| (k.as_str(), v.clone())));
            let v = call(true, &format!("{}/videos", a.id), &params, t, secret)
                .await
                .map_err(|e| (e, false))?;
            id(&v, "id")
        }
        [one] => {
            let mut params: Vec<(&str, String)> = vec![("url", one.url.clone()), ("caption", caption.into())];
            params.extend(extra.iter().map(|(k, v)| (k.as_str(), v.clone())));
            let v = call(true, &format!("{}/photos", a.id), &params, t, secret)
                .await
                .map_err(|e| (e, false))?;
            let post = id(&v, "post_id");
            if post.is_empty() { id(&v, "id") } else { post }
        }
        many => {
            let mut attached = vec![];
            for (i, m) in many.iter().enumerate() {
                let v = call(true, &format!("{}/photos", a.id), &[("url", m.url.clone()), ("published", "false".into())], t, secret)
                    .await
                    .map_err(|e| (e, false))?;
                attached.push((format!("attached_media[{i}]"), json!({"media_fbid": id(&v, "id")}).to_string()));
            }
            let mut params: Vec<(&str, String)> = vec![("message", caption.into())];
            params.extend(attached.iter().map(|(k, v)| (k.as_str(), v.clone())));
            params.extend(extra.iter().map(|(k, v)| (k.as_str(), v.clone())));
            let v = call(true, &format!("{}/feed", a.id), &params, t, secret).await.map_err(|e| (e, false))?;
            id(&v, "id")
        }
    };
    if object.is_empty() {
        return Err((GraphError { message: "Meta answered without a post id; check the Page before retrying".into(), access: false }, true));
    }
    if let Some(comment) = settings["firstComment"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = call(true, &format!("{object}/comments"), &[("message", comment.chars().take(2000).collect())], t, secret).await {
            if e.access {
                eprintln!("Meta Facebook firstComment skipped for {object} (reconnect Meta in Apps for pages_manage_engagement): {}", e.message);
            } else {
                eprintln!("Meta Facebook firstComment warning for {object}: {}", e.message);
            }
        }
    }
    let link = call(false, &object, &[("fields", "permalink_url".into())], t, secret)
        .await
        .ok()
        .and_then(|v| v["permalink_url"].as_str().map(absolute))
        .unwrap_or_else(|| format!("https://www.facebook.com/{object}"));
    Ok((link, object))
}

/// Updates an already-published Facebook Page post (caption/message or published state).
pub async fn update_facebook_post(
    app: &AppState,
    api: &str,
    post_id: &str,
    caption: Option<&str>,
    settings: &Value,
) -> Result<Value, String> {
    if post_id.trim().is_empty() {
        return Err("Missing Facebook post id".into());
    }
    let account = {
        let _guard = IO.lock().await;
        load(&app.cfg.data_dir).ok().filter(|c| !c.user.is_empty()).and_then(|c| {
            let secret = c.app_secret.clone();
            c.accounts.into_iter().find(|a| a.key() == api).map(|a| (a, secret))
        })
    };
    let Some((a, secret)) = account else {
        return Err("Facebook account is not connected in Apps".into());
    };
    let mut params: Vec<(&str, String)> = vec![];
    if let Some(cap) = caption {
        params.push(("message", cap.chars().take(5000).collect()));
    }
    if let Some(pub_flag) = settings["published"].as_bool() {
        params.push(("is_published", if pub_flag { "true" } else { "false" }.into()));
    }
    if params.is_empty() {
        return Err("Nothing to update on Facebook post".into());
    }
    call(true, post_id, &params, &a.token, &secret)
        .await
        .map_err(|e| format!("Facebook update failed: {}", e.message))?;
    Ok(json!({ "platform": "facebook", "postId": post_id, "updated": true }))
}

fn poll_every(video: bool) -> Duration {
    if cfg!(test) {
        Duration::from_millis(5)
    } else if video {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(2)
    }
}

/// Waits until Instagram has processed a container (videos can take minutes).
async fn ready(a: &Account, secret: &str, container: &str, video: bool) -> Step<()> {
    let tries = if video { 180 } else { 30 };
    for _ in 0..tries {
        let v = call(false, container, &[("fields", "status_code,status".into())], &a.token, secret).await.map_err(|e| (e, false))?;
        match v["status_code"].as_str().unwrap_or("") {
            "FINISHED" | "PUBLISHED" => return Ok(()),
            "ERROR" | "EXPIRED" => {
                let why = v["status"].as_str().unwrap_or("Instagram could not process the media");
                return Err((GraphError { message: why.chars().take(300).collect(), access: false }, false));
            }
            _ => tokio::time::sleep(poll_every(video)).await,
        }
    }
    Err((GraphError { message: "Instagram took too long to process the media".into(), access: false }, false))
}

async fn instagram(
    a: &Account,
    secret: &str,
    caption: &str,
    items: &[Item],
    settings: &Value,
    cover_url: Option<&str>,
) -> Step<(String, String)> {
    let t = a.token.as_str();
    let path = format!("{}/media", a.id);
    let create = |params: Vec<(String, String)>| {
        let path = path.clone();
        async move {
            let borrowed: Vec<(&str, String)> = params.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
            call(true, &path, &borrowed, t, secret).await.map_err(|e| (e, false))
        }
    };
    let container = match items {
        [one] => {
            let params = build_instagram_single_params(&one.url, one.video, caption, settings, cover_url);
            let v = create(params).await?;
            let id = v["id"].as_str().unwrap_or("").to_string();
            ready(a, secret, &id, one.video).await?;
            id
        }
        many => {
            let mut children = vec![];
            for m in many {
                let mut params = if m.video {
                    vec![("media_type".into(), "VIDEO".into()), ("video_url".into(), m.url.clone()), ("is_carousel_item".into(), "true".into())]
                } else {
                    vec![("image_url".into(), m.url.clone()), ("is_carousel_item".into(), "true".into())]
                };
                if !m.video {
                    if let Some(alt) = settings["altText"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        params.push(("alt_text".into(), alt.chars().take(500).collect()));
                    }
                }
                let v = create(params).await?;
                let id = v["id"].as_str().unwrap_or("").to_string();
                ready(a, secret, &id, m.video).await?;
                children.push(id);
            }
            let mut cparams = vec![
                ("media_type".into(), "CAROUSEL".into()),
                ("children".into(), children.join(",")),
                ("caption".into(), caption.into()),
            ];
            if let Some(loc) = settings["locationId"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                cparams.push(("location_id".into(), loc.chars().take(64).collect()));
            }
            let v = create(cparams).await?;
            let id = v["id"].as_str().unwrap_or("").to_string();
            ready(a, secret, &id, false).await?;
            id
        }
    };
    let v = call(true, &format!("{}/media_publish", a.id), &[("creation_id", container)], t, secret).await.map_err(|e| {
        let access = e.access;
        (e, !access)
    })?;
    let media = v["id"].as_str().unwrap_or("").to_string();
    let is_story = settings["mediaType"]
        .as_str()
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("STORIES"));
    if !media.is_empty() && !is_story {
        if let Some(comment) = settings["firstComment"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if let Err(e) = call(true, &format!("{media}/comments"), &[("message", comment.chars().take(2000).collect())], t, secret).await {
                if e.access {
                    eprintln!("Meta Instagram firstComment skipped for {media} (reconnect Meta in Apps for instagram_manage_comments): {}", e.message);
                } else {
                    eprintln!("Meta Instagram firstComment warning for {media}: {}", e.message);
                }
            }
        }
    }
    let link = call(false, &media, &[("fields", "permalink".into())], t, secret)
        .await
        .ok()
        .and_then(|v| v["permalink"].as_str().map(String::from))
        .unwrap_or_else(|| a.url());
    Ok((link, media))
}

// ---------------------------------------------------------------------------------------------
// Stats

fn last_value(v: &Value) -> Option<i64> {
    v["data"][0]["values"].as_array().and_then(|a| a.last()).and_then(|x| x["value"].as_i64())
}

fn today_count<'a>(items: impl Iterator<Item = &'a str>, day: &str) -> i64 {
    items.filter(|t| t.starts_with(day)).count() as i64
}

/// Today's figures of one API profile, in the planner's `stats_record` shape (without profile/day).
pub async fn stats(app: &AppState, api: &str, day: &str) -> Result<Value, String> {
    let (a, secret) = {
        let _guard = IO.lock().await;
        let c = load(&app.cfg.data_dir)?;
        if c.user.is_empty() {
            return Err("Meta is not connected".into());
        }
        let secret = c.app_secret.clone();
        (c.accounts.into_iter().find(|a| a.key() == api).ok_or("account not connected")?, secret)
    };
    let t = a.token.as_str();
    let s = secret.as_str();
    let mut out = json!({});
    if a.kind == "instagram" {
        let me = call(false, &a.id, &[("fields", "followers_count,media_count,username".into())], t, s).await.map_err(GraphError::text)?;
        out["followers"] = me["followers_count"].clone();
        for (metric, key) in [("views", "views"), ("reach", "reach"), ("total_interactions", "engagement")] {
            let params = [("metric", metric.to_string()), ("period", "day".into()), ("metric_type", "total_value".into())];
            if let Ok(v) = call(false, &format!("{}/insights", a.id), &params, t, s).await {
                if let Some(n) = v["data"][0]["total_value"]["value"].as_i64() {
                    out[key] = json!(n);
                }
            }
        }
        if let Ok(v) = call(false, &format!("{}/media", a.id), &[("fields", "permalink,caption,like_count,comments_count,timestamp".into()), ("limit", "25".into())], t, s).await {
            let list = v["data"].as_array().cloned().unwrap_or_default();
            out["posts"] = json!(today_count(list.iter().filter_map(|m| m["timestamp"].as_str()), day));
            let mut top: Vec<&Value> = list.iter().collect();
            top.sort_by_key(|m| -(m["like_count"].as_i64().unwrap_or(0) + m["comments_count"].as_i64().unwrap_or(0)));
            out["top"] = json!(top
                .iter()
                .take(5)
                .map(|m| json!({
                    "url": m["permalink"],
                    "title": m["caption"].as_str().unwrap_or("Post").lines().next().unwrap_or("Post").chars().take(100).collect::<String>(),
                    "likes": m["like_count"],
                    "comments": m["comments_count"],
                    "published_at": m["timestamp"],
                }))
                .collect::<Vec<_>>());
        }
    } else {
        let me = call(false, &a.id, &[("fields", "followers_count,fan_count".into())], t, s).await.map_err(GraphError::text)?;
        out["followers"] = if me["followers_count"].is_i64() { me["followers_count"].clone() } else { me["fan_count"].clone() };
        for (metric, key) in [("page_media_view", "views"), ("page_total_media_view_unique", "reach"), ("page_post_engagements", "engagement")] {
            if let Ok(v) = call(false, &format!("{}/insights/{metric}", a.id), &[("period", "day".into())], t, s).await {
                if let Some(n) = last_value(&v) {
                    out[key] = json!(n);
                }
            }
        }
        let fields = "permalink_url,message,created_time,reactions.summary(total_count).limit(0),comments.summary(total_count).limit(0)";
        if let Ok(v) = call(false, &format!("{}/published_posts", a.id), &[("fields", fields.into()), ("limit", "25".into())], t, s).await {
            let list = v["data"].as_array().cloned().unwrap_or_default();
            out["posts"] = json!(today_count(list.iter().filter_map(|m| m["created_time"].as_str()), day));
            let likes = |m: &Value| m["reactions"]["summary"]["total_count"].as_i64().unwrap_or(0);
            let comments = |m: &Value| m["comments"]["summary"]["total_count"].as_i64().unwrap_or(0);
            let mut top: Vec<&Value> = list.iter().collect();
            top.sort_by_key(|m| -(likes(m) + comments(m)));
            out["top"] = json!(top
                .iter()
                .take(5)
                .map(|m| json!({
                    "url": m["permalink_url"],
                    "title": m["message"].as_str().unwrap_or("Post").lines().next().unwrap_or("Post").chars().take(100).collect::<String>(),
                    "likes": likes(m),
                    "comments": comments(m),
                    "published_at": m["created_time"],
                }))
                .collect::<Vec<_>>());
        }
    }
    Ok(out)
}


/// Reads per-post engagement metrics for a published Meta post/reel when available.
pub async fn post_insights(app: &AppState, api: &str, post_id: &str) -> Result<Value, String> {
    let (a, secret) = {
        let _guard = IO.lock().await;
        let c = load(&app.cfg.data_dir)?;
        if c.user.is_empty() {
            return Err("Meta is not connected".into());
        }
        let secret = c.app_secret.clone();
        (c.accounts.into_iter().find(|a| a.key() == api).ok_or("account not connected")?, secret)
    };
    let t = a.token.as_str();
    let s = secret.as_str();
    let mut out = json!({});
    if a.kind == "instagram" {
        if let Ok(v) = call(false, post_id, &[("fields", "like_count,comments_count".into())], t, s).await {
            out["likes"] = v["like_count"].clone();
            out["comments"] = v["comments_count"].clone();
        }
        if let Ok(v) = call(false, &format!("{post_id}/insights"), &[("metric", "views,shares,saved".into())], t, s).await {
            for item in v["data"].as_array().into_iter().flatten() {
                let name = item["name"].as_str().unwrap_or("");
                let val = item["values"][0]["value"].as_i64();
                match (name, val) {
                    ("views", Some(n)) => out["views"] = json!(n),
                    ("shares", Some(n)) => out["shares"] = json!(n),
                    ("saved", Some(n)) => out["saves"] = json!(n),
                    _ => {}
                }
            }
        }
    } else if let Ok(v) = call(false, post_id, &[("fields", "shares,likes.summary(true),comments.summary(true)".into())], t, s).await {
        out["shares"] = v["shares"]["count"].clone();
        out["likes"] = v["likes"]["summary"]["total_count"].clone();
        out["comments"] = v["comments"]["summary"]["total_count"].clone();
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::Arc;

    thread_local! {
        pub(crate) static BASE: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    #[test]
    fn billing_activity_records_only_transaction_fields() {
        let event = json!({
            "event_type":"ad_account_billing_charge", "event_time":"2026-01-01T12:00:00+0000",
            "extra_data": r#"{"currency":"USD","new_value":5000,"transaction_id":"test-1","card":"private"}"#
        });
        let row = billing_event(&event).unwrap();
        assert_eq!(row["event"], "Charge event");
        assert_eq!(row["amountMinor"], 5000);
        assert_eq!(row["transactionId"], "test-1");
        assert!(row.get("card").is_none());
        assert!(billing_event(&json!({"event_type":"update_ad_run_status"})).is_none());
    }

    /// A stand-in for the Graph API that records each call and answers like Meta does.
    pub(crate) async fn mock(fail_feed: Option<i64>) -> Arc<Mutex<Vec<(String, String)>>> {
        use axum::{Router, extract::Request, routing::any};
        let calls: Arc<Mutex<Vec<(String, String)>>> = Default::default();
        let log = calls.clone();
        let router = Router::new().fallback(any(move |req: Request| {
            let log = log.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let query = req.uri().query().unwrap_or("").to_string();
                let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap_or_default();
                let form = format!("{query}&{}", String::from_utf8_lossy(&body));
                log.lock().unwrap().push((format!("{method} {path}"), form.clone()));
                let ok = |v: Value| (StatusCode::OK, Json(v));
                match (method.as_str(), path.as_str()) {
                    ("POST", p) if p.ends_with("/feed") && fail_feed.is_some() => (
                        StatusCode::FORBIDDEN,
                        Json(json!({"error": {"message": "(#200) The permission pages_manage_posts is missing", "code": fail_feed.unwrap()}})),
                    ),
                    ("POST", p) if p.ends_with("/feed") => ok(json!({"id": "111_222"})),
                    ("POST", p) if p.ends_with("/photos") => ok(json!({"id": "333", "post_id": "111_333"})),
                    ("POST", p) if p.ends_with("/videos") => ok(json!({"id": "444"})),
                    ("POST", p) if p.ends_with("/media_publish") => ok(json!({"id": "17900"})),
                    ("POST", p) if p.ends_with("/media") => ok(json!({"id": format!("c{}", log.lock().unwrap().len())})),
                    ("GET", p) if p.starts_with("/c") => ok(json!({"status_code": "FINISHED"})),
                    ("GET", "/17900") => ok(json!({"permalink": "https://www.instagram.com/p/ABC/"})),
                    ("GET", "/111_222") | ("GET", "/111_333") => ok(json!({"permalink_url": "https://www.facebook.com/111/posts/222"})),
                    ("GET", "/444") => ok(json!({"permalink_url": "/reel/444"})),
                    ("GET", "/ig1") => ok(json!({"followers_count": 250, "media_count": 9, "username": "acme"})),
                    ("GET", "/ig1/insights") if form.contains("metric=reach") => ok(json!({"data": [{"name": "reach", "total_value": {"value": 90}}]})),
                    ("GET", "/ig1/insights") => ok(json!({"data": [{"name": "x", "total_value": {"value": 40}}]})),
                    ("GET", "/ig1/media") => ok(json!({"data": [
                        {"permalink": "https://www.instagram.com/p/A/", "caption": "First\nmore", "like_count": 3, "comments_count": 1, "timestamp": "2026-01-01T10:00:00+0000"},
                        {"permalink": "https://www.instagram.com/p/B/", "caption": "Second", "like_count": 9, "comments_count": 2, "timestamp": "2026-01-02T10:00:00+0000"}
                    ]})),
                    _ => (StatusCode::BAD_REQUEST, Json(json!({"error": {"message": "unknown call", "code": 100}}))),
                }
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        BASE.with(|b| *b.borrow_mut() = Some(format!("http://{addr}")));
        calls
    }

    /// Saves a connection with one Page and its Instagram account, as after a real sign-in.
    pub(crate) fn connect_for_test(data: &Path) {
        let c = Credentials {
            app_id: "12345".into(),
            app_secret: "abc".into(),
            user: "user-token".into(),
            accounts: vec![
                Account { kind: "facebook".into(), id: "111".into(), name: "Acme".into(), page: "111".into(), token: "page-token".into() },
                Account { kind: "instagram".into(), id: "ig1".into(), name: "acme".into(), page: "111".into(), token: "page-token".into() },
            ],
            ..Default::default()
        };
        save(data, &c).unwrap();
    }

    #[test]
    fn the_proof_is_hmac_sha256() {
        // RFC 4231 test case 2.
        assert_eq!(proof("Jefe", "what do ya want for nothing?"), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }

    #[test]
    fn staged_media_names_are_checked() {
        assert!(is_video("https://x.test/a.MP4?x=1"));
        assert!(!is_video("/outputs/a.png"));
        assert_eq!(kind_of("a.jpeg").0, "image/jpeg");
    }

    fn app() -> AppState {
        let dir = std::env::temp_dir().join(format!("zev-meta-test-{}", crate::short_id()));
        crate::ai::tests::app(&dir)
    }

    #[tokio::test]
    async fn facebook_and_instagram_posts_go_through_the_graph_api() {
        let app = app();
        connect_for_test(&app.cfg.data_dir);
        let calls = mock(None).await;
        let Outcome::Posted(fb) = publish(&app, &[], "meta:facebook:111", "Hello", &[]).await else { panic!("not posted") };
        assert_eq!(fb, "https://www.facebook.com/111/posts/222");
        let Outcome::Posted(reel) = publish(&app, &[], "meta:facebook:111", "Clip", &["https://cdn.test/a.mp4".into()]).await else { panic!() };
        assert_eq!(reel, "https://www.facebook.com/reel/444");
        let Outcome::Posted(ig) = publish(&app, &[], "meta:instagram:ig1", "Hi", &["https://cdn.test/a.jpg".into(), "https://cdn.test/b.jpg".into()]).await else { panic!() };
        assert_eq!(ig, "https://www.instagram.com/p/ABC/");
        let log = calls.lock().unwrap().clone();
        // The token never goes in a path, and every call carries the app secret proof.
        assert!(log.iter().all(|(p, f)| !p.contains("token") && f.contains("appsecret_proof=")));
        let carousel = log.iter().find(|(_, f)| f.contains("media_type=CAROUSEL")).unwrap();
        assert!(carousel.1.contains("children=c"));
        assert_eq!(log.iter().filter(|(p, _)| p.ends_with("/media_publish")).count(), 1);
        // Instagram can't take a text-only post.
        assert!(matches!(publish(&app, &[], "meta:instagram:ig1", "Hi", &[]).await, Outcome::Failed(_)));
    }

    #[tokio::test]
    async fn a_missing_permission_goes_to_the_browser_and_a_disconnected_account_too() {
        let app = app();
        connect_for_test(&app.cfg.data_dir);
        mock(Some(200)).await;
        assert!(matches!(publish(&app, &[], "meta:facebook:111", "Hello", &[]).await, Outcome::Browser(_)));
        assert!(matches!(publish(&app, &[], "meta:facebook:999", "Hello", &[]).await, Outcome::Browser(_)));
    }

    #[test]
    fn meta_scopes_include_comment_permissions_and_open_local_finds_bot_outputs() {
        assert!(SCOPES.contains(&"pages_manage_engagement"));
        assert!(SCOPES.contains(&"instagram_manage_comments"));
        let app = app();
        let bot = app.db.create_bot("Social", "#abcdef", "waddle", "pi", None, false);
        let clip = crate::broker_files::scratch_root(&app, &bot.id)
            .join("acme-schedule")
            .join("a01.mp4");
        std::fs::create_dir_all(clip.parent().unwrap()).unwrap();
        std::fs::write(&clip, b"video").unwrap();
        assert!(open_local(&app, &[bot.id.clone()], "/outputs/acme-schedule/a01.mp4").is_some());
        assert!(open_local(&app, &[bot.id.clone()], "acme-schedule/a01.mp4").is_some());
    }

    #[tokio::test]
    async fn instagram_stats_are_read_from_the_api() {
        let app = app();
        connect_for_test(&app.cfg.data_dir);
        mock(None).await;
        let s = stats(&app, "meta:instagram:ig1", "2026-01-02").await.unwrap();
        assert_eq!(s["followers"], 250);
        assert_eq!(s["reach"], 90);
        assert_eq!(s["views"], 40);
        assert_eq!(s["posts"], 1);
        assert_eq!(s["top"][0]["url"], "https://www.instagram.com/p/B/");
    }
}

pub fn ads_reporting_configured(data: &Path) -> bool {
    !crate::integrations::meta_system_token(data).is_empty()
        || load(data).is_ok_and(|c| !c.user.is_empty() && c.granted.iter().any(|scope| scope == "ads_read"))
}

/// Live reads use the Ads system token or the owner's explicitly granted Ads scope.
pub async fn ads_snapshot(data: &Path) -> Result<Value, String> {
    let creds = load(data)?;
    let system = crate::integrations::meta_system_token(data);
    let token = if !system.is_empty() {
        &system
    } else if creds.granted.iter().any(|s| s == "ads_read") && !creds.user.is_empty() {
        &creds.user
    } else {
        return Err("Meta Ads needs ads_read and access to the Acme ad account. Reconnect Meta with Ads reporting enabled, or set a read-only System User Token in APIs & Integrations.".into());
    };
    if creds.app_secret.is_empty() { return Err("Save your Meta app credentials before reading Ads.".into()); }
    let mut accounts = Vec::new();
    let config = crate::integrations::load(data);
    let paths = if config.meta_ad_account_id.trim().is_empty() {
        list_ads("me/adaccounts", "id,name,account_status,currency", token, &creds.app_secret).await?
    } else {
        let id = config.meta_ad_account_id.trim().trim_start_matches("act_");
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err("Meta Ad Account ID must be numeric, with an optional act_ prefix.".into());
        }
        vec![call(false, &format!("act_{id}"), &[("fields", "id,name,account_status,currency".into())], token, &creds.app_secret)
            .await.map_err(GraphError::text)?]
    };
    for account in paths {
        let Some(id) = account["id"].as_str().filter(|id| id.strip_prefix("act_").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))) else {
            return Err("Meta returned an invalid ad account ID.".into());
        };
        let ads = list_ads(&format!("{id}/ads"), "id,effective_status,configured_status", token, &creds.app_secret).await?;
        let campaigns = list_ads(&format!("{id}/campaigns"), "id,name,effective_status,configured_status", token, &creds.app_secret).await?;
        let insights = call(false, &format!("{id}/insights"), &[
            ("fields", "spend,impressions,clicks,date_start,date_stop".into()),
            ("date_preset", "last_7d".into()),
        ], token, &creds.app_secret).await.map_err(GraphError::text)?;
        let mut counts = std::collections::BTreeMap::new();
        for ad in &ads {
            *counts.entry(ad["effective_status"].as_str().unwrap_or("UNKNOWN").to_owned()).or_insert(0usize) += 1;
        }
        let billing = match billing_events(id, token, &creds.app_secret).await {
            Ok(events) => json!({"events":events}),
            Err(error) => json!({"error":error}),
        };
        accounts.push(json!({
            "id": id, "name": account["name"], "currency": account["currency"],
            "accountStatus": account["account_status"], "adsByEffectiveStatus": counts,
            "totalAds": ads.len(), "campaigns": campaigns, "lastSevenDays": insights["data"], "billing": billing,
        }));
    }
    Ok(json!({"source":"Meta Marketing API","accountCount":accounts.len(),"accounts":accounts}))
}

async fn list_ads(path: &str, fields: &str, token: &str, secret: &str) -> Result<Vec<Value>, String> {
    paged_ads(path, fields, &[], token, secret).await
}

async fn paged_ads(path: &str, fields: &str, filters: &[(&str, String)], token: &str, secret: &str) -> Result<Vec<Value>, String> {
    let mut rows = Vec::new();
    let mut after = None;
    for _ in 0..25 {
        let mut params = vec![("fields", fields.to_owned()), ("limit", "100".into())];
        params.extend_from_slice(filters);
        if let Some(cursor) = after.take() {
            params.push(("after", cursor));
        }
        let value = call(false, path, &params, token, secret).await.map_err(GraphError::text)?;
        rows.extend(value["data"].as_array().ok_or("Meta returned an invalid list.")?.iter().cloned());
        if value["paging"]["next"].is_null() {
            return Ok(rows);
        }
        after = Some(value["paging"]["cursors"]["after"].as_str().ok_or("Meta did not return the next page cursor.")?.to_owned());
    }
    Err("Meta returned more than 2,500 rows. Select a specific ad account or narrow the report.".into())
}

async fn billing_events(account: &str, token: &str, secret: &str) -> Result<Vec<Value>, String> {
    let since = (chrono::Utc::now() - chrono::Duration::days(30)).timestamp();
    let rows = paged_ads(
        &format!("{account}/activities"),
        "event_type,event_time,extra_data",
        &[("since", since.to_string())],
        token,
        secret,
    ).await?;
    let mut seen = std::collections::HashSet::new();
    Ok(rows.iter().filter_map(billing_event).filter(|row| {
        seen.insert((row["transactionId"].to_string(), row["event"].to_string(), row["at"].to_string(), row["amountMinor"].to_string()))
    }).collect())
}

fn minor_units(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn billing_event(row: &Value) -> Option<Value> {
    let event = match row["event_type"].as_str()? {
        "ad_account_billing_charge" => "Charge event",
        "ad_account_billing_decline" => "Decline event",
        "ad_account_billing_refund" => "Refund event",
        "ad_account_billing_charge_back" => "Chargeback event",
        "ad_account_billing_charge_back_reversal" => "Chargeback reversal",
        _ => return None,
    };
    let extra: Value = serde_json::from_str(row["extra_data"].as_str()?).ok()?;
    let transaction = extra["transaction_id"].as_str().map(str::to_owned)
        .or_else(|| extra["transaction_id"].as_u64().map(|id| id.to_string()));
    Some(json!({
        "at": row["event_time"].as_str()?,
        "event": event,
        "transactionId": transaction,
        "currency": extra["currency"].as_str().filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_uppercase())),
        "amountMinor": minor_units(&extra["new_value"]),
    }))
}

/// Re-read Meta's actual campaign and account settings before allowing activation.
async fn launch_quote(data: &Path, account: &str, campaign: &str) -> Result<(Credentials, Value), String> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let account_number = account.strip_prefix("act_").filter(|s| digits(s)).ok_or("Invalid ad account ID.")?;
    if !digits(campaign) { return Err("Invalid campaign ID.".into()); }
    let allowed = crate::integrations::load(data).meta_ad_account_id;
    if !allowed.trim().is_empty() && allowed.trim().trim_start_matches("act_") != account_number {
        return Err("This campaign is outside the configured ad account.".into());
    }
    let creds = load(data)?;
    if creds.user.is_empty() || !creds.granted.iter().any(|s| s == "ads_management") {
        return Err("Authorize Meta Ads launch to grant ads_management first.".into());
    }
    let campaign_fields = [("fields", "id,account_id,name,status,daily_budget,lifetime_budget,spend_cap".into())];
    let account_fields = [("fields", "id,name,currency,account_status".into())];
    let (ad, acct) = tokio::try_join!(
        call(false, campaign, &campaign_fields, &creds.user, &creds.app_secret),
        call(false, account, &account_fields, &creds.user, &creds.app_secret),
    ).map_err(GraphError::text)?;
    if ad["account_id"] != account_number || acct["id"] != account || ad["id"] != campaign {
        return Err("Meta did not confirm the campaign belongs to this account.".into());
    }
    if ad["status"] != "PAUSED" || acct["account_status"].as_i64() != Some(1) {
        return Err("Only paused campaigns in active accounts can be launched here.".into());
    }
    let daily = minor_units(&ad["daily_budget"]).filter(|n| *n > 0);
    let lifetime = minor_units(&ad["lifetime_budget"]).filter(|n| *n > 0);
    let cap = minor_units(&ad["spend_cap"]).filter(|n| *n > 0);
    if daily.is_none() && lifetime.is_none() || lifetime.is_none() && cap.is_none() {
        return Err("Set a campaign-level lifetime budget, or a daily budget with a campaign spend cap, in Meta before launch.".into());
    }
    let currency = acct["currency"].as_str()
        .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_uppercase()))
        .ok_or("Meta did not return the account currency.")?;
    let quote = json!({
        "account": account, "campaign": campaign, "accountName": acct["name"], "campaignName": ad["name"],
        "currency": currency, "dailyMinor": daily, "lifetimeMinor": lifetime, "capMinor": cap,
    });
    Ok((creds, quote))
}

struct LaunchApproval {
    session: String,
    expires: u64,
    quote: Value,
}
static LAUNCH_APPROVALS: OnceLock<Mutex<HashMap<String, LaunchApproval>>> = OnceLock::new();

pub async fn launch(
    State(app): State<AppState>, headers: HeaderMap, Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    owner_request(&headers)?;
    if !owner_auth::enabled() || !owner_auth::authorized(&headers, true) {
        return Err(bad("An authenticated owner session is required to launch ads."));
    }
    let session = owner_auth::session_id(&headers).filter(|id| !id.is_empty()).ok_or_else(|| bad("Owner session expired."))?;
    let approvals = LAUNCH_APPROVALS.get_or_init(Default::default);
    if let Some(nonce) = body["approval"].as_str() {
        let approved = {
            let mut pending = approvals.lock().unwrap();
            if !pending.get(nonce).is_some_and(|a| a.session == session && a.expires > owner_auth::now()) {
                return Err(bad("Launch confirmation expired. Review the campaign again."));
            }
            pending.remove(nonce).unwrap().quote
        };
        let campaign = approved["campaign"].as_str().unwrap();
        let account = approved["account"].as_str().unwrap();
        let (creds, current) = launch_quote(&app.cfg.data_dir, account, campaign).await.map_err(bad)?;
        if approved != current {
            return Err(bad("Meta changed the campaign or its budget. Review the latest settings before launching."));
        }
        let result = call(true, campaign, &[("status", "ACTIVE".into())], &creds.user, &creds.app_secret).await;
        if !result.is_ok_and(|response| response["success"] == true) {
            return Err(bad("Meta did not confirm activation. Refresh the live report and verify campaign status before trying again."));
        }
        return Ok(Json(json!({"ok":true, "submittedStatus":"ACTIVE", "campaign":campaign})));
    }
    let account = body["account"].as_str().ok_or_else(|| bad("Choose an ad account."))?;
    let campaign = body["campaign"].as_str().ok_or_else(|| bad("Choose a campaign."))?;
    let (_, quote) = launch_quote(&app.cfg.data_dir, account, campaign).await.map_err(bad)?;
    let mut pending = approvals.lock().unwrap();
    pending.retain(|_, a| a.expires > owner_auth::now());
    if pending.len() >= 32 { return Err(bad("Too many pending launch reviews.")); }
    let nonce = owner_auth::token();
    pending.insert(nonce.clone(), LaunchApproval { session, expires: owner_auth::now() + 120, quote: quote.clone() });
    Ok(Json(json!({"approval":nonce, "quote":quote})))
}
