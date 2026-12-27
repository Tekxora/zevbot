//! Centralized sealed API & integration credentials configured in Settings → APIs & Integrations.
//! Reads from <data_dir>/integrations.json first, falling back to server environment variables.
//! Secrets are NEVER returned in plain text on GET; only configured status, source, and masked hint.

use crate::{ApiError, AppState, Res, bad, owner_request, vault};
use axum::{Json, extract::State, http::HeaderMap};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredIntegrations {
    pub google_client_id: String,
    pub google_client_secret: String,
    pub meta_app_id: String,
    pub meta_app_secret: String,
    pub meta_ad_account_id: String,
    pub meta_system_token: String,
    pub google_ads_developer_token: String,
    pub google_ads_customer_id: String,
    pub linkedin_client_id: String,
    pub linkedin_client_secret: String,
    pub linkedin_org_id: String,
    pub tiktok_client_key: String,
    pub tiktok_client_secret: String,
    pub elevenlabs_api_key: String,
    pub gemini_api_key: String,
    pub github_token: String,
    pub composio_api_key: String,
}

static IO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn load(data: &Path) -> StoredIntegrations {
    let path = data.join("integrations.json");
    if !path.exists() {
        return StoredIntegrations::default();
    }
    let Ok(bytes) = std::fs::read(path) else {
        return StoredIntegrations::default();
    };
    let Ok(sealed) = serde_json::from_slice::<vault::Sealed>(&bytes) else {
        return StoredIntegrations::default();
    };
    let Ok(plain) = vault::unseal(data, "integrations-v1", &sealed) else {
        return StoredIntegrations::default();
    };
    serde_json::from_slice(&plain).unwrap_or_default()
}

pub(crate) fn save_stored(data: &Path, s: &StoredIntegrations) -> Result<(), String> {
    let plain = serde_json::to_vec(s).map_err(|_| "Cannot encode integration settings")?;
    let sealed = vault::seal(data, "integrations-v1", &plain)?;
    let bytes = serde_json::to_vec(&sealed).map_err(|_| "Cannot encode sealed integrations")?;
    vault::private_write(&data.join("integrations.json"), &bytes)
}

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn resolve_pair(stored: &str, env_key: &str) -> (String, &'static str) {
    if !stored.trim().is_empty() {
        (stored.trim().to_string(), "settings")
    } else if let Some(v) = env_nonempty(env_key) {
        (v, "env")
    } else {
        (String::new(), "none")
    }
}

fn mask_secret(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 6 {
        return "••••••".to_string();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("••••{tail}")
}

/// Returns (client_id, client_secret) from Settings first, then env vars.
pub fn google_oauth(data: &Path) -> Option<(String, String)> {
    let s = load(data);
    let (id, _) = resolve_pair(&s.google_client_id, "GOOGLE_CLIENT_ID");
    let (secret, _) = resolve_pair(&s.google_client_secret, "GOOGLE_CLIENT_SECRET");
    if !id.is_empty() && !secret.is_empty() {
        Some((id, secret))
    } else {
        None
    }
}

/// Returns (app_id, app_secret) from Settings first, then env vars.
pub fn meta_oauth(data: &Path) -> Option<(String, String)> {
    let s = load(data);
    let (id, _) = resolve_pair(&s.meta_app_id, "META_APP_ID");
    let (secret, _) = resolve_pair(&s.meta_app_secret, "META_APP_SECRET");
    if !id.is_empty() && !secret.is_empty() {
        Some((id, secret))
    } else {
        None
    }
}

/// Returns (client_id, client_secret) from Settings first, then env vars.
pub fn linkedin_oauth(data: &Path) -> Option<(String, String)> {
    let s = load(data);
    let (id, _) = resolve_pair(&s.linkedin_client_id, "LINKEDIN_CLIENT_ID");
    let (secret, _) = resolve_pair(&s.linkedin_client_secret, "LINKEDIN_CLIENT_SECRET");
    if !id.is_empty() && !secret.is_empty() {
        Some((id, secret))
    } else {
        None
    }
}

pub fn linkedin_org(data: &Path) -> String {
    let s = load(data);
    let (v, _) = resolve_pair(&s.linkedin_org_id, "LINKEDIN_ORG_ID");
    v
}

/// Returns (client_key, client_secret) from Settings first, then env vars.
pub fn tiktok_oauth(data: &Path) -> Option<(String, String)> {
    let s = load(data);
    let (id, _) = resolve_pair(&s.tiktok_client_key, "TIKTOK_CLIENT_KEY");
    let (secret, _) = resolve_pair(&s.tiktok_client_secret, "TIKTOK_CLIENT_SECRET");
    if !id.is_empty() && !secret.is_empty() {
        Some((id, secret))
    } else {
        None
    }
}

pub fn store_linkedin(data: &Path, id: &str, secret: &str, org: &str) -> Result<(), String> {
    let mut s = load(data);
    s.linkedin_client_id = id.trim().to_string();
    if !secret.trim().is_empty() {
        s.linkedin_client_secret = secret.trim().to_string();
    }
    s.linkedin_org_id = org.trim().to_string();
    save_stored(data, &s)
}

pub fn store_tiktok(data: &Path, key: &str, secret: &str) -> Result<(), String> {
    let mut s = load(data);
    s.tiktok_client_key = key.trim().to_string();
    if !secret.trim().is_empty() {
        s.tiktok_client_secret = secret.trim().to_string();
    }
    save_stored(data, &s)
}

pub fn elevenlabs_api_key(data: &Path) -> Option<String> {
    let s = load(data);
    let (v, _) = resolve_pair(&s.elevenlabs_api_key, "ELEVENLABS_API_KEY");
    (!v.is_empty()).then_some(v)
}

pub fn composio_api_key(data: &Path) -> Option<String> {
    let (v, _) = resolve_pair(&load(data).composio_api_key, "COMPOSIO_API_KEY");
    (!v.is_empty()).then_some(v)
}

pub fn gemini_api_key(data: &Path) -> Option<String> {
    let s = load(data);
    let (v, _) = resolve_pair(&s.gemini_api_key, "GEMINI_API_KEY");
    (!v.is_empty()).then_some(v)
}

/// The GitHub token: Settings first, then GH_TOKEN.
pub fn github_token(data: &Path) -> Option<String> {
    let s = load(data);
    let (v, _) = resolve_pair(&s.github_token, "GH_TOKEN");
    (!v.is_empty()).then_some(v)
}

fn owner_origin() -> String {
    std::env::var("ZEV_OWNER_ORIGIN")
        .ok()
        .and_then(|s| vault::origin(&s).ok())
        .unwrap_or_else(|| format!("http://localhost:{}", crate::env("PORT", "3000")))
}

pub async fn get(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let s = load(&app.cfg.data_dir);
    let origin = owner_origin();

    let (g_id, g_id_src) = resolve_pair(&s.google_client_id, "GOOGLE_CLIENT_ID");
    let (g_sec, g_sec_src) = resolve_pair(&s.google_client_secret, "GOOGLE_CLIENT_SECRET");
    let (m_id, m_id_src) = resolve_pair(&s.meta_app_id, "META_APP_ID");
    let (m_sec, m_sec_src) = resolve_pair(&s.meta_app_secret, "META_APP_SECRET");
    let (m_tok, m_tok_src) = resolve_pair(&s.meta_system_token, "META_SYSTEM_TOKEN");
    let (gads_dev, gads_src) = resolve_pair(&s.google_ads_developer_token, "GOOGLE_ADS_DEVELOPER_TOKEN");
    let (li_id, li_id_src) = resolve_pair(&s.linkedin_client_id, "LINKEDIN_CLIENT_ID");
    let (li_sec, li_sec_src) = resolve_pair(&s.linkedin_client_secret, "LINKEDIN_CLIENT_SECRET");
    let (li_org, _) = resolve_pair(&s.linkedin_org_id, "LINKEDIN_ORG_ID");
    let (tt_key, tt_key_src) = resolve_pair(&s.tiktok_client_key, "TIKTOK_CLIENT_KEY");
    let (tt_sec, tt_sec_src) = resolve_pair(&s.tiktok_client_secret, "TIKTOK_CLIENT_SECRET");
    let (el, el_src) = resolve_pair(&s.elevenlabs_api_key, "ELEVENLABS_API_KEY");
    let (gem, gem_src) = resolve_pair(&s.gemini_api_key, "GEMINI_API_KEY");
    let (gh, gh_src) = resolve_pair(&s.github_token, "GH_TOKEN");
    let (cx, cx_src) = resolve_pair(&s.composio_api_key, "COMPOSIO_API_KEY");

    Ok(Json(json!({
        "origin": origin,
        "redirectUris": {
            "gmail": format!("{origin}/oauth/gmail/callback"),
            "youtube": format!("{origin}/oauth/youtube/callback"),
            "colab": format!("{origin}/oauth/colab/callback"),
            "googleSites": format!("{origin}/oauth/google-sites/callback"),
            "meta": format!("{origin}/oauth/meta/callback"),
            "linkedin": format!("{origin}/oauth/linkedin/callback"),
            "tiktok": format!("{origin}/oauth/tiktok/callback"),
        },
        "google": {
            "configured": !g_id.is_empty() && !g_sec.is_empty(),
            "source": if g_id_src == "settings" || g_sec_src == "settings" { "settings" } else if !g_id.is_empty() && !g_sec.is_empty() { "env" } else { "none" },
            "clientId": g_id,
            "clientSecretConfigured": !g_sec.is_empty(),
            "clientSecretHint": mask_secret(&g_sec),
            "gmailConnected": crate::gmail::connected(&app.cfg.data_dir),
            "youtubeConnected": crate::youtube::connected(&app.cfg.data_dir),
            "colabConnected": crate::colab::connected(&app.cfg.data_dir),
            "sitesConnected": crate::websites::connected(&app.cfg.data_dir),
        },
        "meta": {
            "configured": !m_id.is_empty() && !m_sec.is_empty(),
            "source": if m_id_src == "settings" || m_sec_src == "settings" { "settings" } else if !m_id.is_empty() && !m_sec.is_empty() { "env" } else { "none" },
            "appId": m_id,
            "appSecretConfigured": !m_sec.is_empty(),
            "appSecretHint": mask_secret(&m_sec),
            "adAccountId": s.meta_ad_account_id,
            "systemTokenConfigured": !m_tok.is_empty(),
            "systemTokenHint": mask_secret(&m_tok),
            "systemTokenSource": m_tok_src,
            "connected": crate::meta::connected(&app.cfg.data_dir),
        },
        "linkedin": {
            "configured": !li_id.is_empty() && !li_sec.is_empty(),
            "source": if li_id_src == "settings" || li_sec_src == "settings" { "settings" } else if !li_id.is_empty() && !li_sec.is_empty() { "env" } else { "none" },
            "clientId": li_id,
            "clientSecretConfigured": !li_sec.is_empty(),
            "clientSecretHint": mask_secret(&li_sec),
            "orgId": li_org,
            "connected": crate::linkedin::connected(&app.cfg.data_dir),
            "account": crate::linkedin::connected_label(&app.cfg.data_dir),
        },
        "tiktok": {
            "configured": !tt_key.is_empty() && !tt_sec.is_empty(),
            "source": if tt_key_src == "settings" || tt_sec_src == "settings" { "settings" } else if !tt_key.is_empty() && !tt_sec.is_empty() { "env" } else { "none" },
            "clientKey": tt_key,
            "clientSecretConfigured": !tt_sec.is_empty(),
            "clientSecretHint": mask_secret(&tt_sec),
            "connected": crate::tiktok::connected(&app.cfg.data_dir),
            "account": crate::tiktok::connected_label(&app.cfg.data_dir),
        },
        "googleAds": {
            "configured": !gads_dev.is_empty() && !s.google_ads_customer_id.trim().is_empty(),
            "developerTokenConfigured": !gads_dev.is_empty(),
            "developerTokenHint": mask_secret(&gads_dev),
            "source": gads_src,
            "customerId": s.google_ads_customer_id,
        },
        "elevenlabs": {
            "configured": !el.is_empty(),
            "source": el_src,
            "apiKeyHint": mask_secret(&el),
        },
        "gemini": {
            "configured": !gem.is_empty(),
            "source": gem_src,
            "apiKeyHint": mask_secret(&gem),
            "media": app.db.gemini_media(),
        },
        "github": {
            "configured": !gh.is_empty(),
            "source": gh_src,
            "tokenHint": mask_secret(&gh),
        },
        "composio": {
            "configured": !cx.is_empty(),
            "source": cx_src,
            "apiKeyHint": mask_secret(&cx),
        }
    })))
}

fn update_field(target: &mut String, body: &Value, key: &str, max_len: usize) -> Result<bool, ApiError> {
    let Some(v) = body.get(key) else {
        return Ok(false);
    };
    if v.is_null() {
        return Ok(false);
    }
    let Some(s) = v.as_str() else {
        return Err(bad("Invalid string field"));
    };
    let trimmed = s.trim();
    if trimmed.len() > max_len {
        return Err(bad("Value is too long"));
    }
    // Empty string only clears if explicitly sent with clear flag, otherwise keep existing secret
    if !trimmed.is_empty() {
        *target = trimmed.to_string();
        return Ok(true);
    }
    Ok(false)
}

pub async fn save(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let mut s = load(&app.cfg.data_dir);

    if let Some(id) = body.get("googleClientId").and_then(Value::as_str).map(str::trim)
        && !id.is_empty()
    {
        if id.len() > 256 || !id.ends_with(".apps.googleusercontent.com") || id.contains(char::is_whitespace) {
            return Err(bad("Google Client ID must end with .apps.googleusercontent.com"));
        }
        s.google_client_id = id.to_string();
    }
    update_field(&mut s.google_client_secret, &body, "googleClientSecret", 512)?;

    if let Some(id) = body.get("metaAppId").and_then(Value::as_str).map(str::trim)
        && !id.is_empty()
    {
        if id.len() > 64 || !id.chars().all(|c| c.is_ascii_digit()) {
            return Err(bad("Meta App ID must contain digits only"));
        }
        s.meta_app_id = id.to_string();
    }
    update_field(&mut s.meta_app_secret, &body, "metaAppSecret", 512)?;
    update_field(&mut s.meta_ad_account_id, &body, "metaAdAccountId", 128)?;
    update_field(&mut s.meta_system_token, &body, "metaSystemToken", 2048)?;
    update_field(&mut s.google_ads_developer_token, &body, "googleAdsDeveloperToken", 512)?;
    update_field(&mut s.google_ads_customer_id, &body, "googleAdsCustomerId", 64)?;

    if let Some(id) = body.get("linkedinClientId").and_then(Value::as_str).map(str::trim)
        && !id.is_empty()
    {
        if id.len() > 128 || id.contains(char::is_whitespace) {
            return Err(bad("LinkedIn Client ID is invalid"));
        }
        s.linkedin_client_id = id.to_string();
    }
    update_field(&mut s.linkedin_client_secret, &body, "linkedinClientSecret", 512)?;
    if let Some(org) = body.get("linkedinOrgId").and_then(Value::as_str).map(str::trim) {
        if !org.is_empty() && (org.len() > 32 || !org.bytes().all(|b| b.is_ascii_digit())) {
            return Err(bad("LinkedIn Organization ID must contain digits only"));
        }
        if body.get("linkedinOrgId").is_some() {
            s.linkedin_org_id = org.to_string();
        }
    }
    if let Some(key) = body.get("tiktokClientKey").and_then(Value::as_str).map(str::trim)
        && !key.is_empty()
    {
        if key.len() > 128 || key.contains(char::is_whitespace) {
            return Err(bad("TikTok Client Key is invalid"));
        }
        s.tiktok_client_key = key.to_string();
    }
    update_field(&mut s.tiktok_client_secret, &body, "tiktokClientSecret", 512)?;
    update_field(&mut s.elevenlabs_api_key, &body, "elevenlabsApiKey", 512)?;
    update_field(&mut s.gemini_api_key, &body, "geminiApiKey", 512)?;
    update_field(&mut s.github_token, &body, "githubToken", 512)?;
    update_field(&mut s.composio_api_key, &body, "composioApiKey", 512)?;

    // Support explicit clearing of a specific key if requested
    if let Some(clear) = body.get("clear").and_then(Value::as_str) {
        match clear {
            "google" => { s.google_client_id.clear(); s.google_client_secret.clear(); }
            "meta" => { s.meta_app_id.clear(); s.meta_app_secret.clear(); s.meta_ad_account_id.clear(); s.meta_system_token.clear(); }
            "googleAds" => { s.google_ads_developer_token.clear(); s.google_ads_customer_id.clear(); }
            "linkedin" => { s.linkedin_client_id.clear(); s.linkedin_client_secret.clear(); s.linkedin_org_id.clear(); }
            "tiktok" => { s.tiktok_client_key.clear(); s.tiktok_client_secret.clear(); }
            "elevenlabs" => { s.elevenlabs_api_key.clear(); }
            "gemini" => { s.gemini_api_key.clear(); }
            "github" => { s.github_token.clear(); }
            "composio" => { s.composio_api_key.clear(); }
            _ => {}
        }
    }

    save_stored(&app.cfg.data_dir, &s).map_err(bad)?;
    drop(_guard);

    // Return refreshed masked view
    get(State(app), headers).await
}

pub fn meta_system_token(data: &Path) -> String {
    resolve_pair(&load(data).meta_system_token, "META_SYSTEM_TOKEN").0
}
