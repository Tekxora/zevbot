//! Websites, Google Search Console & GA4, SEO blog ideas, and morning headless-browser health checks (Phase 5).
//!
//! - Connects once with Google OAuth (sealed tokens in <data_dir>/google_sites.json) requesting
//!   read-only Search Console (webmasters.readonly) and GA4 (analytics.readonly).
//! - Lists every Search Console site and GA4 property in the owner's Google account so they can
//!   tick which sites to add.
//! - Generates blog ideas from high-impression / low-CTR or page-2 Search Console queries.
//! - Dispatches the morning headless-browser health check (console errors, network failures,
//!   broken links, screenshots) to ZevBot and stores structured check runs.
//! - Provides a one-click setup for the chat-first Morning Website Health Check & Daily Ads Digest routines.

use crate::db::{Bot, now};
use crate::{ApiError, AppState, Res, bad, owner_auth, owner_request, vault};
use axum::{
    Json,
    extract::{Path as UrlPath, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{Duration as ChronoDuration, Local};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, OnceLock},
    time::Duration,
};

const COOKIE: &str = "zev_google_sites_oauth";
const SCOPES: &[&str] = &[
    "https://www.googleapis.com/auth/webmasters.readonly",
    "https://www.googleapis.com/auth/analytics.readonly",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DiscoveredSite {
    domain: String,
    gsc_site_url: String,
    ga4_property_id: String,
    label: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Credentials {
    client_id: String,
    client_secret: String,
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    discovered: Vec<DiscoveredSite>,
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
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|_| "Cannot create Google Sites HTTP client".into())
}

fn load(data: &Path) -> Result<Credentials, String> {
    let path = data.join("google_sites.json");
    let mut c = if !path.exists() {
        Credentials::default()
    } else {
        let sealed: vault::Sealed =
            serde_json::from_slice(&std::fs::read(path).map_err(|_| "Cannot read Google Sites connection")?)
                .map_err(|_| "Invalid Google Sites connection")?;
        serde_json::from_slice(&vault::unseal(data, "google-sites-oauth", &sealed)?)
            .map_err(|_| "Invalid Google Sites configuration".to_string())?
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
        "google-sites-oauth",
        &serde_json::to_vec(c).map_err(|_| "Cannot encode Google Sites connection")?,
    )?;
    vault::private_write(
        &data.join("google_sites.json"),
        &serde_json::to_vec(&sealed).map_err(|_| "Cannot encode Google Sites connection")?,
    )
}

fn origin() -> Option<String> {
    std::env::var("ZEV_OWNER_ORIGIN")
        .ok()
        .and_then(|s| vault::origin(&s).ok())
}

fn redirect_uri() -> Result<String, ApiError> {
    origin()
        .map(|o| format!("{o}/oauth/google-sites/callback"))
        .ok_or_else(|| bad("Configure the owner's HTTPS origin first"))
}

pub fn connected(data: &Path) -> bool {
    load(data).is_ok_and(|c| !c.refresh_token.is_empty() || !c.access_token.is_empty())
}

pub fn init(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS websites (
           id TEXT PRIMARY KEY,
           domain TEXT NOT NULL UNIQUE,
           gsc_site_url TEXT NOT NULL DEFAULT '',
           ga4_property_id TEXT NOT NULL DEFAULT '',
           enabled INTEGER NOT NULL DEFAULT 1,
           last_sync_at INTEGER,
           last_check_at INTEGER,
           created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS website_stats (
           site_id TEXT NOT NULL REFERENCES websites(id) ON DELETE CASCADE,
           day TEXT NOT NULL,
           clicks INTEGER NOT NULL DEFAULT 0,
           impressions INTEGER NOT NULL DEFAULT 0,
           avg_position REAL NOT NULL DEFAULT 0,
           visitors INTEGER NOT NULL DEFAULT 0,
           recorded_at INTEGER NOT NULL,
           PRIMARY KEY (site_id, day)
         );

         CREATE TABLE IF NOT EXISTS website_blog_ideas (
           id TEXT PRIMARY KEY,
           site_id TEXT NOT NULL REFERENCES websites(id) ON DELETE CASCADE,
           query TEXT NOT NULL,
           title TEXT NOT NULL,
           impressions INTEGER NOT NULL DEFAULT 0,
           clicks INTEGER NOT NULL DEFAULT 0,
           position REAL NOT NULL DEFAULT 0,
           ctr REAL NOT NULL DEFAULT 0,
           reason TEXT NOT NULL DEFAULT '',
           status TEXT NOT NULL DEFAULT 'idea',
           created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS website_blog_ideas_site ON website_blog_ideas(site_id, impressions DESC);

         CREATE TABLE IF NOT EXISTS website_health_checks (
           id TEXT PRIMARY KEY,
           site_id TEXT NOT NULL REFERENCES websites(id) ON DELETE CASCADE,
           checked_at INTEGER NOT NULL,
           pages_checked INTEGER NOT NULL DEFAULT 0,
           issues_count INTEGER NOT NULL DEFAULT 0,
           issues_json TEXT NOT NULL DEFAULT '[]'
         );
         CREATE INDEX IF NOT EXISTS website_health_site ON website_health_checks(site_id, checked_at DESC);",
    )?;
    Ok(())
}

fn clean(s: Option<&str>, max: usize) -> Option<String> {
    s.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(max).collect())
}

pub fn normalize_domain(raw: &str) -> String {
    let s = raw.trim().to_lowercase();
    let s = s.strip_prefix("sc-domain:").unwrap_or(&s);
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(s);
    let s = s.split('/').next().unwrap_or(s);
    s.strip_prefix("www.").unwrap_or(s).to_string()
}

fn notify(app: &AppState) {
    app.send(json!({ "type": "workspace", "area": "websites" }));
}

// ---------------------------------------------------------------------------------------------
// Google OAuth: /api/connections/google-sites

pub async fn oauth_status(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let c = {
        let _guard = IO.lock().await;
        load(&app.cfg.data_dir).map_err(bad)?
    };
    let saved: Vec<String> = {
        let db = app.db.conn();
        let mut s = db.prepare("SELECT domain FROM websites WHERE enabled = 1").unwrap();
        s.query_map([], |r| r.get(0)).unwrap().filter_map(Result::ok).collect()
    };
    let discovered: Vec<Value> = c
        .discovered
        .iter()
        .map(|d| {
            json!({
                "domain": d.domain,
                "gscSiteUrl": d.gsc_site_url,
                "ga4PropertyId": d.ga4_property_id,
                "label": d.label,
                "selected": saved.iter().any(|s| s == &d.domain),
            })
        })
        .collect();
    Ok(Json(json!({
        "configured": !c.client_id.is_empty(),
        "connected": !c.refresh_token.is_empty() || !c.access_token.is_empty(),
        "clientId": c.client_id,
        "discovered": discovered,
        "scopes": SCOPES,
        "redirectUri": redirect_uri().ok(),
    })))
}

pub async fn oauth_configure(State(app): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Res {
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

pub async fn oauth_connect(State(app): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    owner_request(&headers)?;
    if !owner_auth::enabled() || !owner_auth::authorized(&headers, true) {
        return Err(bad("Complete owner Authenticator setup first"));
    }
    let _guard = IO.lock().await;
    let c = load(&app.cfg.data_dir).map_err(bad)?;
    if c.client_id.is_empty() {
        return Err(bad("Google OAuth is not configured yet. Open Settings → APIs & Integrations to add your Google Client ID and Client Secret."));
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

pub async fn oauth_callback(State(app): State<AppState>, headers: HeaderMap, Query(q): Query<Callback>) -> Response {
    let result = oauth_complete(&app, &headers, q).await;
    let body = match &result {
        Ok(()) => "Google Search Console and Analytics are connected. Return to ZevBot and tick which sites to add.".to_string(),
        Err(e) => format!(
            "Google connection was not completed: {}. Return to ZevBot and try again.",
            e.replace('<', "").replace('&', "and")
        ),
    };
    let mut r = (
        if result.is_ok() { StatusCode::OK } else { StatusCode::BAD_REQUEST },
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        format!(r#"<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex,nofollow"><title>ZevBot</title><style>body{{background:#171716;color:#f5f5f5;font:18px system-ui;max-width:34rem;margin:18vh auto;padding:24px;line-height:1.6}}a{{color:inherit}}</style><p>{body}</p><a href="/app#view=websites">Return to ZevBot</a>"#),
    )
        .into_response();
    r.headers_mut().insert(
        header::SET_COOKIE,
        owner_auth::set_cookie(COOKIE, "", 0, "Lax").parse().unwrap(),
    );
    r
}

async fn oauth_complete(app: &AppState, headers: &HeaderMap, q: Callback) -> Result<(), String> {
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
        return Err("Google sign-in was cancelled".into());
    }
    let code = q.code.filter(|s| s.len() < 4096).ok_or("Google sent no code")?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir)?;
    if c.client_id != p.client_id {
        return Err("OAuth client changed during sign-in".into());
    }
    let redirect = redirect_uri().map_err(|_| "redirect address not set")?;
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
        return Err(v["error_description"].as_str().unwrap_or("Google rejected the code").into());
    }
    c.access_token = v["access_token"].as_str().unwrap_or("").into();
    if let Some(rt) = v["refresh_token"].as_str().filter(|s| !s.is_empty()) {
        c.refresh_token = rt.into();
    }
    c.expires_at = v["expires_in"].as_u64().map(|s| owner_auth::now() + s).unwrap_or(0);
    let _ = discover_sites(&mut c).await;
    save(&app.cfg.data_dir, &c)
}

async fn ensure_token(data: &Path) -> Result<Credentials, String> {
    let _guard = IO.lock().await;
    let mut c = load(data)?;
    if c.access_token.is_empty() && c.refresh_token.is_empty() {
        return Err("Google Search Console / GA4 is not connected".into());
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

async fn discover_sites(c: &mut Credentials) -> Result<(), String> {
    let http = client()?;
    let mut by_domain: HashMap<String, DiscoveredSite> = HashMap::new();

    if let Ok(r) = http
        .get("https://www.googleapis.com/webmasters/v3/sites")
        .bearer_auth(&c.access_token)
        .send()
        .await
    {
        if r.status().is_success() {
            let v: Value = r.json().await.unwrap_or(Value::Null);
            for item in v["siteEntry"].as_array().into_iter().flatten() {
                let Some(url) = item["siteUrl"].as_str() else { continue };
                let dom = normalize_domain(url);
                if dom.is_empty() {
                    continue;
                }
                by_domain.entry(dom.clone()).or_insert_with(|| DiscoveredSite {
                    domain: dom.clone(),
                    gsc_site_url: url.to_string(),
                    ga4_property_id: String::new(),
                    label: dom,
                });
            }
        }
    }

    if let Ok(r) = http
        .get("https://analyticsadmin.googleapis.com/v1beta/accountSummaries")
        .bearer_auth(&c.access_token)
        .send()
        .await
    {
        if r.status().is_success() {
            let v: Value = r.json().await.unwrap_or(Value::Null);
            for acct in v["accountSummaries"].as_array().into_iter().flatten() {
                for prop in acct["propertySummaries"].as_array().into_iter().flatten() {
                    let Some(prop_id) = prop["property"].as_str() else { continue };
                    let name = prop["displayName"].as_str().unwrap_or(prop_id);
                    let dom = normalize_domain(name);
                    if let Some(entry) = by_domain.get_mut(&dom) {
                        entry.ga4_property_id = prop_id.to_string();
                    } else if !dom.is_empty() {
                        by_domain.insert(
                            dom.clone(),
                            DiscoveredSite {
                                domain: dom,
                                gsc_site_url: String::new(),
                                ga4_property_id: prop_id.to_string(),
                                label: name.to_string(),
                            },
                        );
                    }
                }
            }
        }
    }

    let mut list: Vec<DiscoveredSite> = by_domain.into_values().collect();
    list.sort_by(|a, b| a.domain.cmp(&b.domain));
    c.discovered = list;
    Ok(())
}

pub async fn oauth_refresh(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let mut c = ensure_token(&app.cfg.data_dir).await.map_err(bad)?;
    discover_sites(&mut c).await.map_err(bad)?;
    let _guard = IO.lock().await;
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    Ok(Json(json!({ "ok": true, "discovered": c.discovered.len() })))
}

pub async fn oauth_disconnect(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir).map_err(bad)?;
    c.access_token.clear();
    c.refresh_token.clear();
    c.expires_at = 0;
    c.discovered.clear();
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------------------------------------
// Blog idea generation from GSC queries

pub fn generate_blog_ideas_from_queries(queries: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for q in queries {
        let query = q["query"].as_str().unwrap_or("").trim();
        let impr = q["impressions"].as_i64().unwrap_or(0);
        let clicks = q["clicks"].as_i64().unwrap_or(0);
        let pos = q["position"].as_f64().unwrap_or(0.0);
        let ctr = q["ctr"].as_f64().unwrap_or_else(|| if impr > 0 { clicks as f64 / impr as f64 } else { 0.0 });
        if query.len() < 4 || impr < 40 {
            continue;
        }
        let reason = if (8.0..=25.0).contains(&pos) {
            format!("{impr} impressions at position {:.1}; one strong targeted post can win page 1", pos)
        } else if ctr < 0.025 {
            format!("{impr} impressions, only {:.1}% click rate; write or refresh with stronger title & FAQ", ctr * 100.0)
        } else {
            continue;
        };
        let mut chars = query.chars();
        let title = match chars.next() {
            Some(first) => format!("{}{}: complete guide", first.to_uppercase(), chars.as_str()),
            None => continue,
        };
        out.push(json!({
            "query": query,
            "title": title,
            "impressions": impr,
            "clicks": clicks,
            "position": (pos * 10.0).round() / 10.0,
            "ctr": (ctr * 1000.0).round() / 10.0,
            "reason": reason,
        }));
    }
    out.sort_by(|a, b| b["impressions"].as_i64().cmp(&a["impressions"].as_i64()));
    out.truncate(12);
    out
}

// ---------------------------------------------------------------------------------------------
// Overview, Sites, Sync, Health Check & Routines Setup

fn site_row(r: &Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>("id")?,
        "domain": r.get::<_, String>("domain")?,
        "gscSiteUrl": r.get::<_, String>("gsc_site_url")?,
        "ga4PropertyId": r.get::<_, String>("ga4_property_id")?,
        "enabled": r.get::<_, i64>("enabled")? != 0,
        "lastSyncAt": r.get::<_, Option<i64>>("last_sync_at")?,
        "lastCheckAt": r.get::<_, Option<i64>>("last_check_at")?,
        "createdAt": r.get::<_, i64>("created_at")?,
    }))
}

fn daily_clicks(c: &Connection, site: &str, since: &str) -> rusqlite::Result<Vec<Value>> {
    let mut statement = c.prepare("SELECT day, clicks, impressions, avg_position FROM website_stats WHERE site_id = ?1 AND day >= ?2 ORDER BY day")?;
    let rows = statement.query_map(params![site, since], |r| {
        Ok(json!({
            "date": r.get::<_, String>(0)?,
            "clicks": r.get::<_, i64>(1)?,
            "impressions": r.get::<_, i64>(2)?,
            "position": r.get::<_, f64>(3)?,
        }))
    })?;
    rows.collect()
}

pub fn build_overview(app: &AppState, site_id_or_domain: Option<&str>, days: i64) -> Value {
    let c = app.db.conn();
    let days = days.clamp(7, 90);
    let mut s = c.prepare("SELECT * FROM websites WHERE enabled = 1 ORDER BY created_at ASC").unwrap();
    let sites: Vec<Value> = s.query_map([], site_row).unwrap().filter_map(Result::ok).collect();
    drop(s);

    let active = site_id_or_domain
        .and_then(|q| {
            let norm = normalize_domain(q);
            sites.iter().find(|x| x["id"] == q || x["domain"] == norm.as_str())
        })
        .or_else(|| sites.first())
        .cloned();

    let (totals, latest_check, blog_ideas, daily) = if let Some(ref site) = active {
        let sid = site["id"].as_str().unwrap_or("");
        let since = (Local::now() - ChronoDuration::days(days - 1)).format("%Y-%m-%d").to_string();
        let daily = daily_clicks(&c, sid, &since).unwrap_or_else(|e| {
            eprintln!("Could not load daily click totals: {e}");
            Vec::new()
        });
        let (clicks, impr, avg_pos, visitors): (i64, i64, f64, i64) = c
            .query_row(
                "SELECT COALESCE(SUM(clicks), 0), COALESCE(SUM(impressions), 0), COALESCE(SUM(avg_position * impressions) / NULLIF(SUM(CASE WHEN avg_position > 0 THEN impressions ELSE 0 END), 0), 0.0), COALESCE(SUM(visitors), 0)
                 FROM website_stats WHERE site_id = ?1 AND day >= ?2",
                params![sid, since],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap_or((0, 0, 0.0, 0));

        let check = c
            .query_row(
                "SELECT id, checked_at, pages_checked, issues_count, issues_json FROM website_health_checks WHERE site_id = ?1 ORDER BY checked_at DESC LIMIT 1",
                [sid],
                |r| {
                    let raw: String = r.get(4)?;
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "checkedAt": r.get::<_, i64>(1)?,
                        "pagesChecked": r.get::<_, i64>(2)?,
                        "issuesCount": r.get::<_, i64>(3)?,
                        "issues": serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| json!([])),
                    }))
                },
            )
            .optional()
            .ok()
            .flatten();

        let mut bi = c
            .prepare("SELECT id, query, title, impressions, clicks, position, ctr, reason, status, created_at FROM website_blog_ideas WHERE site_id = ?1 AND status != 'dismissed' ORDER BY impressions DESC LIMIT 15")
            .unwrap();
        let ideas: Vec<Value> = bi
            .query_map([sid], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "query": r.get::<_, String>(1)?,
                    "title": r.get::<_, String>(2)?,
                    "impressions": r.get::<_, i64>(3)?,
                    "clicks": r.get::<_, i64>(4)?,
                    "position": r.get::<_, f64>(5)?,
                    "ctr": r.get::<_, f64>(6)?,
                    "reason": r.get::<_, String>(7)?,
                    "status": r.get::<_, String>(8)?,
                    "createdAt": r.get::<_, i64>(9)?,
                }))
            })
            .unwrap()
            .filter_map(Result::ok)
            .collect();

        (
            json!({
                "clicks": clicks,
                "impressions": impr,
                "avgPosition": (avg_pos * 10.0).round() / 10.0,
                "visitors": visitors,
            }),
            check,
            ideas,
            daily,
        )
    } else {
        (json!({ "clicks": 0, "impressions": 0, "avgPosition": 0.0, "visitors": 0 }), None, vec![], vec![])
    };

    let discovered_count = load(&app.cfg.data_dir).map(|x| x.discovered.len()).unwrap_or(0);

    json!({
        "days": days,
        "googleConnected": connected(&app.cfg.data_dir),
        "discoveredCount": discovered_count,
        "sites": sites,
        "activeSite": active,
        "totals": totals,
        "healthCheck": latest_check,
        "blogIdeas": blog_ideas,
        "daily": daily,
    })
}

#[derive(Deserialize)]
pub struct OverviewQuery {
    site: Option<String>,
    days: Option<i64>,
}

pub async fn overview(State(app): State<AppState>, Query(q): Query<OverviewQuery>) -> Json<Value> {
    let mut value = build_overview(&app, q.site.as_deref(), q.days.unwrap_or(28));
    if connected(&app.cfg.data_dir) {
        let stale = value["sites"].as_array().is_some_and(|sites| sites.iter()
            .any(|s| s["lastSyncAt"].as_i64().unwrap_or(0) < now() - 60 * 60 * 1000));
        if stale {
            tokio::spawn(async move { let _ = sync_sites(State(app)).await; });
            value["refreshing"] = json!(true);
        }
    }
    Json(value)
}

pub async fn add_site(State(app): State<AppState>, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    let raw = clean(v["domain"].as_str(), 180).ok_or_else(|| bad("Enter a domain name"))?;
    let domain = normalize_domain(&raw);
    if !domain.contains('.') {
        return Err(bad("Enter a valid domain like example.com"));
    }
    let gsc = clean(v["gscSiteUrl"].as_str(), 240).unwrap_or_else(|| format!("sc-domain:{domain}"));
    let ga4 = clean(v["ga4PropertyId"].as_str(), 80).unwrap_or_default();
    let id = crate::short_id();
    let t = now();
    let c = app.db.conn();
    c.execute(
        "INSERT INTO websites (id, domain, gsc_site_url, ga4_property_id, enabled, created_at)
         VALUES (?1, ?2, ?3, ?4, 1, ?5)
         ON CONFLICT(domain) DO UPDATE SET gsc_site_url = excluded.gsc_site_url, ga4_property_id = excluded.ga4_property_id, enabled = 1",
        params![id, domain, gsc, ga4, t],
    )
    .map_err(|e| bad(e.to_string()))?;
    let row = c
        .query_row("SELECT * FROM websites WHERE domain = ?1", [&domain], site_row)
        .map_err(|e| bad(e.to_string()))?;
    drop(c);
    notify(&app);
    Ok((StatusCode::CREATED, Json(row)))
}

pub async fn select_sites(State(app): State<AppState>, Json(v): Json<Value>) -> Res {
    let chosen: Vec<String> = v["domains"]
        .as_array()
        .ok_or_else(|| bad("Provide domains array"))?
        .iter()
        .filter_map(Value::as_str)
        .map(normalize_domain)
        .filter(|d| !d.is_empty())
        .collect();
    let discovered = load(&app.cfg.data_dir).map(|x| x.discovered).unwrap_or_default();
    let c = app.db.conn();
    let _ = c.execute("UPDATE websites SET enabled = 0", []);
    let t = now();
    for dom in &chosen {
        let found = discovered.iter().find(|d| d.domain == *dom);
        let gsc = found.map(|f| f.gsc_site_url.clone()).unwrap_or_else(|| format!("sc-domain:{dom}"));
        let ga4 = found.map(|f| f.ga4_property_id.clone()).unwrap_or_default();
        let _ = c.execute(
            "INSERT INTO websites (id, domain, gsc_site_url, ga4_property_id, enabled, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)
             ON CONFLICT(domain) DO UPDATE SET gsc_site_url = excluded.gsc_site_url, ga4_property_id = excluded.ga4_property_id, enabled = 1",
            params![crate::short_id(), dom, gsc, ga4, t],
        );
    }
    drop(c);
    notify(&app);
    Ok(Json(json!({ "ok": true, "selected": chosen.len() })))
}

pub async fn delete_site(State(app): State<AppState>, UrlPath(id): UrlPath<String>) -> Res {
    let n = app.db.conn().execute("DELETE FROM websites WHERE id = ?1", [&id]).map_err(|e| bad(e.to_string()))?;
    if n == 0 {
        return Err(bad("Site not found"));
    }
    notify(&app);
    Ok(Json(json!({ "ok": true })))
}

fn property_number(id: &str) -> Option<&str> {
    let digits = id.strip_prefix("properties/").unwrap_or(id);
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

fn store_visitors(db: &Connection, sid: &str, report: &Value) -> Result<(), String> {
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    for row in report["rows"].as_array().into_iter().flatten() {
        let day = row["dimensionValues"][0]["value"].as_str()
            .and_then(|date| chrono::NaiveDate::parse_from_str(date, "%Y%m%d").ok())
            .ok_or("Invalid Analytics date")?;
        let count = row["metricValues"][0]["value"].as_str()
            .and_then(|n| n.parse::<i64>().ok()).filter(|n| *n >= 0)
            .ok_or("Invalid Analytics count")?;
        tx.execute(
            "INSERT INTO website_stats (site_id, day, visitors, recorded_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(site_id, day) DO UPDATE SET visitors = excluded.visitors, recorded_at = excluded.recorded_at",
            params![sid, day.to_string(), count, now()],
        ).map_err(|e| e.to_string())?;
    }
    tx.execute("UPDATE websites SET last_sync_at = ?1 WHERE id = ?2", params![now(), sid])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// Default background GSC/GA4 auto-sync interval (4 hours).
pub const AUTO_SYNC_INTERVAL_SECS: u64 = 4 * 60 * 60;
pub const AUTO_SYNC_MAX_AGE_MS: i64 = (AUTO_SYNC_INTERVAL_SECS as i64) * 1000;

/// Returns true when a site's Search Console data is missing or older than `max_age_ms`.
pub fn needs_sync(last_sync_at: Option<i64>, now_ms: i64, max_age_ms: i64) -> bool {
    match last_sync_at {
        None => true,
        Some(ts) => now_ms.saturating_sub(ts) >= max_age_ms,
    }
}

fn any_site_needs_sync(app: &AppState, max_age_ms: i64) -> bool {
    let c = app.db.conn();
    let Ok(mut s) = c.prepare("SELECT last_sync_at FROM websites WHERE enabled = 1") else {
        return false;
    };
    let rows: Vec<Option<i64>> = s
        .query_map([], |r| r.get::<_, Option<i64>>(0))
        .ok()
        .map(|it| it.filter_map(Result::ok).collect())
        .unwrap_or_default();
    if rows.is_empty() {
        return false;
    }
    let ts = now();
    rows.into_iter().any(|last| needs_sync(last, ts, max_age_ms))
}

pub fn start_sync(app: AppState) {
    tokio::spawn(async move {
        // On startup, sync immediately if any enabled site is stale (> 4 hours) or never synced.
        if connected(&app.cfg.data_dir) && any_site_needs_sync(&app, AUTO_SYNC_MAX_AGE_MS) {
            if let Err(e) = sync_sites(State(app.clone())).await {
                eprintln!("Website startup refresh failed: {}", e.1);
            }
        }
        loop {
            tokio::time::sleep(Duration::from_secs(AUTO_SYNC_INTERVAL_SECS)).await;
            if connected(&app.cfg.data_dir) {
                if let Err(e) = sync_sites(State(app.clone())).await {
                    eprintln!("Website refresh failed: {}", e.1);
                }
            }
        }
    });
}

pub async fn sync_sites(State(app): State<AppState>) -> Res {
    static GATE: tokio::sync::Mutex<i64> = tokio::sync::Mutex::const_new(0);
    let mut last = GATE.lock().await;
    let never_synced = app
        .db
        .conn()
        .query_row("SELECT EXISTS(SELECT 1 FROM websites WHERE enabled = 1 AND gsc_site_url <> '' AND last_sync_at IS NULL)", [], |r| r.get::<_, bool>(0))
        .unwrap_or(false);
    if now() - *last < 60_000 && !never_synced {
        return Ok(Json(json!({"ok":true,"coalesced":true,"synced":0,"analytics":0,"ideasAdded":0,"errors":[]})));
    }
    let creds = ensure_token(&app.cfg.data_dir).await.map_err(bad)?;
    let http = client().map_err(bad)?;
    let sites: Vec<(String, String, String, String)> = {
        let c = app.db.conn();
        let mut s = c.prepare("SELECT id, domain, gsc_site_url, ga4_property_id FROM websites WHERE enabled = 1").unwrap();
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().filter_map(Result::ok).collect()
    };
    let end = Local::now().format("%Y-%m-%d").to_string();
    let start = (Local::now() - ChronoDuration::days(27)).format("%Y-%m-%d").to_string();
    let mut synced = 0usize;
    let mut ideas_added = 0usize;

    let mut analytics = 0usize;
    let mut errors = Vec::new();
    for (sid, dom, gsc_url, ga4_id) in sites {
        if !ga4_id.is_empty() {
            let mut saved = false;
            if let Some(id) = property_number(&ga4_id)
                && let Ok(response) = http
                    .post(format!("https://analyticsdata.googleapis.com/v1beta/properties/{id}:runReport"))
                    .bearer_auth(&creds.access_token)
                    .json(&json!({
                        "dateRanges": [{"startDate": start, "endDate": end}],
                        "dimensions": [{"name":"date"}], "metrics": [{"name":"activeUsers"}],
                        "keepEmptyRows": true
                    }))
                    .send().await
                && response.status().is_success()
                && let Ok(report) = response.json::<Value>().await
            {
                store_visitors(&app.db.conn(), &sid, &report).map_err(bad)?;
                analytics += 1;
                saved = true;
            }
            if !saved {
                errors.push(format!("{dom}: Analytics sync failed"));
            }
        }
        let previous = synced;
        if gsc_url.is_empty() {
            continue;
        }
        let encoded: String = reqwest::Url::parse_with_params("https://example.com", &[("u", gsc_url.as_str())])
            .ok()
            .and_then(|u| u.query().map(|q| q.trim_start_matches("u=").to_string()))
            .unwrap_or_else(|| gsc_url.clone());

        if let Ok(r) = http
            .post(format!("https://www.googleapis.com/webmasters/v3/sites/{encoded}/searchAnalytics/query"))
            .bearer_auth(&creds.access_token)
            .json(&json!({ "startDate": start, "endDate": end, "dimensions": ["date"], "dataState":"all", "rowLimit": 35 }))
            .send()
            .await
        {
            if r.status().is_success() {
                let v: Value = r.json().await.unwrap_or(Value::Null);
                let c = app.db.conn();
                for row in v["rows"].as_array().into_iter().flatten() {
                    let Some(day) = row["keys"][0].as_str() else { continue };
                    c.execute(
                        "INSERT INTO website_stats (site_id, day, clicks, impressions, avg_position, visitors, recorded_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)
                         ON CONFLICT(site_id, day) DO UPDATE SET clicks = excluded.clicks, impressions = excluded.impressions, avg_position = excluded.avg_position, recorded_at = excluded.recorded_at",
                        params![sid, day, row["clicks"].as_f64().unwrap_or(0.0) as i64, row["impressions"].as_f64().unwrap_or(0.0) as i64, row["position"].as_f64().unwrap_or(0.0), now()],
                    ).map_err(|e| bad(e.to_string()))?;
                }
                let _ = c.execute("UPDATE websites SET last_sync_at = ?1 WHERE id = ?2", params![now(), sid]);
                synced += 1;
            }
        }

        if previous == synced {
            errors.push(format!("{dom}: Search Console sync failed"));
            continue;
        }
        if let Ok(r) = http
            .post(format!("https://www.googleapis.com/webmasters/v3/sites/{encoded}/searchAnalytics/query"))
            .bearer_auth(&creds.access_token)
            .json(&json!({ "startDate": start, "endDate": end, "dimensions": ["query"], "dataState":"all", "rowLimit": 100 }))
            .send()
            .await
        {
            if r.status().is_success() {
                let v: Value = r.json().await.unwrap_or(Value::Null);
                let qrows: Vec<Value> = v["rows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|row| {
                        Some(json!({
                            "query": row["keys"][0].as_str()?,
                            "impressions": row["impressions"].as_f64().unwrap_or(0.0) as i64,
                            "clicks": row["clicks"].as_f64().unwrap_or(0.0) as i64,
                            "position": row["position"].as_f64().unwrap_or(0.0),
                            "ctr": row["ctr"].as_f64().unwrap_or(0.0),
                        }))
                    })
                    .collect();
                let ideas = generate_blog_ideas_from_queries(&qrows);
                let c = app.db.conn();
                for idea in ideas {
                    let qtext = idea["query"].as_str().unwrap_or("");
                    let exists: bool = c
                        .query_row("SELECT 1 FROM website_blog_ideas WHERE site_id = ?1 AND lower(query) = lower(?2)", params![sid, qtext], |_| Ok(()))
                        .optional()
                        .ok()
                        .flatten()
                        .is_some();
                    if !exists {
                        let _ = c.execute(
                            "INSERT INTO website_blog_ideas (id, site_id, query, title, impressions, clicks, position, ctr, reason, status, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'idea', ?10)",
                            params![
                                crate::short_id(),
                                sid,
                                qtext,
                                idea["title"].as_str().unwrap_or(qtext),
                                idea["impressions"].as_i64().unwrap_or(0),
                                idea["clicks"].as_i64().unwrap_or(0),
                                idea["position"].as_f64().unwrap_or(0.0),
                                idea["ctr"].as_f64().unwrap_or(0.0),
                                idea["reason"].as_str().unwrap_or(""),
                                now(),
                            ],
                        );
                        ideas_added += 1;
                    }
                }
            }
        }
    }

    if errors.is_empty() && synced + analytics > 0 {
        *last = now();
    }
    notify(&app);
    Ok(Json(json!({ "ok": errors.is_empty(), "errors": errors, "analytics": analytics, "synced": synced, "ideasAdded": ideas_added })))
}

pub async fn run_health_check(State(app): State<AppState>, body: Option<Json<Value>>) -> Res {
    let target = body.and_then(|Json(v)| v["site"].as_str().map(String::from));
    let sites: Vec<String> = {
        let c = app.db.conn();
        let mut s = c.prepare("SELECT domain FROM websites WHERE enabled = 1").unwrap();
        s.query_map([], |r| r.get(0)).unwrap().filter_map(Result::ok).collect()
    };
    let domains: Vec<String> = match target {
        Some(t) => {
            let norm = normalize_domain(&t);
            if norm.is_empty() || !sites.iter().any(|s| normalize_domain(s) == norm) {
                return Err(bad("Website is not configured"));
            }
            vec![norm]
        }
        None => sites,
    };
    if domains.is_empty() {
        return Err(bad("Add at least one website first"));
    }
    let bots = app.db.bots();
    let bot = bots.iter().find(|b| b.primary).or_else(|| bots.first()).cloned().ok_or_else(|| bad("No bot available"))?;
    let text = format!(
        "Website health check: open the key pages of {} in your headless browser (homepage, signup, pricing, blog, checkout if applicable). Check console errors, page errors, failed network requests, broken links, and mobile layout; take a screenshot of any issue. Then call websites_record_health for each site and reply in chat with a concise zev-card summary.",
        domains.join(", ")
    );
    crate::planner::hand(&app, &bot, &text);
    notify(&app);
    Ok(Json(json!({ "ok": true, "bot": bot.name, "domains": domains })))
}

pub async fn setup_default_routines(State(app): State<AppState>) -> Res {
    let bots = app.db.bots();
    let bot = bots.iter().find(|b| b.primary).or_else(|| bots.first()).cloned().ok_or_else(|| bad("No bot available"))?;
    let existing = app.db.routines(Some(&bot.id));
    let defaults = [
        (
            "Morning website health check",
            "0 7 * * *",
            "Open each enabled website from websites_overview in your headless browser. Check console errors, failed network requests, broken links and key flows; take screenshots of any problem, save findings with websites_record_health, and post a short zev-card summary in chat only if there are issues or a notable traffic change.",
        ),
        (
            "Daily ads digest",
            "0 9 * * *",
            "Read the ad accounts with the ads tool. Compare yesterday's Meta and Google ad spend and results with the days before, and post a concise zev-card digest in chat. Skip the digest when no ad account is connected.",
        ),
    ];
    let mut created = 0usize;
    for (name, cron_expr, instruction) in defaults {
        if !existing.iter().any(|r| r.name.eq_ignore_ascii_case(name)) {
            app.db.add_routine(&bot.id, name, cron_expr, instruction);
            created += 1;
        }
    }
    app.send(json!({ "type": "workspace", "area": "routines" }));
    Ok(Json(json!({ "ok": true, "created": created, "bot": bot.name })))
}

pub fn record_health_inner(c: &Connection, v: &Value) -> Result<Value, String> {
    let dom = clean(v["domain"].as_str(), 180)
        .map(|s| normalize_domain(&s))
        .ok_or("Give the website domain")?;
    let site_id: String = match c
        .query_row("SELECT id FROM websites WHERE domain = ?1", [&dom], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?
    {
        Some(id) => id,
        None => {
            let id = crate::short_id();
            c.execute(
                "INSERT INTO websites (id, domain, enabled, created_at) VALUES (?1, ?2, 1, ?3)",
                params![id, dom, now()],
            )
            .map_err(|e| e.to_string())?;
            id
        }
    };
    let pages_checked = v["pagesChecked"].as_i64().unwrap_or(1).max(0);
    let issues = v["issues"].as_array().cloned().unwrap_or_default();
    let issues_count = issues
        .iter()
        .filter(|i| matches!(i["severity"].as_str(), Some("error" | "warn")))
        .count() as i64;
    let id = crate::short_id();
    let t = now();
    c.execute(
        "INSERT INTO website_health_checks (id, site_id, checked_at, pages_checked, issues_count, issues_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, site_id, t, pages_checked, issues_count, json!(issues).to_string()],
    )
    .map_err(|e| e.to_string())?;
    let _ = c.execute("UPDATE websites SET last_check_at = ?1 WHERE id = ?2", params![t, site_id]);

    let card_items: Vec<Value> = issues
        .iter()
        .take(6)
        .map(|i| {
            json!({
                "title": i["title"].as_str().unwrap_or("Check item"),
                "detail": i["detail"].as_str().unwrap_or(""),
                "meta": i["severity"].as_str().unwrap_or("ok").to_uppercase(),
            })
        })
        .collect();
    let card = json!({
        "title": format!("{dom} morning health check"),
        "subtitle": format!("{pages_checked} pages checked · {issues_count} issue(s)"),
        "tag": if issues_count > 0 { "Needs look" } else { "Healthy" },
        "items": card_items,
    });
    Ok(json!({
        "ok": true,
        "id": id,
        "siteId": site_id,
        "issuesCount": issues_count,
        "zevCard": format!("```zev-card\n{card}\n```"),
    }))
}

pub fn tools() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "websites_overview",
                "description": "Read enabled websites, Search Console & GA4 traffic totals, latest morning browser health check, and SEO blog ideas.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "site": { "type": "string", "description": "Optional domain or site id." },
                        "days": { "type": "integer", "minimum": 7, "maximum": 90 }
                    },
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "websites_record_health",
                "description": "Save a headless-browser website health check (console errors, network failures, broken links, layout issues, screenshots) and get a formatted zev-card summary.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "domain": { "type": "string" },
                        "pagesChecked": { "type": "integer", "minimum": 0 },
                        "issues": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "severity": { "type": "string", "enum": ["error", "warn", "ok"] },
                                    "kind": { "type": "string" },
                                    "url": { "type": "string" },
                                    "title": { "type": "string" },
                                    "detail": { "type": "string" },
                                    "screenshotPath": { "type": "string" }
                                },
                                "required": ["title"],
                                "additionalProperties": false
                            }
                        }
                    },
                    "required": ["domain", "issues"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "websites_add_site",
                "description": "Add a website to track in Websites: domain (e.g. example.com), optional gscProperty (default sc-domain:<domain>) and ga4PropertyId.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "domain": { "type": "string" },
                        "gscProperty": { "type": "string" },
                        "ga4PropertyId": { "type": "string" }
                    },
                    "required": ["domain"],
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "websites_sync",
                "description": "Trigger a live Google Search Console & GA4 API sync for all enabled websites right now and return the updated counts.",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "websites_delete_site",
                "description": "Remove a tracked website by id.",
                "parameters": { "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"], "additionalProperties": false }
            }
        }),
    ]
}

pub fn handles(name: &str) -> bool {
    matches!(name, "websites_overview" | "websites_sync" | "websites_record_health" | "websites_add_site" | "websites_delete_site")
}

pub async fn run(app: &AppState, _bot: &Bot, name: &str, v: &Value) -> Result<Value, String> {
    match name {
        "websites_overview" => Ok(build_overview(app, v["site"].as_str(), v["days"].as_i64().unwrap_or(28))),
        "websites_sync" => {
            crate::app_actions::call(app, &axum::http::Method::POST, "/websites/sync", None).await
        }
        "websites_add_site" => {
            let domain = v["domain"].as_str().or(v["url"].as_str()).unwrap_or("").trim();
            let mut body = json!({"domain": domain});
            if let Some(gsc) = v["gscProperty"].as_str().filter(|s| !s.trim().is_empty()) {
                body["gscSiteUrl"] = json!(gsc.trim());
            }
            if let Some(ga4) = v["ga4PropertyId"].as_str().filter(|s| !s.trim().is_empty()) {
                body["ga4PropertyId"] = json!(ga4.trim());
            }
            crate::app_actions::call(app, &axum::http::Method::POST, "/websites/sites", Some(&body)).await
        }
        "websites_delete_site" => {
            let id = v["id"].as_str().filter(|s| !s.is_empty() && !s.contains(['/', '?'])).ok_or("Give site id")?;
            crate::app_actions::call(app, &axum::http::Method::DELETE, &format!("/websites/sites/{id}"), None).await
        }
        "websites_record_health" => {
            let out = record_health_inner(&app.db.conn(), v)?;
            notify(app);
            Ok(out)
        }
        _ => Err(format!("Unknown websites tool {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytics_sync_keeps_search_data_and_rejects_bad_properties() {
        assert_eq!(property_number("properties/123"), Some("123"));
        assert_eq!(property_number("123"), Some("123"));
        assert_eq!(property_number("properties/../x"), None);
        let db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        db.execute_batch("INSERT INTO websites(id,domain,created_at) VALUES ('s','s.invalid',0);
            INSERT INTO website_stats(site_id,day,clicks,recorded_at) VALUES ('s','2026-01-01',10,0);").unwrap();
        let report = json!({"rows":[{"dimensionValues":[{"value":"20260101"}],"metricValues":[{"value":"12"}]}]});
        for _ in 0..2 { store_visitors(&db, "s", &report).unwrap(); }
        let counts: (i64,i64) = db.query_row("SELECT clicks, visitors FROM website_stats", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(counts, (10,12));
    }

    #[test]
    fn click_history_keeps_only_observed_days_for_the_selected_site() {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        c.execute_batch(
            "INSERT INTO websites(id,domain,created_at) VALUES ('a','a.invalid',0), ('b','b.invalid',0);
             INSERT INTO website_stats(site_id,day,clicks,recorded_at) VALUES
             ('a','2025-01-04',5,0), ('a','2025-01-02',0,0), ('b','2025-01-03',9,0), ('a','2025-01-01',7,0);",
        )
        .unwrap();
        c.execute("UPDATE website_stats SET impressions=50, avg_position=2.7 WHERE clicks=5", []).unwrap();
        assert_eq!(
            daily_clicks(&c, "a", "2025-01-02").unwrap(),
            vec![
                json!({"date":"2025-01-02","clicks":0,"impressions":0,"position":0.0}),
                json!({"date":"2025-01-04","clicks":5,"impressions":50,"position":2.7}),
            ]
        );
    }

    #[test]
    fn detects_stale_gsc_sync_freshness() {
        let now_ms = 1_800_000_000_000i64;
        assert!(needs_sync(None, now_ms, AUTO_SYNC_MAX_AGE_MS));
        assert!(!needs_sync(Some(now_ms - 60_000), now_ms, AUTO_SYNC_MAX_AGE_MS));
        assert!(needs_sync(Some(now_ms - AUTO_SYNC_MAX_AGE_MS - 1), now_ms, AUTO_SYNC_MAX_AGE_MS));
    }

    #[test]
    fn normalizes_gsc_domains() {
        assert_eq!(normalize_domain("sc-domain:acme.example"), "acme.example");
        assert_eq!(normalize_domain("https://www.Acme.example/blog"), "acme.example");
    }

    #[test]
    fn generates_blog_ideas_from_gsc_opportunities() {
        let rows = vec![
            json!({ "query": "trail running shoes for beginners", "impressions": 5000, "clicks": 30, "position": 14.2, "ctr": 0.006 }),
            json!({ "query": "how to clean running shoes", "impressions": 20000, "clicks": 200, "position": 5.5, "ctr": 0.011 }),
            json!({ "query": "tiny", "impressions": 50, "clicks": 10, "position": 2.0, "ctr": 0.2 }),
        ];
        let ideas = generate_blog_ideas_from_queries(&rows);
        assert_eq!(ideas.len(), 2);
        assert_eq!(ideas[0]["query"], "how to clean running shoes");
        assert_eq!(ideas[1]["query"], "trail running shoes for beginners");
    }

    #[test]
    fn records_headless_browser_health_check() {
        let c = Connection::open_in_memory().unwrap();
        init(&c).unwrap();
        let out = record_health_inner(&c, &json!({
            "domain": "acme.example",
            "pagesChecked": 18,
            "issues": [
                { "severity": "warn", "kind": "layout", "url": "https://acme.example/checkout", "title": "Checkout button covered on mobile", "detail": "Seen at 390px width", "screenshotPath": "/outputs/checkout-mob.png" },
                { "severity": "ok", "kind": "console_error", "title": "No script errors", "detail": "Pages load cleanly" }
            ]
        }))
        .unwrap();
        assert_eq!(out["issuesCount"], 1);
        assert!(out["zevCard"].as_str().unwrap().contains("zev-card"));
    }
}
