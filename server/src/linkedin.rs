//! LinkedIn member (and optional organization) posting through the official Posts API.
//!
//! Follows the same sealed-token model as `youtube.rs` and `meta.rs`: tokens stay encrypted in
//! `<data_dir>/linkedin.json` via `vault::seal` and never reach any bot or model. Client ID and
//! secret come from Settings → APIs & Integrations (`integrations.json`) or this connection file.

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

const COOKIE: &str = "zev_linkedin_oauth";
const VERSION: &str = "202611";
const SCOPES: &[&str] = &["openid", "profile", "email", "w_member_social"];
const ORG_SCOPES: &[&str] = &["w_organization_social", "r_organization_social"];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Account {
    /// "person" or "organization".
    kind: String,
    id: String,
    name: String,
    handle: String,
}

impl Account {
    fn key(&self) -> String {
        format!("linkedin:{}:{}", self.kind, self.id)
    }

    fn urn(&self) -> String {
        if self.kind == "organization" {
            format!("urn:li:organization:{}", self.id)
        } else {
            format!("urn:li:person:{}", self.id)
        }
    }

    fn url(&self) -> String {
        if self.kind == "organization" {
            format!("https://www.linkedin.com/company/{}/", self.id)
        } else if !self.handle.is_empty() {
            format!(
                "https://www.linkedin.com/in/{}/",
                self.handle.trim_start_matches('@')
            )
        } else {
            "https://www.linkedin.com/in/me/".into()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Credentials {
    client_id: String,
    client_secret: String,
    #[serde(default)]
    org_id: String,
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    granted: Vec<String>,
    accounts: Vec<Account>,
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

fn api_base() -> String {
    #[cfg(test)]
    if let Some(base) = tests::BASE.with(|b| b.borrow().clone()) {
        return base;
    }
    "https://api.linkedin.com".into()
}

fn oauth_base() -> String {
    #[cfg(test)]
    if let Some(base) = tests::OAUTH.with(|b| b.borrow().clone()) {
        return base;
    }
    "https://www.linkedin.com".into()
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|_| "Cannot create LinkedIn HTTP client".into())
}

fn load(data: &Path) -> Result<Credentials, String> {
    let path = data.join("linkedin.json");
    let mut c = if !path.exists() {
        Credentials::default()
    } else {
        let sealed: vault::Sealed = serde_json::from_slice(
            &std::fs::read(path).map_err(|_| "Cannot read LinkedIn connection")?,
        )
        .map_err(|_| "Invalid LinkedIn connection")?;
        serde_json::from_slice(&vault::unseal(data, "linkedin-oauth", &sealed)?)
            .map_err(|_| "Invalid LinkedIn configuration".to_string())?
    };
    if let Some((id, sec)) = crate::integrations::linkedin_oauth(data) {
        if !c.client_id.is_empty() && c.client_id != id {
            c.access_token.clear();
            c.refresh_token.clear();
            c.expires_at = 0;
            c.accounts.clear();
            c.granted.clear();
        }
        c.client_id = id;
        c.client_secret = sec;
    }
    let org = crate::integrations::linkedin_org(data);
    if !org.is_empty() {
        c.org_id = org;
    }
    Ok(c)
}

fn save(data: &Path, c: &Credentials) -> Result<(), String> {
    let sealed = vault::seal(
        data,
        "linkedin-oauth",
        &serde_json::to_vec(c).map_err(|_| "Cannot encode LinkedIn connection")?,
    )?;
    vault::private_write(
        &data.join("linkedin.json"),
        &serde_json::to_vec(&sealed).map_err(|_| "Cannot encode LinkedIn connection")?,
    )
}

fn origin() -> Option<String> {
    std::env::var("ZEV_OWNER_ORIGIN")
        .ok()
        .and_then(|s| vault::origin(&s).ok())
}

fn redirect_uri() -> Result<String, ApiError> {
    origin()
        .map(|o| format!("{o}/oauth/linkedin/callback"))
        .ok_or_else(|| bad("Configure the owner's HTTPS origin first"))
}

fn scopes_for(c: &Credentials) -> Vec<&'static str> {
    let mut s = SCOPES.to_vec();
    if !c.org_id.is_empty() {
        s.extend_from_slice(ORG_SCOPES);
    }
    s
}

pub fn connected(data: &Path) -> bool {
    load(data).is_ok_and(|c| !c.refresh_token.is_empty() || !c.access_token.is_empty())
}

/// Connected member name for Settings, without tokens.
pub fn connected_label(data: &Path) -> Option<String> {
    let c = load(data).ok()?;
    let a = c.accounts.iter().find(|a| a.kind == "person")?;
    if a.name.is_empty() {
        return None;
    }
    Some(if a.handle.is_empty() || a.handle == a.name {
        a.name.clone()
    } else {
        format!("{} ({})", a.name, a.handle.trim_start_matches('@'))
    })
}

pub fn parse_account_key(api: &str) -> Option<(&str, &str)> {
    let rest = api.strip_prefix("linkedin:")?;
    let (kind, id) = rest.split_once(':')?;
    if matches!(kind, "person" | "organization") && !id.is_empty() {
        Some((kind, id))
    } else {
        None
    }
}

fn rest_headers(token: &str) -> reqwest::header::HeaderMap {
    let mut h = reqwest::header::HeaderMap::new();
    if let Ok(v) = format!("Bearer {token}").parse() {
        h.insert(header::AUTHORIZATION, v);
    }
    h.insert("Linkedin-Version", VERSION.parse().unwrap());
    h.insert("X-Restli-Protocol-Version", "2.0.0".parse().unwrap());
    h
}

// ---------------------------------------------------------------------------------------------
// HTTP: /api/connections/linkedin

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
                "handle": a.handle,
                "url": a.url(),
                "linked": linked.iter().filter(|l| l["api"] == key.as_str()).collect::<Vec<_>>(),
            })
        })
        .collect();
    let profile = c.accounts.iter().find(|a| a.kind == "person").map(|a| {
        json!({
            "sub": a.id,
            "urn": a.urn(),
            "name": a.name,
            "handle": a.handle,
            "url": a.url(),
        })
    });
    Ok(Json(json!({
        "configured": !c.client_id.is_empty(),
        "connected": !c.refresh_token.is_empty() || !c.access_token.is_empty(),
        "clientId": c.client_id,
        "orgId": c.org_id,
        "profile": profile,
        "accounts": accounts,
        "scopes": scopes_for(&c),
        "redirectUri": redirect_uri().ok(),
        "expiresAt": (c.expires_at > 0).then_some(c.expires_at),
    })))
}

pub async fn profile(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let c = ensure_token(&app.cfg.data_dir).await.map_err(bad)?;
    let person = c.accounts.iter().find(|a| a.kind == "person");
    Ok(Json(json!({
        "connected": true,
        "profile": person.map(|a| json!({
            "sub": a.id,
            "urn": a.urn(),
            "name": a.name,
            "handle": a.handle,
            "url": a.url(),
        })),
        "accounts": c.accounts.iter().map(|a| json!({
            "key": a.key(),
            "kind": a.kind,
            "id": a.id,
            "name": a.name,
            "handle": a.handle,
            "url": a.url(),
        })).collect::<Vec<_>>(),
    })))
}

pub async fn configure(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let id = body["clientId"].as_str().unwrap_or("").trim();
    let secret = body["clientSecret"].as_str().unwrap_or("").trim();
    let org = body["orgId"].as_str().unwrap_or("").trim();
    if id.len() < 5 || id.len() > 128 || id.contains(char::is_whitespace) {
        return Err(bad("Enter a valid LinkedIn Client ID"));
    }
    if !org.is_empty() && (org.len() > 32 || !org.bytes().all(|b| b.is_ascii_digit())) {
        return Err(bad("Organization ID must contain digits only"));
    }
    let old = load(&app.cfg.data_dir).map_err(bad)?;
    let secret = if secret.is_empty() && old.client_id == id {
        old.client_secret.clone()
    } else {
        secret.to_string()
    };
    if secret.is_empty() || secret.len() > 256 {
        return Err(bad("Enter the LinkedIn Client Secret"));
    }
    crate::integrations::store_linkedin(&app.cfg.data_dir, id, &secret, org).map_err(bad)?;
    let c = if old.client_id == id && old.client_secret == secret {
        Credentials {
            org_id: org.into(),
            ..old
        }
    } else {
        Credentials {
            client_id: id.into(),
            client_secret: secret,
            org_id: org.into(),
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
    if c.client_id.is_empty() {
        return Err(bad("Save the LinkedIn Client ID and secret first"));
    }
    let state = owner_auth::token();
    let mut url = reqwest::Url::parse(&format!("{}/oauth/v2/authorization", oauth_base())).unwrap();
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &c.client_id)
            .append_pair("redirect_uri", &redirect_uri()?)
            .append_pair("state", &state)
            .append_pair("scope", &scopes_for(&c).join(" "));
    }
    let mut states = pending().lock().unwrap();
    states.retain(|_, p| p.expires > owner_auth::now());
    if states.len() >= 16 {
        return Err(bad("Too many pending LinkedIn connections"));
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
        Ok(()) => "LinkedIn is connected. You can close this window and return to ZevBot to link the profile to a brand.".to_string(),
        Err(e) => format!(
            "LinkedIn connection was not completed: {}. Return to ZevBot and start Connect again.",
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
        return Err("LinkedIn sign-in was cancelled or declined".into());
    }
    let code = q
        .code
        .filter(|s| s.len() < 4096)
        .ok_or("LinkedIn sent no code")?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir)?;
    if c.client_id != p.client_id {
        return Err("the LinkedIn app changed during sign-in".into());
    }
    let redirect = redirect_uri().map_err(|_| "the redirect address is not set")?;
    let resp = client()?
        .post(format!("{}/oauth/v2/accessToken", oauth_base()))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("client_id", c.client_id.as_str()),
            ("client_secret", c.client_secret.as_str()),
        ])
        .send()
        .await
        .map_err(|_| "LinkedIn OAuth could not be reached")?;
    let ok = resp.status().is_success();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !ok || v["access_token"].as_str().is_none() {
        let m = v["error_description"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .unwrap_or("LinkedIn rejected the OAuth code");
        return Err(m.chars().take(200).collect());
    }
    apply_token(&mut c, &v);
    refresh_profile(&mut c).await?;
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
    c.granted = v["scope"]
        .as_str()
        .map(|s| {
            s.split(|ch: char| ch.is_whitespace() || ch == ',')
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
        return Err("LinkedIn is not connected".into());
    }
    if c.expires_at > 0 && owner_auth::now() + 120 >= c.expires_at && !c.refresh_token.is_empty() {
        let resp = client()?
            .post(format!("{}/oauth/v2/accessToken", oauth_base()))
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", c.refresh_token.as_str()),
                ("client_id", c.client_id.as_str()),
                ("client_secret", c.client_secret.as_str()),
            ])
            .send()
            .await
            .map_err(|_| "LinkedIn OAuth refresh failed")?;
        if resp.status().is_success() {
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            if v["access_token"].as_str().is_some() {
                apply_token(&mut c, &v);
                let _ = save(data, &c);
            }
        }
    }
    Ok(c)
}

async fn refresh_profile(c: &mut Credentials) -> Result<(), String> {
    let resp = client()?
        .get(format!("{}/v2/userinfo", api_base()))
        .bearer_auth(&c.access_token)
        .send()
        .await
        .map_err(|_| "LinkedIn API could not be reached")?;
    if !resp.status().is_success() {
        return Err(format!(
            "LinkedIn profile request returned {}",
            resp.status()
        ));
    }
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    let id = v["sub"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("LinkedIn sent no member id")?
        .to_string();
    let name: String = v["name"]
        .as_str()
        .unwrap_or(&id)
        .chars()
        .take(120)
        .collect();
    let mut handle = String::new();
    if let Ok(me) = client()?
        .get(format!("{}/v2/me", api_base()))
        .headers(rest_headers(&c.access_token))
        .send()
        .await
    {
        if me.status().is_success() {
            let m: Value = me.json().await.unwrap_or(Value::Null);
            handle = m["vanityName"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(80)
                .collect();
        }
    }
    if handle.is_empty() {
        handle = v["given_name"]
            .as_str()
            .unwrap_or(&name)
            .chars()
            .take(80)
            .collect();
    }
    let mut accounts = vec![Account {
        kind: "person".into(),
        id,
        name,
        handle,
    }];
    if !c.org_id.is_empty() {
        let org_name = fetch_org_name(c, &c.org_id)
            .await
            .unwrap_or_else(|| c.org_id.clone());
        accounts.push(Account {
            kind: "organization".into(),
            id: c.org_id.clone(),
            name: org_name.clone(),
            handle: org_name,
        });
    }
    c.accounts = accounts;
    Ok(())
}

async fn fetch_org_name(c: &Credentials, org_id: &str) -> Option<String> {
    let resp = client()
        .ok()?
        .get(format!("{}/rest/organizations/{org_id}", api_base()))
        .headers(rest_headers(&c.access_token))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let v: Value = resp.json().await.ok()?;
    v["localizedName"]
        .as_str()
        .or_else(|| {
            v["name"]["localized"]
                .as_object()
                .and_then(|m| m.values().next())
                .and_then(Value::as_str)
        })
        .map(|s| s.chars().take(120).collect())
}

pub async fn refresh(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let mut c = ensure_token(&app.cfg.data_dir).await.map_err(bad)?;
    refresh_profile(&mut c)
        .await
        .map_err(|e| bad(format!("LinkedIn: {e}")))?;
    let _guard = IO.lock().await;
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    Ok(Json(json!({ "ok": true, "accounts": c.accounts.len() })))
}

pub async fn disconnect(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir).map_err(bad)?;
    c.access_token.clear();
    c.refresh_token.clear();
    c.expires_at = 0;
    c.granted.clear();
    c.accounts.clear();
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    pending().lock().unwrap().clear();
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
    let a = c
        .accounts
        .iter()
        .find(|a| a.key() == key)
        .ok_or_else(|| bad("LinkedIn account not found"))?;
    let handle = if a.handle.is_empty() {
        a.name.clone()
    } else {
        a.handle.clone()
    };
    let id = crate::planner::link_api_profile(&app, brand, "linkedin", &handle, &a.url(), key)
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

fn first_https(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|w| w.trim_matches(|c: char| matches!(c, '.' | ',' | ')' | ']' | '"' | '\'')))
        .find(|w| w.starts_with("https://") && w.len() < 500)
        .map(String::from)
}

pub fn build_post_body(
    author: &str,
    caption: &str,
    media_urn: Option<&str>,
    article: Option<&str>,
) -> Value {
    build_post_body_with_settings(author, caption, media_urn, article, &json!({}))
}

pub fn build_post_body_with_settings(
    author: &str,
    caption: &str,
    media_urn: Option<&str>,
    article: Option<&str>,
    settings: &Value,
) -> Value {
    let visibility = match settings["visibility"].as_str().map(str::trim) {
        Some("CONNECTIONS") => "CONNECTIONS",
        _ => "PUBLIC",
    };
    let feed_dist = match settings["feedDistribution"].as_str().map(str::trim) {
        Some("NONE") => "NONE",
        _ => "MAIN_FEED",
    };
    let disable_reshare = settings["disableReshare"].as_bool().unwrap_or(false);
    let mut body = json!({
        "author": author,
        "commentary": caption.chars().take(3000).collect::<String>(),
        "visibility": visibility,
        "distribution": {
            "feedDistribution": feed_dist,
            "targetEntities": [],
            "thirdPartyDistributionChannels": []
        },
        "lifecycleState": "PUBLISHED",
        "isReshareDisabledByAuthor": disable_reshare
    });
    let custom_title = settings["title"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let alt_text = settings["altText"].as_str().map(str::trim).filter(|s| !s.is_empty());
    if let Some(urn) = media_urn {
        let mut media_obj = json!({ "id": urn });
        if let Some(t) = custom_title {
            media_obj["title"] = json!(t.chars().take(200).collect::<String>());
        }
        if let Some(alt) = alt_text {
            media_obj["altText"] = json!(alt.chars().take(400).collect::<String>());
        }
        body["content"] = json!({ "media": media_obj });
    } else if let Some(url) = article {
        let art_title = custom_title
            .map(|t| t.chars().take(200).collect::<String>())
            .unwrap_or_else(|| caption.lines().next().unwrap_or("Link").chars().take(200).collect::<String>());
        body["content"] = json!({
            "article": {
                "source": url,
                "title": art_title,
                "description": caption.chars().take(300).collect::<String>(),
            }
        });
    }
    body
}

fn kind_of(name: &str) -> (&'static str, bool, bool) {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => ("image/jpeg", true, false),
        "png" => ("image/png", true, false),
        "gif" => ("image/gif", true, false),
        "webp" => ("image/webp", true, false),
        "mp4" | "m4v" => ("video/mp4", false, true),
        "mov" => ("video/quicktime", false, true),
        "webm" => ("video/webm", false, true),
        _ => ("application/octet-stream", false, false),
    }
}

async fn find_media(app: &AppState, media: &[String]) -> Vec<(PathBuf, String)> {
    let mut out = vec![];
    for m in media {
        if m.starts_with("https://") {
            continue;
        }
        let _ = crate::storage::ensure_any_bot_output_local(app, &[], m).await;
        if let Some(path) = resolve_local(app, m) {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(m)
                .to_string();
            out.push((path, name));
        }
    }
    out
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
    if in_ws.exists() {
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

async fn upload_image(
    token: &str,
    owner: &str,
    bytes: &[u8],
    mime: &str,
) -> Result<String, String> {
    let init = client()?
        .post(format!(
            "{}/rest/images?action=initializeUpload",
            api_base()
        ))
        .headers(rest_headers(token))
        .json(&json!({ "initializeUploadRequest": { "owner": owner } }))
        .send()
        .await
        .map_err(|_| "LinkedIn image upload could not start")?;
    if !init.status().is_success() {
        let code = init.status();
        let txt = init.text().await.unwrap_or_default();
        return Err(format!(
            "LinkedIn rejected image init ({code}): {}",
            txt.chars().take(200).collect::<String>()
        ));
    }
    let v: Value = init.json().await.unwrap_or(Value::Null);
    let upload = v["value"]["uploadUrl"]
        .as_str()
        .ok_or("LinkedIn sent no image upload URL")?;
    let urn = v["value"]["image"]
        .as_str()
        .ok_or("LinkedIn sent no image URN")?
        .to_string();
    let put = client()?
        .put(upload)
        .bearer_auth(token)
        .header(header::CONTENT_TYPE, mime)
        .body(bytes.to_vec())
        .send()
        .await
        .map_err(|_| "LinkedIn image upload interrupted")?;
    if !put.status().is_success() {
        return Err(format!("LinkedIn image upload failed ({})", put.status()));
    }
    Ok(urn)
}

async fn upload_video(token: &str, owner: &str, path: &Path) -> Result<String, String> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let size = tokio::fs::metadata(path)
        .await
        .map_err(|_| "Cannot read video file")?
        .len();
    let init = client()?
        .post(format!(
            "{}/rest/videos?action=initializeUpload",
            api_base()
        ))
        .headers(rest_headers(token))
        .json(&json!({
            "initializeUploadRequest": {
                "owner": owner,
                "fileSizeBytes": size,
                "uploadCaptions": false,
                "uploadThumbnail": false
            }
        }))
        .send()
        .await
        .map_err(|_| "LinkedIn video upload could not start")?;
    if !init.status().is_success() {
        let code = init.status();
        let txt = init.text().await.unwrap_or_default();
        return Err(format!(
            "LinkedIn rejected video init ({code}): {}",
            txt.chars().take(200).collect::<String>()
        ));
    }
    let v: Value = init.json().await.unwrap_or(Value::Null);
    let urn = v["value"]["video"]
        .as_str()
        .ok_or("LinkedIn sent no video URN")?
        .to_string();
    let token_up = v["value"]["uploadToken"].as_str().unwrap_or("").to_string();
    let instructions = v["value"]["uploadInstructions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if instructions.is_empty() {
        return Err("LinkedIn sent no video upload instructions".into());
    }
    let mut part_ids = vec![];
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|_| "Cannot read video file")?;
    for step in &instructions {
        let url = step["uploadUrl"]
            .as_str()
            .ok_or("LinkedIn sent no video upload URL")?;
        let first = step["firstByte"].as_u64().unwrap_or(0);
        let last = step["lastByte"].as_u64().unwrap_or(size.saturating_sub(1));
        if first > last || last >= size {
            return Err("LinkedIn video upload range is invalid".into());
        }
        let len = (last - first + 1) as usize;
        if len > 64 * 1024 * 1024 {
            return Err("LinkedIn video upload part is larger than 64 MiB".into());
        }
        let mut part = vec![0u8; len];
        file.seek(std::io::SeekFrom::Start(first))
            .await
            .map_err(|_| "Cannot read video file")?;
        file.read_exact(&mut part)
            .await
            .map_err(|_| "Cannot read video file")?;
        let put = client()?
            .put(url)
            .bearer_auth(token)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(part)
            .send()
            .await
            .map_err(|_| "LinkedIn video upload interrupted")?;
        if !put.status().is_success() {
            return Err(format!("LinkedIn video upload failed ({})", put.status()));
        }
        if let Some(etag) = put.headers().get("etag").and_then(|v| v.to_str().ok()) {
            part_ids.push(etag.trim_matches('"').to_string());
        }
    }
    let fin = client()?
        .post(format!("{}/rest/videos?action=finalizeUpload", api_base()))
        .headers(rest_headers(token))
        .json(&json!({
            "finalizeUploadRequest": {
                "video": urn,
                "uploadToken": token_up,
                "uploadedPartIds": part_ids
            }
        }))
        .send()
        .await
        .map_err(|_| "LinkedIn video finalize failed")?;
    if !fin.status().is_success() {
        let txt = fin.text().await.unwrap_or_default();
        return Err(format!(
            "LinkedIn video finalize failed: {}",
            txt.chars().take(200).collect::<String>()
        ));
    }
    Ok(urn)
}

/// Publishes a planner post through the LinkedIn Posts API.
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
    let Some((kind, id)) = parse_account_key(api) else {
        return Outcome::Browser("Invalid LinkedIn account link".into());
    };
    let creds = match ensure_token(&app.cfg.data_dir).await {
        Ok(c) => c,
        Err(why) => return Outcome::Browser(why),
    };
    let Some(account) = creds.accounts.iter().find(|a| a.kind == kind && a.id == id) else {
        return Outcome::Browser("This LinkedIn account is no longer in the connected list".into());
    };
    if caption.chars().count() > 3000 {
        return Outcome::Failed("LinkedIn posts can be up to 3,000 characters".into());
    }
    let author = account.urn();
    let files = find_media(app, media).await;
    let mut media_urn = None;
    if let Some((path, _name)) = files.iter().find(|(_, n)| kind_of(n).2) {
        match upload_video(&creds.access_token, &author, path).await {
            Ok(urn) => media_urn = Some(urn),
            Err(why) => return Outcome::Failed(why),
        }
    } else if let Some((path, name)) = files.iter().find(|(_, n)| kind_of(n).1) {
        let (mime, _, _) = kind_of(name);
        let bytes = match tokio::fs::read(path).await {
            Ok(b) => b,
            Err(e) => return Outcome::Failed(format!("Cannot read image file: {e}")),
        };
        match upload_image(&creds.access_token, &author, &bytes, mime).await {
            Ok(urn) => media_urn = Some(urn),
            Err(why) => return Outcome::Failed(why),
        }
    } else if media
        .iter()
        .any(|m| m.starts_with("https://") && kind_of(m).1)
    {
        return Outcome::Browser("LinkedIn image posts need a local image file".into());
    }
    let article = if media_urn.is_none() {
        first_https(caption)
    } else {
        None
    };
    let text = if caption.trim().is_empty() {
        title
    } else {
        caption
    };
    let body = build_post_body_with_settings(&author, text, media_urn.as_deref(), article.as_deref(), settings);
    let posted = match client() {
        Ok(c) => {
            c.post(format!("{}/rest/posts", api_base()))
                .headers(rest_headers(&creds.access_token))
                .json(&body)
                .send()
                .await
        }
        Err(e) => return Outcome::Failed(e),
    };
    let posted = match posted {
        Ok(r) => r,
        Err(e) => return Outcome::Browser(format!("Could not reach LinkedIn: {e}")),
    };
    let status = posted.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        let txt = posted.text().await.unwrap_or_default();
        return Outcome::Browser(format!(
            "LinkedIn refused access ({status}): {}",
            txt.chars().take(200).collect::<String>()
        ));
    }
    if !status.is_success() {
        let txt = posted.text().await.unwrap_or_default();
        return Outcome::Failed(format!(
            "LinkedIn rejected the post ({status}): {}",
            txt.chars().take(200).collect::<String>()
        ));
    }
    let urn = posted
        .headers()
        .get("x-restli-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if urn.is_empty() {
        return Outcome::Failed("LinkedIn published the post but returned no id".into());
    }
    if let Some(comment) = settings["firstComment"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(c) = client() {
            let encoded = urlencoding_light(&urn);
            let _ = c
                .post(format!("{}/rest/socialActions/{encoded}/comments", api_base()))
                .headers(rest_headers(&creds.access_token))
                .json(&json!({
                    "actor": author,
                    "message": { "text": comment.chars().take(1250).collect::<String>() }
                }))
                .send()
                .await;
        }
    }
    Outcome::Posted {
        url: format!("https://www.linkedin.com/feed/update/{urn}"),
        external_id: urn,
    }
}

/// Reads profile-level figures for a linked LinkedIn account.
pub async fn stats(app: &AppState, api: &str) -> Result<Value, String> {
    let (kind, id) = parse_account_key(api).ok_or("Invalid LinkedIn account key")?;
    let creds = ensure_token(&app.cfg.data_dir).await?;
    let mut out = json!({});
    if kind == "organization" {
        let urn = format!("urn:li:organization:{id}");
        if let Ok(resp) = client()?
            .get(format!("{}/rest/networkSizes/{urn}", api_base()))
            .headers(rest_headers(&creds.access_token))
            .query(&[("edgeType", "COMPANY_FOLLOWED_BY_MEMBER")])
            .send()
            .await
        {
            if resp.status().is_success() {
                let v: Value = resp.json().await.unwrap_or(Value::Null);
                if let Some(n) = v["firstDegreeSize"].as_i64() {
                    out["followers"] = json!(n);
                }
            }
        }
        if let Ok(resp) = client()?
            .get(format!("{}/rest/posts", api_base()))
            .headers(rest_headers(&creds.access_token))
            .query(&[("author", urn.as_str()), ("q", "author"), ("count", "10")])
            .send()
            .await
        {
            if resp.status().is_success() {
                let v: Value = resp.json().await.unwrap_or(Value::Null);
                let list = v["elements"].as_array().cloned().unwrap_or_default();
                out["posts"] = json!(list.len() as i64);
                out["top"] = json!(list
                    .iter()
                    .take(5)
                    .map(|p| json!({
                        "url": p["id"].as_str().map(|id| format!("https://www.linkedin.com/feed/update/{id}")),
                        "title": p["commentary"].as_str().unwrap_or("Post").lines().next().unwrap_or("Post").chars().take(100).collect::<String>(),
                    }))
                    .collect::<Vec<_>>());
            }
        }
        if out.as_object().is_none_or(|m| m.is_empty()) {
            return Err("LinkedIn returned no organization stats".into());
        }
    } else {
        // Member follower counts are not available with OpenID + w_member_social.
        return Err("LinkedIn member stats need the browser".into());
    }
    Ok(out)
}

/// Reads per-post figures when LinkedIn returns them.
pub async fn post_stats(app: &AppState, post_urn: &str) -> Result<Value, String> {
    let creds = ensure_token(&app.cfg.data_dir).await?;
    let encoded = urlencoding_light(post_urn);
    let resp = client()?
        .get(format!("{}/rest/socialActions/{encoded}", api_base()))
        .headers(rest_headers(&creds.access_token))
        .send()
        .await
        .map_err(|_| "LinkedIn API could not be reached")?;
    if !resp.status().is_success() {
        return Err(format!("LinkedIn post stats returned {}", resp.status()));
    }
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    Ok(json!({
        "likes": v["likesSummary"]["totalLikes"].as_i64().or_else(|| v["likesSummary"]["aggregatedTotalLikes"].as_i64()),
        "comments": v["commentsSummary"]["totalFirstLevelComments"].as_i64().or_else(|| v["commentsSummary"]["aggregatedTotalComments"].as_i64()),
    }))
}

fn urlencoding_light(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::Arc;

    thread_local! {
        pub(crate) static BASE: RefCell<Option<String>> = const { RefCell::new(None) };
        pub(crate) static OAUTH: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    pub(crate) fn connect_for_test(data: &Path) {
        let c = Credentials {
            client_id: "li-client".into(),
            client_secret: "li-secret".into(),
            access_token: "li-token".into(),
            accounts: vec![Account {
                kind: "person".into(),
                id: "abc123".into(),
                name: "Owner".into(),
                handle: "owner".into(),
            }],
            ..Default::default()
        };
        save(data, &c).unwrap();
    }

    pub(crate) async fn mock() -> Arc<Mutex<Vec<(String, String)>>> {
        use axum::{Router, extract::Request, response::IntoResponse, routing::any};
        let calls: Arc<Mutex<Vec<(String, String)>>> = Default::default();
        let log = calls.clone();
        let router = Router::new().fallback(any(move |req: Request| {
            let log = log.clone();
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_string();
                let body = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap_or_default();
                log.lock().unwrap().push((format!("{method} {path}"), String::from_utf8_lossy(&body).into()));
                let ok = |v: Value| (StatusCode::OK, Json(v));
                match (method.as_str(), path.as_str()) {
                    ("POST", "/rest/posts") => (
                        StatusCode::CREATED,
                        [("x-restli-id", "urn:li:share:99")],
                        Json(json!({})),
                    )
                        .into_response(),
                    ("GET", "/v2/userinfo") => ok(json!({"sub": "abc123", "name": "Owner"})).into_response(),
                    ("GET", p) if p.starts_with("/rest/socialActions/") => {
                        ok(json!({"likesSummary": {"totalLikes": 4}, "commentsSummary": {"totalFirstLevelComments": 1}})).into_response()
                    }
                    _ => (StatusCode::BAD_REQUEST, Json(json!({"message": "unknown"}))).into_response(),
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
        let dir = std::env::temp_dir().join(format!("zev-linkedin-test-{}", crate::short_id()));
        crate::ai::tests::app(&dir)
    }

    #[test]
    fn parses_account_key() {
        assert_eq!(
            parse_account_key("linkedin:person:abc"),
            Some(("person", "abc"))
        );
        assert_eq!(
            parse_account_key("linkedin:organization:99"),
            Some(("organization", "99"))
        );
        assert_eq!(parse_account_key("youtube:channel:UC1"), None);
        assert_eq!(parse_account_key("linkedin:person:"), None);
    }

    #[test]
    fn builds_text_link_and_media_posts() {
        let text = build_post_body("urn:li:person:abc", "Hello", None, None);
        assert_eq!(text["author"], "urn:li:person:abc");
        assert!(text.get("content").is_none());
        let link = build_post_body(
            "urn:li:person:abc",
            "See https://example.com",
            None,
            Some("https://example.com"),
        );
        assert_eq!(link["content"]["article"]["source"], "https://example.com");
        let media = build_post_body("urn:li:person:abc", "Photo", Some("urn:li:image:1"), None);
        assert_eq!(media["content"]["media"]["id"], "urn:li:image:1");
    }

    #[tokio::test]
    async fn text_posts_go_through_the_posts_api() {
        let app = app();
        connect_for_test(&app.cfg.data_dir);
        let calls = mock().await;
        let Outcome::Posted { url, external_id } =
            publish(&app, "linkedin:person:abc123", "Hi", "Hello LinkedIn", &[]).await
        else {
            panic!("not posted")
        };
        assert_eq!(external_id, "urn:li:share:99");
        assert!(url.contains("urn:li:share:99"));
        assert!(
            calls
                .lock()
                .unwrap()
                .iter()
                .any(|(p, b)| p == "POST /rest/posts" && b.contains("Hello LinkedIn"))
        );
        assert!(matches!(
            publish(&app, "linkedin:person:missing", "Hi", "Hello", &[]).await,
            Outcome::Browser(_)
        ));
    }
}
