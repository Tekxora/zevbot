//! The owner's Google Colab: sign-in, and one GPU machine at a time for heavy work (`gpu.rs`).
//!
//! Google's Colab API creates and deletes machines; each machine is a Jupyter server, so files go
//! over HTTP and commands through a kernel. Tokens stay sealed in `<data_dir>/colab.json` and never
//! reach a bot or a model.

use crate::{ApiError, AppState, Res, bad, owner_auth, owner_request, vault};
use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

const COOKIE: &str = "zev_colab_oauth";
const SCOPE: &str = "https://www.googleapis.com/auth/colaboratory";
const API: &str = "https://colaboratory.googleapis.com/v1beta";
/// Machines the owner may choose, with their compute units per hour (measured by users in 2026;
/// Google publishes no list), used only for the estimate shown and the monthly stop.
pub const GPUS: &[(&str, f64)] = &[("L4", 1.71), ("T4", 1.19), ("A100", 5.4)];
/// Estimated units a month after which work stays on the server (ZEV_GPU_MONTHLY_UNITS).
const MONTHLY_UNITS: f64 = 180.0;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Saved {
    /// The client that signed in: a refresh token works only with it.
    client_id: String,
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    /// The owner's choice; empty is L4.
    #[serde(default)]
    gpu: String,
    /// Switched off by the owner without signing out.
    #[serde(default)]
    off: bool,
    /// The month (YYYY-MM) of `used`: seconds per machine kind.
    #[serde(default)]
    month: String,
    #[serde(default)]
    used: BTreeMap<String, u64>,
    /// The machine that is or may still be on, deleted at the next start of ZevBot.
    #[serde(default)]
    runtime: String,
}

struct Pending {
    session: String,
    expires: u64,
    client_id: String,
    /// Google's page, until the browser that opens the start link takes it.
    google: Option<String>,
}

static PENDING: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
static IO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Connected and switched on: the bots get the `gpu` tool.
static READY: AtomicBool = AtomicBool::new(false);

fn pending() -> &'static Mutex<HashMap<String, Pending>> {
    PENDING.get_or_init(Default::default)
}

pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

#[cfg(test)]
pub fn set_ready(on: bool) {
    READY.store(on, Ordering::Relaxed);
}

fn client(seconds: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(seconds))
        .build()
        .map_err(|_| "Cannot create the Colab client".into())
}

fn load(data: &Path) -> Result<Saved, String> {
    let path = data.join("colab.json");
    if !path.exists() {
        return Ok(Saved::default());
    }
    let sealed: vault::Sealed = serde_json::from_slice(&std::fs::read(path).map_err(|_| "Cannot read the Colab connection")?)
        .map_err(|_| "Invalid Colab connection")?;
    serde_json::from_slice(&vault::unseal(data, "colab-oauth", &sealed)?).map_err(|_| "Invalid Colab connection".into())
}

fn save(data: &Path, s: &Saved) -> Result<(), String> {
    let sealed = vault::seal(data, "colab-oauth", &serde_json::to_vec(s).map_err(|_| "Cannot encode the Colab connection")?)?;
    vault::private_write(&data.join("colab.json"), &serde_json::to_vec(&sealed).map_err(|_| "Cannot encode the Colab connection")?)?;
    READY.store(s.connected() && !s.off, Ordering::Relaxed);
    Ok(())
}

/// Changes the saved connection under its lock.
async fn change(data: &Path, f: impl FnOnce(&mut Saved)) -> Result<Saved, String> {
    let _guard = IO.lock().await;
    let mut s = load(data)?;
    f(&mut s);
    save(data, &s)?;
    Ok(s)
}

impl Saved {
    fn connected(&self) -> bool {
        !self.refresh_token.is_empty()
    }
    fn gpu(&self) -> &str {
        GPUS.iter().map(|(g, _)| *g).find(|g| *g == self.gpu).unwrap_or(GPUS[0].0)
    }
    fn used_in(&self, month: &str) -> f64 {
        if self.month != month {
            return 0.0;
        }
        self.used.iter().map(|(g, s)| units(g, *s)).sum()
    }
}

/// Estimated compute units for `seconds` on a machine.
pub fn units(gpu: &str, seconds: u64) -> f64 {
    let rate = GPUS.iter().find(|(g, _)| *g == gpu).map_or(GPUS[0].1, |(_, r)| *r);
    rate * seconds as f64 / 3600.0
}

fn month() -> String {
    chrono::Utc::now().format("%Y-%m").to_string()
}

fn monthly_units() -> f64 {
    std::env::var("ZEV_GPU_MONTHLY_UNITS").ok().and_then(|v| v.trim().parse().ok()).filter(|v: &f64| *v > 0.0).unwrap_or(MONTHLY_UNITS)
}

fn redirect_uri() -> Result<String, ApiError> {
    std::env::var("ZEV_OWNER_ORIGIN")
        .ok()
        .and_then(|s| vault::origin(&s).ok())
        .map(|o| format!("{o}/oauth/colab/callback"))
        .ok_or_else(|| bad("Configure the owner's HTTPS origin first"))
}

pub fn connected(data: &Path) -> bool {
    load(data).is_ok_and(|s| s.connected())
}

/// At start: remembers whether Colab is usable, and turns off a machine a restart left on.
pub fn start(app: AppState) {
    let data = app.cfg.data_dir.clone();
    let Ok(s) = load(&data) else { return };
    READY.store(s.connected() && !s.off, Ordering::Relaxed);
    tokio::spawn(async move {
        if !s.runtime.is_empty() && delete_runtime(&data, &s.runtime).await.is_ok() {
            eprintln!("Colab: turned off the GPU machine of the last run");
        }
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            crate::gpu::reap(&data).await;
        }
    });
}

// ---------------------------------------------------------------------------------------------
// HTTP: /api/connections/colab

pub async fn status(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let data = &app.cfg.data_dir;
    let s = {
        let _guard = IO.lock().await;
        load(data).map_err(bad)?
    };
    // The plan is asked from Google, so a lost sign-in shows here and not in the middle of a render.
    let (tier, error) = if s.connected() {
        match api(data, reqwest::Method::GET, "/subscription", None).await {
            Ok(v) => (v["tier"].as_str().map(|t| tier_name(t).to_string()), None),
            Err(e) => (None, Some(e)),
        }
    } else {
        (None, None)
    };
    let used = s.used_in(&month());
    Ok(Json(json!({
        "configured": crate::integrations::google_oauth(data).is_some(),
        "connected": s.connected(),
        "enabled": !s.off,
        "gpu": s.gpu(),
        "gpus": GPUS.iter().map(|(g, r)| json!({"id": g, "unitsPerHour": r})).collect::<Vec<_>>(),
        "plan": tier,
        "error": error,
        "machineOn": !s.runtime.is_empty(),
        "usedUnits": (used * 10.0).round() / 10.0,
        "monthlyUnits": monthly_units().round() as u64,
        "redirectUri": redirect_uri().ok(),
    })))
}

fn tier_name(tier: &str) -> &str {
    match tier.trim_start_matches("SUBSCRIPTION_TIER_") {
        "PRO" => "Pro",
        "PRO_PLUS" => "Pro+",
        "FREE" | "NONE" => "Free",
        other => other,
    }
}

/// The owner's choice of machine, and the switch.
pub async fn configure(State(app): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Res {
    owner_request(&headers)?;
    let gpu = body["gpu"].as_str();
    if gpu.is_some_and(|g| !GPUS.iter().any(|(id, _)| *id == g)) {
        return Err(bad("Choose one of the listed GPUs"));
    }
    change(&app.cfg.data_dir, |s| {
        if let Some(g) = gpu {
            s.gpu = g.into();
        }
        if let Some(on) = body["enabled"].as_bool() {
            s.off = !on;
        }
    })
    .await
    .map_err(bad)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn connect(State(app): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    owner_request(&headers)?;
    if !owner_auth::enabled() || !owner_auth::authorized(&headers, true) {
        return Err(bad("Complete owner Authenticator setup first"));
    }
    let (client_id, _) = crate::integrations::google_oauth(&app.cfg.data_dir).ok_or_else(|| bad("Save the Google OAuth client in Settings → API & keys first"))?;
    let state = owner_auth::token();
    let mut url = reqwest::Url::parse("https://accounts.google.com/o/oauth2/v2/auth").unwrap();
    url.query_pairs_mut()
        .append_pair("client_id", &client_id)
        .append_pair("redirect_uri", &redirect_uri()?)
        .append_pair("response_type", "code")
        .append_pair("scope", SCOPE)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent select_account")
        .append_pair("state", &state);
    // The phone app opens the sign-in in the phone's browser, which has none of the app's cookies,
    // so the link goes over ZevBot first: `begin` gives that browser its cookie.
    let start = redirect_uri()?.replace("/callback", &format!("/start?state={state}"));
    {
        let mut states = pending().lock().unwrap();
        states.retain(|_, p| p.expires > owner_auth::now());
        if states.len() >= 16 {
            return Err(bad("Too many pending Colab connections"));
        }
        states.insert(
            state.clone(),
            Pending { session: owner_auth::session_id(&headers).unwrap_or_default(), expires: owner_auth::now() + 600, client_id, google: Some(url.to_string()) },
        );
    }
    Ok(Json(json!({ "url": start })).into_response())
}

/// The start link, good once: ties the sign-in to this browser and goes on to Google.
pub async fn begin(Query(q): Query<Callback>) -> Response {
    let state = q.state.unwrap_or_default();
    let google = pending().lock().unwrap().get_mut(&state).filter(|p| p.expires > owner_auth::now()).and_then(|p| p.google.take());
    let Some(google) = google else {
        return (StatusCode::BAD_REQUEST, "This link was used or is too old. Return to ZevBot and start Connect again.").into_response();
    };
    let mut r = axum::response::Redirect::to(&google).into_response();
    r.headers_mut().insert(header::SET_COOKIE, owner_auth::set_cookie(COOKIE, &state, 600, "Lax").parse().unwrap());
    r.headers_mut().insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    r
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
        Ok(()) => "Google Colab is connected. Heavy renders now run on its GPU. You can close this window.".to_string(),
        Err(e) => format!("Google Colab was not connected: {}. Return to ZevBot and start Connect again.", e.replace('&', "and").replace('<', "")),
    };
    let mut r = (
        if result.is_ok() { StatusCode::OK } else { StatusCode::BAD_REQUEST },
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        format!(r#"<!doctype html><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex,nofollow"><title>ZevBot</title><style>body{{background:#171716;color:#f5f5f5;font:18px system-ui;max-width:34rem;margin:18vh auto;padding:24px;line-height:1.6}}a{{color:inherit}}</style><p>{body}</p><a href="/app">Return to ZevBot</a>"#),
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
        return Err("Google sign-in was cancelled or declined".into());
    }
    let code = q.code.filter(|s| s.len() < 4096).ok_or("Google sent no code")?;
    let data = &app.cfg.data_dir;
    let (id, secret) = crate::integrations::google_oauth(data).filter(|(id, _)| *id == p.client_id).ok_or("the Google OAuth client changed during sign-in")?;
    let redirect = redirect_uri().map_err(|_| "the redirect address is not set")?;
    let v = token_request(&[("code", &code), ("client_id", &id), ("client_secret", &secret), ("redirect_uri", &redirect), ("grant_type", "authorization_code")]).await?;
    if !v["scope"].as_str().unwrap_or("").split_whitespace().any(|s| s == SCOPE) {
        return Err("the Colab permission was left unticked".into());
    }
    let refresh = v["refresh_token"].as_str().filter(|s| !s.is_empty()).ok_or("Google gave no lasting permission")?.to_string();
    change(data, |s| {
        s.client_id = id;
        s.access_token = v["access_token"].as_str().unwrap_or("").into();
        s.refresh_token = refresh;
        s.expires_at = owner_auth::now() + v["expires_in"].as_u64().unwrap_or(0);
        s.off = false;
    })
    .await?;
    crate::gpu::forgive();
    Ok(())
}

pub async fn disconnect(State(app): State<AppState>, headers: HeaderMap) -> Res {
    owner_request(&headers)?;
    let data = &app.cfg.data_dir;
    crate::gpu::stop_all();
    let runtime = load(data).map_err(bad)?.runtime;
    if !runtime.is_empty() {
        let _ = delete_runtime(data, &runtime).await;
    }
    change(data, |s| {
        s.access_token.clear();
        s.refresh_token.clear();
        s.expires_at = 0;
    })
    .await
    .map_err(bad)?;
    Ok(Json(json!({ "ok": true })))
}

async fn token_request(form: &[(&str, &str)]) -> Result<Value, String> {
    let resp = client(30)?.post("https://oauth2.googleapis.com/token").form(form).send().await.map_err(|_| "Google sign-in could not be reached")?;
    let ok = resp.status().is_success();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if ok && v["access_token"].is_string() {
        return Ok(v);
    }
    let why = v["error_description"].as_str().or(v["error"].as_str()).unwrap_or("Google refused the sign-in");
    Err(why.chars().take(200).collect())
}

/// A token good for the next minutes.
async fn token(data: &Path) -> Result<String, String> {
    let _guard = IO.lock().await;
    let mut s = load(data)?;
    if !s.connected() {
        return Err("Google Colab is not connected".into());
    }
    if owner_auth::now() + 120 >= s.expires_at {
        let (id, secret) = crate::integrations::google_oauth(data).filter(|(id, _)| *id == s.client_id).ok_or("Google Colab must be connected again: the Google client changed")?;
        let v = token_request(&[("client_id", &id), ("client_secret", &secret), ("refresh_token", &s.refresh_token), ("grant_type", "refresh_token")])
            .await
            .map_err(|e| format!("Google Colab sign-in ended ({e}): connect it again in Apps"))?;
        s.access_token = v["access_token"].as_str().unwrap_or("").into();
        s.expires_at = owner_auth::now() + v["expires_in"].as_u64().unwrap_or(0);
        save(data, &s)?;
    }
    Ok(s.access_token)
}

// ---------------------------------------------------------------------------------------------
// Machines

fn api_base() -> String {
    #[cfg(test)]
    if let Some(u) = tests::API_BASE.with(|b| b.borrow().clone()) {
        return u;
    }
    API.into()
}

/// The machine's address receives the bot's files: only Google's own Colab hosts.
fn machine_host(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else { return false };
    let host = u.host_str().unwrap_or("");
    if cfg!(test) && host == "127.0.0.1" {
        return true;
    }
    u.scheme() == "https" && host.ends_with(".colab.dev")
}

async fn api(data: &Path, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value, String> {
    let mut req = client(60)?.request(method, format!("{}{path}", api_base())).bearer_auth(token(data).await?);
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await.map_err(|_| "Google Colab could not be reached")?;
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        return Ok(v);
    }
    Err(format!("Google Colab: {}", v["error"]["message"].as_str().unwrap_or(status.as_str()).chars().take(300).collect::<String>()))
}

/// A Colab machine that is on.
#[derive(Clone)]
pub struct Machine {
    pub name: String,
    pub gpu: String,
    url: String,
    token: String,
    /// When the machine's own token ends.
    token_until: i64,
    kernel: String,
    /// Kept connections: a new one to Colab's proxy stalls for 25 seconds now and then.
    http: reqwest::Client,
    pub since: std::time::Instant,
}

/// Whether the month's estimate leaves room for more GPU work.
pub fn budget(data: &Path) -> Result<(), String> {
    let used = load(data)?.used_in(&month());
    if used >= monthly_units() {
        return Err(format!("The month's GPU units are used up (about {used:.0} of {:.0})", monthly_units()));
    }
    Ok(())
}

/// Turns a machine on: the wanted GPU, or the next one Google has free.
pub async fn create(data: &Path, wanted: Option<&str>) -> Result<Machine, String> {
    let first = match wanted.and_then(|w| GPUS.iter().map(|(g, _)| *g).find(|g| *g == w)) {
        Some(g) => g.to_string(),
        None => load(data)?.gpu().to_string(),
    };
    let mut last = String::new();
    for gpu in std::iter::once(first.as_str()).chain(["L4", "T4"].into_iter().filter(|g| *g != first)) {
        match create_one(data, gpu).await {
            Ok(m) => return Ok(m),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn create_one(data: &Path, gpu: &str) -> Result<Machine, String> {
    let id = format!("zev-{}", crate::short_id());
    let name = format!("runtimes/{id}");
    // Saved first: a crash during the call still finds the machine and turns it off.
    change(data, |s| s.runtime = name.clone()).await?;
    let made = async {
        let spec = json!({"runtimeSpec":{"variant":"VARIANT_GPU","accelerator":gpu,"shape":"SHAPE_STANDARD"}});
        let mut op = api(data, reqwest::Method::POST, &format!("/runtimes?runtimeId={id}&requestId={}", uuid4()), Some(spec)).await?;
        let started = std::time::Instant::now();
        while op["done"] != true {
            if started.elapsed() > Duration::from_secs(240) {
                return Err("Google Colab did not start the machine in time".into());
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
            let at = op["name"].as_str().ok_or("Google Colab gave no answer about the machine")?.to_string();
            op = api(data, reqwest::Method::GET, &format!("/{at}"), None).await?;
        }
        if let Some(e) = op["error"]["message"].as_str() {
            return Err(format!("Google Colab has no {gpu} now: {}", e.chars().take(200).collect::<String>()));
        }
        let mut m = Machine { name: name.clone(), gpu: gpu.into(), url: String::new(), token: String::new(), token_until: 0, kernel: String::new(), http: client(180)?, since: std::time::Instant::now() };
        m.renew(data).await?;
        m.new_kernel().await?;
        Ok(m)
    }
    .await;
    if made.is_err() {
        let _ = delete_runtime(data, &name).await;
    }
    made
}

/// Turns a machine off. A machine that is already gone counts as off.
pub async fn delete_runtime(data: &Path, name: &str) -> Result<(), String> {
    api(data, reqwest::Method::DELETE, &format!("/{name}?allowMissing=true"), None).await?;
    change(data, |s| {
        if s.runtime == name {
            s.runtime.clear();
        }
    })
    .await?;
    Ok(())
}

/// Adds a machine's time to the month's use.
pub async fn record(data: &Path, gpu: &str, seconds: u64) {
    let _ = change(data, |s| add_use(s, &month(), gpu, seconds)).await;
}

fn add_use(s: &mut Saved, month: &str, gpu: &str, seconds: u64) {
    if s.month != month {
        s.month = month.into();
        s.used.clear();
    }
    *s.used.entry(gpu.into()).or_default() += seconds;
}

fn uuid4() -> String {
    let mut b = crate::random_bytes(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

impl Machine {
    /// A machine known by its address and token (the live test).
    #[cfg(test)]
    pub fn at(url: &str, token: &str) -> Self {
        Machine { name: "runtimes/test".into(), gpu: "L4".into(), url: url.into(), token: token.into(), token_until: i64::MAX, kernel: String::new(), http: client(180).unwrap(), since: std::time::Instant::now() }
    }

    /// The machine's token lasts about an hour; a new one is asked ten minutes before its end.
    pub async fn renew(&mut self, data: &Path) -> Result<(), String> {
        if self.token_until > chrono::Utc::now().timestamp() + 600 {
            return Ok(());
        }
        let v = api(data, reqwest::Method::GET, &format!("/{}", self.name), None).await?;
        let c = &v["connectionInfo"];
        let url = c["url"].as_str().unwrap_or("").trim_end_matches('/');
        if !machine_host(url) {
            return Err("Google Colab gave no machine address".into());
        }
        self.url = url.into();
        self.token = c["token"].as_str().ok_or("Google Colab gave no machine token")?.into();
        self.token_until = c["expireTime"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(0, |t| t.timestamp());
        Ok(())
    }

    fn request(&self, method: reqwest::Method, path: &str, seconds: u64) -> reqwest::RequestBuilder {
        self.http.request(method, format!("{}{path}", self.url)).timeout(Duration::from_secs(seconds)).header("X-Colab-Runtime-Proxy-Token", &self.token)
    }

    pub async fn new_kernel(&mut self) -> Result<(), String> {
        let mut last = String::new();
        for _ in 0..5 {
            match self.request(reqwest::Method::POST, "/api/kernels", 60).json(&json!({"name":"python3"})).send().await {
                Ok(r) if r.status().is_success() => {
                    let v: Value = r.json().await.unwrap_or(Value::Null);
                    self.kernel = v["id"].as_str().ok_or("The GPU machine started no session")?.into();
                    return Ok(());
                }
                Ok(r) => last = r.status().to_string(),
                Err(_) => last = "no answer".into(),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Err(format!("The GPU machine started no session ({last})"))
    }

    /// Sends Python to the machine's kernel. About one message in six is lost on a new connection,
    /// so this only starts the helper (`gpu/machine.py`) and keeps the machine awake; the helper
    /// answers over plain file requests.
    async fn kernel(&self, code: &str) -> Result<(), String> {
        let session = uuid4();
        let address = format!("{}/api/kernels/{}/channels?session_id={session}", self.url.replacen("http", "ws", 1), self.kernel);
        let mut req = address.into_client_request().map_err(|_| "Bad machine address")?;
        req.headers_mut().insert("X-Colab-Runtime-Proxy-Token", self.token.parse().map_err(|_| "Bad machine token")?);
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.map_err(|e| format!("The GPU machine cannot be reached: {}", e.to_string().chars().take(120).collect::<String>()))?;
        let id = uuid4();
        let message = json!({
            "channel": "shell",
            "header": {"msg_id": id, "username": "zev", "session": session, "msg_type": "execute_request", "version": "5.3", "date": chrono::Utc::now().to_rfc3339()},
            "parent_header": {}, "metadata": {}, "buffers": [],
            "content": {"code": code, "silent": false, "store_history": false, "user_expressions": {}, "allow_stdin": false, "stop_on_error": false},
        });
        ws.send(Message::Text(message.to_string().into())).await.map_err(|_| "The GPU machine disconnected")?;
        while let Some(frame) = ws.next().await {
            let text = match frame.map_err(|_| "The GPU machine disconnected")? {
                Message::Text(t) => t.to_string(),
                Message::Close(_) => break,
                _ => continue,
            };
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if v["parent_header"]["msg_id"] != id.as_str() || v["header"]["msg_type"] != "execute_reply" {
                continue;
            }
            let _ = ws.close(None).await;
            let c = &v["content"];
            return match c["status"].as_str() {
                Some("ok") => Ok(()),
                _ => Err(format!("{}: {}", c["ename"].as_str().unwrap_or("Error"), c["evalue"].as_str().unwrap_or("")).chars().take(600).collect()),
            };
        }
        Err("The GPU machine disconnected".into())
    }

    /// Keeps Colab from taking a machine whose long command runs outside the kernel.
    pub async fn awake(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(5), self.kernel("pass")).await;
    }

    /// Starts the helper on the machine. Safe to repeat: a second one ends by itself.
    pub async fn start_helper(&mut self, source: &str) -> Result<(), String> {
        let code = format!(
            "import base64, os, subprocess\nos.makedirs('/zev/ask', exist_ok=True); os.makedirs('/zev/answer', exist_ok=True)\nopen('/zev/helper.py', 'wb').write(base64.b64decode('{}'))\nsubprocess.Popen(['python3', '/zev/helper.py'], start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=open('/zev/helper.log', 'a'))",
            STANDARD.encode(source)
        );
        let mut last = String::new();
        for _ in 0..6 {
            match tokio::time::timeout(Duration::from_secs(8), self.kernel(&code)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => last = e,
                Err(_) => last = "no answer".into(),
            }
            match self.ask("_say({'ok': True})", 10).await {
                Ok(_) => return Ok(()),
                Err(e) if last.is_empty() => last = e,
                Err(_) => {}
            }
            let _ = self.new_kernel().await;
        }
        Err(format!("The GPU machine could not be started ({last})"))
    }

    /// Runs one of the helper's functions and returns its answer. Each request has its own id, so
    /// one that is sent twice runs once.
    pub async fn ask(&self, code: &str, seconds: u64) -> Result<Value, String> {
        let id = uuid4();
        self.put(&format!("/zev/ask/{id}.json"), json!({"code": code}).to_string().as_bytes()).await?;
        let until = std::time::Instant::now() + Duration::from_secs(seconds);
        let mut pause = 150;
        while std::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(pause)).await;
            pause = (pause * 3 / 2).min(1000);
            let got = self.request(reqwest::Method::GET, &format!("/files/zev/answer/{id}.json"), 5).send().await;
            if let Ok(r) = got
                && r.status().is_success()
                && let Ok(v) = r.json::<Value>().await
            {
                return match v["error"].as_str() {
                    Some(e) => Err(e.to_string()),
                    None => Ok(v),
                };
            }
        }
        Err("The GPU machine did not answer in time".into())
    }

    /// Writes one file (a piece of an archive) at an absolute path on the machine.
    pub async fn put(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let body = json!({"type":"file","format":"base64","content":STANDARD.encode(bytes)}).to_string();
        // A small request that stalls is sent again soon; a big piece gets the time it needs.
        let seconds = if bytes.len() < 100_000 { 6 } else { 180 };
        for last in [false, false, false, false, true] {
            let sent = self.request(reqwest::Method::PUT, &format!("/api/contents/{}", path.trim_start_matches('/')), seconds).header("content-type", "application/json").body(body.clone()).send().await;
            match sent {
                Ok(r) if r.status().is_success() => return Ok(()),
                Ok(r) if last => return Err(format!("A file did not reach the GPU machine ({})", r.status())),
                Err(_) if last => return Err("A file did not reach the GPU machine".into()),
                _ => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
        unreachable!()
    }

    /// Bytes `from..to` of a file on the machine.
    pub async fn get(&self, path: &str, from: u64, to: u64) -> Result<Vec<u8>, String> {
        for last in [false, false, true] {
            let got = async {
                let r = self.request(reqwest::Method::GET, &format!("/files/{}", path.trim_start_matches('/')), 180).header("range", format!("bytes={from}-{}", to - 1)).send().await.ok()?;
                if !r.status().is_success() {
                    return None;
                }
                let whole = r.status() == StatusCode::OK;
                let b = r.bytes().await.ok()?;
                let b = if whole { b.get(from as usize..to as usize)?.to_vec() } else { b.to_vec() };
                (b.len() as u64 == to - from).then_some(b)
            }
            .await;
            match got {
                Some(b) => return Ok(b),
                None if last => break,
                None => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
        Err("The results did not arrive from the GPU machine".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        pub static API_BASE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    }

    /// A stand-in for Google: L4 is taken, T4 is free (unless `none`), every call is noted.
    async fn google(none: bool) -> (String, std::sync::Arc<Mutex<Vec<String>>>) {
        let calls: std::sync::Arc<Mutex<Vec<String>>> = Default::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (log, own) = (calls.clone(), base.clone());
        let app = axum::Router::new().fallback(move |method: axum::http::Method, uri: axum::http::Uri, headers: HeaderMap, body: String| {
            let (log, own) = (log.clone(), own.clone());
            async move {
                let gpu = serde_json::from_str::<Value>(&body).ok().and_then(|v| v["runtimeSpec"]["accelerator"].as_str().map(str::to_string)).unwrap_or_default();
                log.lock().unwrap().push(format!("{method} {} {gpu}", uri.path()));
                let google = headers.get("authorization").is_some_and(|h| h == "Bearer good");
                let machine = headers.get("X-Colab-Runtime-Proxy-Token").is_some_and(|h| h == "mt");
                let v = match (method.as_str(), uri.path()) {
                    ("POST", "/runtimes") if google && gpu == "T4" && !none => json!({"name":"operations/1","done":false}),
                    ("POST", "/runtimes") if google => json!({"name":"operations/2","done":true,"error":{"message":"no capacity"}}),
                    ("GET", "/operations/1") if google => json!({"name":"operations/1","done":true}),
                    ("DELETE", _) if google => json!({}),
                    ("GET", p) if google && p.starts_with("/runtimes/zev-") => json!({"connectionInfo":{"url":own,"token":"mt","expireTime":"2099-01-01T00:00:00Z"}}),
                    ("POST", "/api/kernels") if machine => json!({"id":"k1"}),
                    _ => return (StatusCode::NOT_FOUND, Json(json!({"error":{"message":"unexpected"}}))),
                };
                (StatusCode::OK, Json(v))
            }
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, calls)
    }

    fn signed_in() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("zev-colab-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        save(&dir, &Saved { refresh_token: "r".into(), access_token: "good".into(), expires_at: owner_auth::now() + 3600, ..Default::default() }).unwrap();
        dir
    }

    #[tokio::test]
    async fn a_taken_gpu_falls_back_to_the_next_and_is_turned_off() {
        let (base, calls) = google(false).await;
        API_BASE.with(|b| *b.borrow_mut() = Some(base));
        let dir = signed_in();
        let m = create(&dir, None).await.unwrap();
        assert_eq!((m.gpu.as_str(), m.kernel.as_str()), ("T4", "k1"));
        assert_eq!(load(&dir).unwrap().runtime, m.name, "a restart can find the machine");
        delete_runtime(&dir, &m.name).await.unwrap();
        assert!(load(&dir).unwrap().runtime.is_empty());
        let calls = calls.lock().unwrap().clone();
        assert_eq!(calls.iter().filter(|c| c.starts_with("DELETE")).count(), 2, "{calls:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn no_free_gpu_leaves_nothing_on() {
        let (base, calls) = google(true).await;
        API_BASE.with(|b| *b.borrow_mut() = Some(base));
        let dir = signed_in();
        assert!(create(&dir, None).await.err().unwrap().contains("no capacity"));
        assert!(load(&dir).unwrap().runtime.is_empty());
        let calls = calls.lock().unwrap().clone();
        assert_eq!(calls.iter().filter(|c| c.starts_with("POST")).count(), calls.iter().filter(|c| c.starts_with("DELETE")).count());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn files_go_only_to_colab() {
        assert!(machine_host("https://8080-gpu-x.prod.r.colab.dev"));
        for bad in ["http://a.colab.dev", "https://colab.dev.evil.com", "https://evil.com/.colab.dev", ""] {
            assert!(!machine_host(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_start_link_works_once_and_gives_the_browser_its_cookie() {
        let state = "a".repeat(64);
        pending().lock().unwrap().insert(state.clone(), Pending { session: "s".into(), expires: owner_auth::now() + 60, client_id: "c".into(), google: Some("https://accounts.google.com/x".into()) });
        let ask = |s: &str| Query(Callback { state: Some(s.into()), code: None, error: None });
        let first = begin(ask(&state)).await;
        assert_eq!(first.headers()[header::LOCATION], "https://accounts.google.com/x");
        assert!(first.headers()[header::SET_COOKIE].to_str().unwrap().contains(&state));
        assert_eq!(begin(ask(&state)).await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(begin(ask("other")).await.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn use_is_counted_by_month_and_machine() {
        let mut s = Saved::default();
        add_use(&mut s, "2026-12", "L4", 3600);
        add_use(&mut s, "2026-12", "L4", 1800);
        add_use(&mut s, "2026-12", "T4", 3600);
        assert!((s.used_in("2026-12") - (1.71 * 1.5 + 1.19)).abs() < 0.001);
        assert_eq!(s.used_in("2027-01"), 0.0);
        add_use(&mut s, "2027-01", "A100", 3600);
        assert!((s.used_in("2027-01") - 5.4).abs() < 0.001, "a new month starts at zero");
    }

    #[test]
    fn the_choice_falls_back_to_the_first_gpu() {
        let mut s = Saved::default();
        assert_eq!(s.gpu(), "L4");
        s.gpu = "T4".into();
        assert_eq!(s.gpu(), "T4");
        s.gpu = "H100".into();
        assert_eq!(s.gpu(), "L4");
    }

    #[test]
    fn request_ids_are_version_4_uuids() {
        let id = uuid4();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"));
    }

    #[test]
    fn the_connection_is_sealed_on_disk() {
        let dir = std::env::temp_dir().join(format!("zev-colab-{}", crate::short_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = Saved { refresh_token: "secret-refresh".into(), client_id: "x".into(), ..Default::default() };
        save(&dir, &s).unwrap();
        assert!(!std::fs::read_to_string(dir.join("colab.json")).unwrap().contains("secret-refresh"));
        assert!(connected(&dir));
        let _ = std::fs::remove_dir_all(dir);
    }
}
