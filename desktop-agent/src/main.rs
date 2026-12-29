//! ZevBot Native Desktop Agent (`zev-desktop-agent`)
//!
//! Runs locally beside the native macOS/Windows ZevBot Desktop app:
//! 1. Serves a localhost-only control API (`127.0.0.1:47821`) for the Flutter Desktop UI
//!    to read/update Computer Control permissions and check macOS/Windows OS grants.
//! 2. Maintains an authenticated WebSocket bridge to `botd` (`/api/desktop/connect`)
//!    so ZevBot bots can control the user's computer strictly according to the saved policy.

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest};
use zev_desktop_agent::{
    actions::execute_action,
    policy::ComputerControlPolicy,
    protocol::{AgentToServer, DesktopAction, NodeInfo, ServerToAgent},
};

#[derive(Clone)]
struct LocalState {
    policy_path: PathBuf,
    policy: Arc<RwLock<ComputerControlPolicy>>,
    connected: Arc<RwLock<bool>>,
    node_id: String,
    outbound_tx: mpsc::UnboundedSender<AgentToServer>,
    /// The server and login to connect with; None while the app is signed out.
    login: Arc<watch::Sender<Option<Login>>>,
    token: Arc<str>,
}

/// Where the app is signed in. Kept in memory only.
#[derive(Clone, PartialEq, serde::Deserialize)]
struct Login {
    server: String,
    #[serde(default)]
    cookie: String,
}

fn hostname() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(read_hostname).clone()
}

fn read_hostname() -> String {
    // The name the owner sees in System Settings, such as "Ali's MacBook Pro".
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("/usr/sbin/scutil").args(["--get", "ComputerName"]).output() {
        let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() && !name.is_empty() {
            return name;
        }
    }
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "ZevDesktop".to_string())
}

fn build_node_info(node_id: &str, policy: ComputerControlPolicy) -> NodeInfo {
    NodeInfo {
        node_id: node_id.to_string(),
        hostname: hostname(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        policy,
    }
}

async fn get_status(State(st): State<LocalState>) -> Json<Value> {
    let policy = st.policy.read().unwrap().clone();
    let connected = *st.connected.read().unwrap();
    Json(json!({
        "node_id": st.node_id,
        "hostname": hostname(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "connected": connected,
        "policy": policy,
    }))
}

async fn check_permissions(State(st): State<LocalState>) -> Json<Value> {
    let policy = st.policy.read().unwrap().clone();
    let out = execute_action(&policy, &DesktopAction::CheckOsPermissions, true).await;
    Json(json!(out))
}

/// Only the ZevBot app, which can read the token file, may choose the server.
fn from_app(st: &LocalState, headers: &HeaderMap) -> bool {
    headers.get("x-zev-token").and_then(|v| v.to_str().ok()).is_some_and(|t| t == &*st.token)
}

async fn connect(State(st): State<LocalState>, headers: HeaderMap, Json(login): Json<Login>) -> Response {
    if !from_app(&st, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !(login.server.starts_with("https://") || login.server.starts_with("http://")) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "Not a server address" }))).into_response();
    }
    st.login.send_if_modified(|now| {
        let new = now.as_ref() != Some(&login);
        *now = Some(login);
        new
    });
    Json(json!({ "ok": true })).into_response()
}

async fn disconnect(State(st): State<LocalState>, headers: HeaderMap) -> Response {
    if !from_app(&st, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    st.login.send_replace(None);
    Json(json!({ "ok": true })).into_response()
}

/// Web pages cannot reach this API: a browser names their origin, or another host (DNS rebinding).
async fn local_only(req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    if !matches!(name, "127.0.0.1" | "localhost") || req.headers().contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

/// A new secret for each start, in a file only this user can read.
fn write_token(dir: &std::path::Path) -> std::io::Result<String> {
    let mut raw = [0u8; 24];
    getrandom::fill(&mut raw).map_err(|e| std::io::Error::other(e.to_string()))?;
    let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::create_dir_all(dir)?;
    let path = dir.join("agent-token");
    let _ = std::fs::remove_file(&path);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    std::io::Write::write_all(&mut open.open(&path)?, token.as_bytes())?;
    Ok(token)
}

fn request(login: &Login) -> Result<tungstenite::handshake::client::Request, String> {
    let url = login
        .server
        .trim_end_matches('/')
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1)
        + "/api/desktop/connect";
    let mut req = url.into_client_request().map_err(|e| e.to_string())?;
    let mut add = |name: &'static str, value: &str| {
        if let (false, Ok(v)) = (value.is_empty(), tungstenite::http::HeaderValue::from_str(value)) {
            req.headers_mut().insert(name, v);
        }
    };
    add("Cookie", &login.cookie);
    add("Authorization", std::env::var("ZEV_AUTH_HEADER").unwrap_or_default().trim());
    Ok(req)
}

/// Stays connected to whichever server the app is signed in to.
async fn ws_loop(state: LocalState, mut outbound_rx: mpsc::UnboundedReceiver<AgentToServer>) {
    let mut login = state.login.subscribe();
    loop {
        let now = login.borrow_and_update().clone();
        let Some(now) = now else {
            if login.changed().await.is_err() {
                return;
            }
            continue;
        };
        let wait = tokio::select! {
            wait = session(&now, &state, &mut outbound_rx) => wait,
            // Signed out, or in to another server: this connection ends at once.
            _ = login.changed() => Duration::ZERO,
        };
        *state.connected.write().unwrap() = false;
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = login.changed(), if !wait.is_zero() => login.mark_changed(),
        }
    }
}

/// One connection from start to end; answers how long to wait before the next.
async fn session(login: &Login, state: &LocalState, outbound_rx: &mut mpsc::UnboundedReceiver<AgentToServer>) -> Duration {
    const RETRY: Duration = Duration::from_secs(5);
    let req = match request(login) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[zev-desktop-agent] invalid server address: {e}");
            return Duration::from_secs(60);
        }
    };
    let ws = match tokio::time::timeout(Duration::from_secs(20), tokio_tungstenite::connect_async(req)).await {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(e)) => {
            eprintln!("[zev-desktop-agent] not connected: {e}");
            // An old server or an ended login does not get better in seconds.
            return if matches!(e, tungstenite::Error::Http(_)) { Duration::from_secs(60) } else { RETRY };
        }
        Err(_) => return RETRY,
    };
    let (mut sink, mut stream) = ws.split();
    let info = build_node_info(&state.node_id, state.policy.read().unwrap().clone());
    let reg = serde_json::to_string(&AgentToServer::Register(info)).unwrap_or_default();
    if sink.send(tungstenite::Message::Text(reg.into())).await.is_err() {
        return RETRY;
    }
    *state.connected.write().unwrap() = true;

    // Mouse, keyboard and the rest go one after another, in order; a long command runs beside
    // them. Both end with the connection.
    let mut work = tokio::task::JoinSet::new();
    let (todo_tx, mut todo) = mpsc::unbounded_channel::<(String, DesktopAction, bool)>();
    let one = state.clone();
    work.spawn(async move {
        while let Some((id, action, approved)) = todo.recv().await {
            run(&one, id, action, approved).await;
        }
    });

    let mut ping = tokio::time::interval(Duration::from_secs(25));
    let mut heard = tokio::time::Instant::now();
    loop {
        tokio::select! {
            Some(msg) = outbound_rx.recv() => {
                let Ok(text) = serde_json::to_string(&msg) else { continue };
                if sink.send(tungstenite::Message::Text(text.into())).await.is_err() {
                    return RETRY;
                }
            }
            _ = ping.tick() => {
                // After sleep or a changed network the old connection is dead without saying so.
                if heard.elapsed() > Duration::from_secs(70) || sink.send(tungstenite::Message::Ping(Default::default())).await.is_err() {
                    return RETRY;
                }
            }
            frame = stream.next() => {
                heard = tokio::time::Instant::now();
                let text = match frame {
                    Some(Ok(tungstenite::Message::Text(text))) => text,
                    Some(Ok(tungstenite::Message::Close(_))) | Some(Err(_)) | None => return RETRY,
                    _ => continue,
                };
                match serde_json::from_str::<ServerToAgent>(&text) {
                    Ok(ServerToAgent::Ping { ts }) => {
                        let _ = state.outbound_tx.send(AgentToServer::Pong { ts });
                    }
                    Ok(ServerToAgent::SyncPolicy { policy }) => {
                        let _ = policy.save(&state.policy_path);
                        *state.policy.write().unwrap() = policy;
                    }
                    Ok(ServerToAgent::Execute { request_id, action, approved_by_user }) => {
                        if matches!(action, DesktopAction::ShellExec { .. }) {
                            let st = state.clone();
                            work.spawn(async move { run(&st, request_id, action, approved_by_user).await });
                        } else {
                            let _ = todo_tx.send((request_id, action, approved_by_user));
                        }
                    }
                    Ok(ServerToAgent::Registered { .. }) => {}
                    // A wrong action gets an answer, so the bot does not wait for a minute.
                    Err(e) => {
                        let id = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["request_id"].as_str().map(str::to_string));
                        if let Some(request_id) = id {
                            let _ = state.outbound_tx.send(AgentToServer::ActionResult {
                                request_id,
                                ok: false,
                                code: Some("invalid_args".into()),
                                error: Some(format!("The action was not understood: {e}")),
                                data: Value::Null,
                            });
                        }
                    }
                }
            }
        }
    }
}

async fn run(state: &LocalState, request_id: String, action: DesktopAction, approved: bool) {
    let policy = state.policy.read().unwrap().clone();
    let out = execute_action(&policy, &action, approved).await;
    let _ = state.outbound_tx.send(AgentToServer::ActionResult {
        request_id,
        ok: out.ok,
        code: out.code,
        error: out.error,
        data: out.data,
    });
}

#[tokio::main]
async fn main() {
    let policy_path = std::env::var("ZEV_DESKTOP_POLICY_PATH").map(PathBuf::from).unwrap_or_else(|_| ComputerControlPolicy::default_path());
    let policy = ComputerControlPolicy::load(&policy_path);
    let node_id = std::env::var("ZEV_DESKTOP_NODE_ID")
        .unwrap_or_else(|_| format!("{}-{}", hostname(), std::env::consts::ARCH));
    let local_port: u16 = std::env::var("ZEV_DESKTOP_LOCAL_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(47821);

    let addr = format!("127.0.0.1:{local_port}");
    // First of all: a second copy stops here, before it replaces the running one's token.
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind local desktop agent port");
    let dir = policy_path.parent().map(PathBuf::from).unwrap_or_default();
    let token = write_token(&dir).expect("write the app's token");

    let (outbound_tx, outbound_rx) = mpsc::unbounded_channel();
    let state = LocalState {
        policy_path,
        policy: Arc::new(RwLock::new(policy)),
        connected: Arc::new(RwLock::new(false)),
        node_id,
        outbound_tx,
        login: Arc::new(watch::channel(None).0),
        token: token.into(),
    };

    // For a computer without the app: the login may come from the environment.
    if let Some(server) = std::env::var("ZEV_SERVER_URL").ok().filter(|s| !s.trim().is_empty()) {
        let cookie = std::env::var("ZEV_SESSION_COOKIE").unwrap_or_default();
        state.login.send_replace(Some(Login { server, cookie }));
    }
    tokio::spawn(ws_loop(state.clone(), outbound_rx));

    let router = Router::new()
        .route("/status", get(get_status))
        .route("/permissions", get(check_permissions))
        .route("/connect", post(connect))
        .route("/disconnect", post(disconnect))
        .layer(middleware::from_fn(local_only))
        .with_state(state);

    println!("zev-desktop-agent listening on http://{addr}");
    axum::serve(listener, router).await.expect("serve local desktop agent");
}
