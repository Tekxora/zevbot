//! Direct Google OAuth and bounded Gmail tools. Tokens remain inside the broker.
use crate::{ApiError, AppState, Res, bad, owner_auth, owner_request, vault};
use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, OnceLock},
    time::Duration,
};

#[derive(Default, Serialize, Deserialize)]
struct Credentials {
    client_id: String,
    client_secret: String,
    #[serde(default)]
    send: bool,
    #[serde(default)]
    refresh: String,
    #[serde(default)]
    access: String,
    #[serde(default)]
    expires: u64,
    #[serde(default)]
    email: String,
}
struct Pending {
    verifier: String,
    session: String,
    expires: u64,
    client: String,
}
static PENDING: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
static IO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
fn pending() -> &'static Mutex<HashMap<String, Pending>> {
    PENDING.get_or_init(Default::default)
}
fn error(message: &str) -> ApiError {
    bad(message)
}
fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "Cannot create Google client".into())
}
fn load(data: &Path) -> Result<Credentials, String> {
    let path = data.join("gmail.json");
    let mut c = if !path.exists() {
        Credentials::default()
    } else {
        let sealed: vault::Sealed =
            serde_json::from_slice(&std::fs::read(path).map_err(|_| "Cannot read Gmail connection")?)
                .map_err(|_| "Invalid Gmail connection")?;
        serde_json::from_slice(&vault::unseal(data, "gmail-oauth", &sealed)?)
            .map_err(|_| "Invalid Gmail configuration".to_string())?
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
        "gmail-oauth",
        &serde_json::to_vec(c).map_err(|_| "Cannot encode Gmail connection")?,
    )?;
    vault::private_write(
        &data.join("gmail.json"),
        &serde_json::to_vec(&sealed).map_err(|_| "Cannot encode Gmail connection")?,
    )
}
fn redirect_uri() -> Result<String, ApiError> {
    let origin = std::env::var("ZEV_OWNER_ORIGIN")
        .ok()
        .and_then(|s| vault::origin(&s).ok())
        .ok_or_else(|| error("Configure the owner's HTTPS origin first"))?;
    Ok(format!("{origin}/oauth/gmail/callback"))
}
pub fn connected(data: &Path) -> bool {
    load(data).is_ok_and(|c| !c.refresh.is_empty() && !c.email.is_empty())
}
pub async fn status(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let c = load(&app.cfg.data_dir).map_err(bad)?;
    Ok(Json(
        json!({"configured":!c.client_id.is_empty(),"connected":!c.refresh.is_empty()&&!c.email.is_empty(),"email":c.email,"clientId":c.client_id,"allowSending":c.send,"redirectUri":redirect_uri()?}),
    ))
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
    if id.len() > 256
        || !id.ends_with(".apps.googleusercontent.com")
        || id.contains(char::is_whitespace)
        || secret.is_empty()
        || secret.len() > 512
    {
        return Err(bad("Enter the Google Web application client ID and secret"));
    }
    let c = Credentials {
        client_id: id.into(),
        client_secret: secret.into(),
        send: body["allowSending"] == true,
        ..Default::default()
    };
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    pending().lock().unwrap().clear();
    Ok(Json(json!({"ok":true})))
}
pub async fn connect(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    owner_request(&headers)?;
    if !owner_auth::enabled() || !owner_auth::authorized(&headers, true) {
        return Err(error("Complete owner Authenticator setup first"));
    }
    let _guard = IO.lock().await;
    let c = load(&app.cfg.data_dir).map_err(bad)?;
    if c.client_id.is_empty() {
        return Err(error("Google OAuth is not configured yet. Open Settings → APIs & Integrations to add your Google Client ID and Client Secret."));
    }
    let state = owner_auth::token();
    let verifier = owner_auth::token();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let scope = if c.send {
        "https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.send"
    } else {
        "https://www.googleapis.com/auth/gmail.readonly"
    };
    let mut url = reqwest::Url::parse("https://accounts.google.com/o/oauth2/v2/auth").unwrap();
    url.query_pairs_mut().extend_pairs([
        ("client_id", c.client_id.as_str()),
        ("redirect_uri", &redirect_uri()?),
        ("response_type", "code"),
        ("scope", scope),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    let mut states = pending().lock().unwrap();
    states.retain(|_, p| p.expires > owner_auth::now());
    if states.len() >= 16 {
        return Err(error("Too many pending Google connections"));
    }
    states.insert(
        state.clone(),
        Pending {
            verifier,
            session: owner_auth::session_id(&headers).unwrap(),
            expires: owner_auth::now() + 600,
            client: c.client_id,
        },
    );
    let mut r = Json(json!({"url":url.as_str()})).into_response();
    r.headers_mut().insert(
        header::SET_COOKIE,
        owner_auth::set_cookie("__Host-zev_google", &state, 600, "Lax")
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
    let body = if result.is_ok() {
        "Google connection completed. You can close this window and return to ZevBot."
    } else {
        "Google connection was not completed. Return to ZevBot and start Connect again. Check the OAuth client and redirect URI if this repeats."
    };
    let mut r=(if result.is_ok(){StatusCode::OK}else{StatusCode::BAD_REQUEST},[(header::CONTENT_TYPE,"text/html; charset=utf-8")],format!("<!doctype html><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex,nofollow\"><title>ZevBot</title><style>body{{background:#171716;color:#f5f5f5;font:18px system-ui;max-width:34rem;margin:18vh auto;padding:24px;line-height:1.6}}a{{color:inherit}}</style><p>{body}</p><a href=\"/app\">Return to ZevBot</a>")).into_response();
    r.headers_mut().insert(
        header::SET_COOKIE,
        owner_auth::set_cookie("__Host-zev_google", "", 0, "Lax")
            .parse()
            .unwrap(),
    );
    r
}
async fn complete(app: &AppState, headers: &HeaderMap, q: Callback) -> Result<(), String> {
    let state = q
        .state
        .filter(|s| s.len() == 64)
        .ok_or("Invalid Google state")?;
    if !owner_auth::cookie(headers, "__Host-zev_google")
        .is_some_and(|v| crate::same(v.as_bytes(), state.as_bytes()))
    {
        return Err("Google browser state did not match".into());
    }
    let p = pending()
        .lock()
        .unwrap()
        .remove(&state)
        .filter(|p| p.expires > owner_auth::now() && owner_auth::authorized_id(&p.session, true))
        .ok_or("Google authorization expired")?;
    if q.error.is_some() {
        return Err("Google authorization was declined".into());
    }
    let code = q
        .code
        .filter(|s| s.len() < 4096)
        .ok_or("Missing Google code")?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir)?;
    if c.client_id != p.client {
        return Err("Google client changed during authorization".into());
    }
    let response = client()?
        .post("https://oauth2.googleapis.com/token")
        .form(&[
            ("client_id", c.client_id.as_str()),
            ("client_secret", c.client_secret.as_str()),
            ("code", code.as_str()),
            ("code_verifier", p.verifier.as_str()),
            ("grant_type", "authorization_code"),
            (
                "redirect_uri",
                redirect_uri().map_err(|_| "Invalid redirect URI")?.as_str(),
            ),
        ])
        .send()
        .await
        .map_err(|_| "Google code exchange failed; start a new connection")?;
    if !response.status().is_success() {
        return Err("Google rejected the OAuth code or client".into());
    }
    let v: Value = response
        .json()
        .await
        .map_err(|_| "Invalid Google token response")?;
    c.refresh = v["refresh_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Google did not grant offline access")?
        .into();
    c.access = v["access_token"]
        .as_str()
        .ok_or("Missing Google access token")?
        .into();
    c.expires = owner_auth::now() + v["expires_in"].as_u64().unwrap_or(3600);
    let granted = v["scope"].as_str().unwrap_or("");
    if !granted
        .split_whitespace()
        .any(|s| s == "https://www.googleapis.com/auth/gmail.readonly")
    {
        return Err("Gmail read permission was not granted".into());
    }
    c.send = c.send
        && granted
            .split_whitespace()
            .any(|s| s == "https://www.googleapis.com/auth/gmail.send");
    let profile = client()?
        .get("https://gmail.googleapis.com/gmail/v1/users/me/profile")
        .bearer_auth(&c.access)
        .send()
        .await
        .map_err(|_| "Could not verify Gmail account")?;
    if !profile.status().is_success() {
        return Err("Gmail API is unavailable for this Google client".into());
    }
    let v: Value = profile.json().await.map_err(|_| "Invalid Gmail profile")?;
    c.email = v["emailAddress"]
        .as_str()
        .ok_or("Missing Gmail account")?
        .into();
    save(&app.cfg.data_dir, &c)
}
pub async fn disconnect(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let _guard = IO.lock().await;
    let mut c = load(&app.cfg.data_dir).map_err(bad)?;
    let refresh = std::mem::take(&mut c.refresh);
    c.access.clear();
    c.email.clear();
    c.expires = 0;
    save(&app.cfg.data_dir, &c).map_err(bad)?;
    pending().lock().unwrap().clear();
    let revoked = if refresh.is_empty() {
        true
    } else {
        client()
            .map_err(bad)?
            .post("https://oauth2.googleapis.com/revoke")
            .form(&[("token", refresh)])
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
    };
    Ok(Json(json!({"ok":true,"revoked":revoked})))
}
/// A fresh access token for the owner's mailbox, refreshed when it is about to expire.
async fn token(data: &Path) -> Result<Credentials, String> {
    let mut c = load(data)?;
    if c.refresh.is_empty() {
        return Err("Connect Gmail in Apps first".into());
    }
    if c.expires <= owner_auth::now() + 60 {
        let r = client()?
            .post("https://oauth2.googleapis.com/token")
            .form(&[
                ("client_id", c.client_id.as_str()),
                ("client_secret", c.client_secret.as_str()),
                ("refresh_token", c.refresh.as_str()),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .map_err(|_| "Google token refresh failed")?;
        if !r.status().is_success() {
            return Err("Gmail authorization expired. Reconnect in Apps.".into());
        }
        let v: Value = r
            .json()
            .await
            .map_err(|_| "Invalid Google token response")?;
        c.access = v["access_token"]
            .as_str()
            .ok_or("Missing Google access token")?
            .into();
        c.expires = owner_auth::now() + v["expires_in"].as_u64().unwrap_or(3600);
        save(data, &c)?;
    }
    Ok(c)
}

/// The newest inbox message ids matching `query`, for the mail watcher (no model involved).
pub async fn recent_ids(data: &Path, query: &str) -> Result<Vec<String>, String> {
    let _guard = IO.lock().await;
    let c = token(data).await?;
    let r = client()?
        .get("https://gmail.googleapis.com/gmail/v1/users/me/messages")
        .query(&[("q", query), ("maxResults", "25")])
        .bearer_auth(&c.access)
        .send()
        .await
        .map_err(|_| "Gmail request failed")?;
    if !r.status().is_success() {
        return Err(format!("Gmail returned HTTP {}", r.status().as_u16()));
    }
    let v: Value = r.json().await.map_err(|_| "Invalid Gmail response")?;
    Ok(v["messages"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(str::to_string)).collect())
}

/// Sender, subject, date, labels and snippet of one message, for the mail watcher.
pub async fn summary(data: &Path, id: &str) -> Result<Value, String> {
    if id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err("Invalid Gmail message ID".into());
    }
    let _guard = IO.lock().await;
    let c = token(data).await?;
    let r = client()?
        .get(format!("https://gmail.googleapis.com/gmail/v1/users/me/messages/{id}"))
        .query(&[("format", "metadata"), ("metadataHeaders", "From"), ("metadataHeaders", "Subject"), ("metadataHeaders", "Date")])
        .bearer_auth(&c.access)
        .send()
        .await
        .map_err(|_| "Gmail request failed")?;
    if !r.status().is_success() {
        return Err(format!("Gmail returned HTTP {}", r.status().as_u16()));
    }
    let v: Value = r.json().await.map_err(|_| "Invalid Gmail response")?;
    let header = |name: &str| {
        v["payload"]["headers"].as_array().into_iter().flatten().find(|h| h["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))).and_then(|h| h["value"].as_str()).unwrap_or("").chars().take(300).collect::<String>()
    };
    Ok(json!({"id":id,"from":header("From"),"subject":header("Subject"),"date":header("Date"),"labels":v["labelIds"],"snippet":v["snippet"].as_str().unwrap_or("").chars().take(400).collect::<String>()}))
}

pub async fn execute(data: &Path, body: &Value) -> Result<Value, String> {
    let _guard = IO.lock().await;
    let c = token(data).await?;
    let base = "https://gmail.googleapis.com/gmail/v1/users/me";
    let request = match body["operation"].as_str() {
        Some("list") => {
            let query = body["query"].as_str().unwrap_or("");
            if query.len() > 1000 {
                return Err("Gmail query is too long".into());
            }
            client()?
                .get(format!("{base}/messages"))
                .query(&[("q", query), ("maxResults", "20")])
        }
        Some("get") => {
            let id = body["id"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 128
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                })
                .ok_or("Invalid Gmail message ID")?;
            client()?
                .get(format!("{base}/messages/{id}"))
                .query(&[("format", "full")])
        }
        Some("send") => {
            if !c.send {
                return Err(
                    "Sending email was not authorized. Enable it in Apps and reconnect.".into(),
                );
            }
            let to = body["to"]
                .as_str()
                .filter(|s| {
                    s.len() <= 254
                        && s.contains('@')
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
                })
                .ok_or("Use one plain recipient email address")?;
            let subject = body["subject"]
                .as_str()
                .filter(|s| s.len() <= 998 && !s.contains(['\r', '\n']))
                .ok_or("Invalid email subject")?;
            let text = body["body"]
                .as_str()
                .filter(|s| s.len() <= 64000)
                .ok_or("Email body is too long")?;
            let mime = format!(
                "To: {to}\r\nSubject: =?UTF-8?B?{}?=\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}",
                STANDARD.encode(subject),
                STANDARD.encode(text)
            );
            client()?
                .post(format!("{base}/messages/send"))
                .json(&json!({"raw":URL_SAFE_NO_PAD.encode(mime)}))
        }
        _ => return Err("Choose Gmail list, get or send".into()),
    };
    let mut response = request
        .bearer_auth(&c.access)
        .send()
        .await
        .map_err(|_| "Gmail request failed. Check the mailbox before repeating a send.")?;
    if !response.status().is_success() {
        return Err(format!(
            "Gmail returned HTTP {}",
            response.status().as_u16()
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Could not read Gmail response")?
    {
        if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err("Gmail response is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Invalid Gmail response".into())
}

/// Bot-facing Gmail errors: when the API is disconnected, point at the browser inbox if it is signed in.
pub fn bot_error(message: String) -> String {
    if message.contains("Connect Gmail in Apps first") || message.contains("Gmail authorization expired") {
        format!("{message} If Gmail is already signed in inside this bot's browser, open https://mail.google.com there to read verification emails or codes instead of stopping.")
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expired_or_missing_gmail_points_at_the_browser_inbox() {
        let expired = bot_error("Gmail authorization expired. Reconnect in Apps.".into());
        assert!(expired.contains("Gmail authorization expired"));
        assert!(expired.contains("https://mail.google.com"));
        assert!(expired.contains("browser"));
        let missing = bot_error("Connect Gmail in Apps first".into());
        assert!(missing.contains("https://mail.google.com"));
        assert_eq!(bot_error("Gmail returned HTTP 500".into()), "Gmail returned HTTP 500");
    }
}
