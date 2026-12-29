//! ZevBot Native Desktop Agent (`zev-desktop-agent`)
//!
//! Runs locally beside the native macOS/Windows ZevBot Desktop app:
//! 1. Serves a localhost-only control API (`127.0.0.1:47821`) for the Flutter Desktop UI
//!    to read/update Computer Control permissions and check macOS/Windows OS grants.
//! 2. Maintains an authenticated WebSocket bridge to `botd` (`/api/desktop/connect`)
//!    so ZevBot bots can control the user's computer strictly according to the saved policy.

use axum::{
    Json, Router,
    extract::State,
    routing::{get, post},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::mpsc;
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
}

fn hostname() -> String {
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

async fn get_policy(State(st): State<LocalState>) -> Json<ComputerControlPolicy> {
    Json(st.policy.read().unwrap().clone())
}

async fn put_policy(
    State(st): State<LocalState>,
    Json(next): Json<ComputerControlPolicy>,
) -> Json<Value> {
    let save_err = next.save(&st.policy_path).err().map(|e| e.to_string());
    *st.policy.write().unwrap() = next.clone();
    let _ = st.outbound_tx.send(AgentToServer::PolicyUpdated { policy: next.clone() });
    Json(json!({ "ok": save_err.is_none(), "error": save_err, "policy": next }))
}

async fn check_permissions(State(st): State<LocalState>) -> Json<Value> {
    let policy = st.policy.read().unwrap().clone();
    let out = execute_action(&policy, &DesktopAction::CheckOsPermissions, true).await;
    Json(json!(out))
}

async fn run_local_action(
    State(st): State<LocalState>,
    Json(action): Json<DesktopAction>,
) -> Json<Value> {
    let policy = st.policy.read().unwrap().clone();
    let out = execute_action(&policy, &action, false).await;
    Json(json!(out))
}

async fn ws_loop(
    server_url: String,
    session_cookie: String,
    state: LocalState,
    mut outbound_rx: mpsc::UnboundedReceiver<AgentToServer>,
) {
    let ws_url = server_url
        .trim_end_matches('/')
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1)
        + "/api/desktop/connect";

    loop {
        let mut req = match ws_url.as_str().into_client_request() {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[zev-desktop-agent] invalid ws url: {e}");
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        if !session_cookie.is_empty() {
            if let Ok(val) = tungstenite::http::HeaderValue::from_str(&session_cookie) {
                req.headers_mut().insert("Cookie", val);
            }
        }
        if let Ok(auth_hdr) = std::env::var("ZEV_AUTH_HEADER") {
            if !auth_hdr.trim().is_empty() {
                if let Ok(val) = tungstenite::http::HeaderValue::from_str(auth_hdr.trim()) {
                    req.headers_mut().insert("Authorization", val);
                }
            }
        }

        match tokio_tungstenite::connect_async(req).await {
            Ok((ws, _)) => {
                *state.connected.write().unwrap() = true;
                let (mut sink, mut stream) = ws.split();
                let info = build_node_info(&state.node_id, state.policy.read().unwrap().clone());
                let reg = serde_json::to_string(&AgentToServer::Register(info)).unwrap_or_default();
                let _ = sink.send(tungstenite::Message::Text(reg.into())).await;

                loop {
                    tokio::select! {
                        Some(msg) = outbound_rx.recv() => {
                            if let Ok(txt) = serde_json::to_string(&msg) {
                                if sink.send(tungstenite::Message::Text(txt.into())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        frame = stream.next() => {
                            match frame {
                                Some(Ok(tungstenite::Message::Text(txt))) => {
                                    if let Ok(cmd) = serde_json::from_str::<ServerToAgent>(&txt) {
                                        match cmd {
                                            ServerToAgent::Registered { .. } => {}
                                            ServerToAgent::Ping { ts } => {
                                                let pong = serde_json::to_string(&AgentToServer::Pong { ts }).unwrap_or_default();
                                                let _ = sink.send(tungstenite::Message::Text(pong.into())).await;
                                            }
                                            ServerToAgent::SyncPolicy { policy } => {
                                                let _ = policy.save(&state.policy_path);
                                                *state.policy.write().unwrap() = policy;
                                            }
                                            ServerToAgent::Execute { request_id, action, approved_by_user } => {
                                                let policy = state.policy.read().unwrap().clone();
                                                let out = execute_action(&policy, &action, approved_by_user).await;
                                                let reply = AgentToServer::ActionResult {
                                                    request_id,
                                                    ok: out.ok,
                                                    code: out.code,
                                                    error: out.error,
                                                    data: out.data,
                                                };
                                                if let Ok(s) = serde_json::to_string(&reply) {
                                                    let _ = sink.send(tungstenite::Message::Text(s.into())).await;
                                                }
                                            }
                                        }
                                    }
                                }
                                Some(Ok(tungstenite::Message::Close(_))) | None => break,
                                Some(Err(_)) => break,
                                _ => {}
                            }
                        }
                    }
                }
                *state.connected.write().unwrap() = false;
            }
            Err(e) => {
                eprintln!("[zev-desktop-agent] reconnect in 5s: {e}");
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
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

    let (outbound_tx, outbound_rx) = mpsc::unbounded_channel();
    let state = LocalState {
        policy_path,
        policy: Arc::new(RwLock::new(policy)),
        connected: Arc::new(RwLock::new(false)),
        node_id,
        outbound_tx,
    };

    if let Ok(server_url) = std::env::var("ZEV_SERVER_URL") {
        if !server_url.trim().is_empty() {
            let cookie = std::env::var("ZEV_SESSION_COOKIE").unwrap_or_default();
            let ws_state = state.clone();
            tokio::spawn(ws_loop(server_url, cookie, ws_state, outbound_rx));
        }
    }

    let router = Router::new()
        .route("/status", get(get_status))
        .route("/policy", get(get_policy).put(put_policy))
        .route("/permissions", get(check_permissions))
        .route("/execute", post(run_local_action))
        .with_state(state);

    let addr = format!("127.0.0.1:{local_port}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("bind local desktop agent port");
    println!("zev-desktop-agent listening on http://{addr}");
    axum::serve(listener, router).await.expect("serve local desktop agent");
}
